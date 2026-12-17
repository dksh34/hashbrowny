//! Integration Tests for Hashbrowny v3 (`tests/v3_all_english.rs`)
//!
//! Hermetic test suite verifying:
//! - Pure-English coreutils, text transforms, networking, identity & `how do i` discovery
//! - Pure-English RFC-4180 CSV / JSONL spreadsheets, aggregations & SQLite CRUD
//! - Pure-English Git, Docker/Podman containers, concurrent SSH fleet & folder watcher
//! - Hardened `ChaCha20-Poly1305` AEAD vault + v2 migration, SHA-256 hashing & `hsb bundle`
//! - Transpiler & Studio Command Palette / Registry visibility

use hashbrowny::compiler::{compile_source, TargetShell};
use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::parse_script;
use hashbrowny::grammar::registry::{global_registry, predict_next_tokens};
use hashbrowny::tui::palette::PaletteIndex;
use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use tempfile::tempdir;

static V3_ENV_LOCK: Mutex<()> = Mutex::new(());

fn run_capture(engine: &mut Engine, src: &str) -> String {
    let pipe = match parse_script(src).unwrap().statements.into_iter().next().unwrap() {
        hashbrowny::grammar::ast::Statement::CommandChain(c) => c.first,
        _ => panic!("expected command chain"),
    };
    engine.capture_pipeline_output(&pipe).unwrap()
}

#[cfg(unix)]
fn write_mock_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    fs::write(&p, format!("#!/usr/bin/env bash\nset -e\n{}\n", body)).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn test_v3_coreutils_text_networking_identity_and_discovery() {
    let tmp = tempdir().unwrap();
    let f1 = tmp.path().join("a.txt");
    let f2 = tmp.path().join("b.txt");
    let words_file = tmp.path().join("lines.txt");

    fs::write(&f1, "line1\nline2\n").unwrap();
    fs::write(&f2, "line1\nline2_changed\nline3\n").unwrap();
    fs::write(&words_file, "a:10\na:10\nb:20\n").unwrap();

    let mut engine = Engine::new();

    // Details / diff / permissions / find / folder size
    let details_json = run_capture(&mut engine, &format!(r#"show details for "{}" then as json"#, f1.display()));
    let details: serde_json::Value = serde_json::from_str(details_json.trim()).unwrap();
    assert_eq!(details[0]["type"], "file");

    let diff_json = run_capture(
        &mut engine,
        &format!(r#"compare files "{}" and "{}" then as json"#, f1.display(), f2.display()),
    );
    let diffs: serde_json::Value = serde_json::from_str(diff_json.trim()).unwrap();
    assert_eq!(diffs.as_array().unwrap().len(), 2);
    assert_eq!(diffs[0]["status"], "changed");
    assert_eq!(diffs[1]["status"], "added");

    engine
        .eval_source(&format!(r#"change permissions of "{}" to "executable""#, f1.display()))
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&f1).unwrap().permissions().mode() & 0o777, 0o755);
    }

    let found_json = run_capture(
        &mut engine,
        &format!(r#"find files named "*.txt" in "{}" then as json"#, tmp.path().display()),
    );
    let found: serde_json::Value = serde_json::from_str(found_json.trim()).unwrap();
    assert_eq!(found.as_array().unwrap().len(), 3);

    let size_json = run_capture(
        &mut engine,
        &format!(r#"show folder size of "{}" then as json"#, tmp.path().display()),
    );
    let size_arr: serde_json::Value = serde_json::from_str(size_json.trim()).unwrap();
    assert_eq!(size_arr[0]["files"], 3);

    // Pure-English text stream transforms
    let transformed = run_capture(
        &mut engine,
        &format!(
            r#"read file "{}" then remove duplicate lines then reverse lines then split by ":" taking column 1 then convert to uppercase then join lines with "-""#,
            words_file.display()
        ),
    );
    assert_eq!(transformed.trim(), "B-A");

    let numbered = run_capture(
        &mut engine,
        &format!(r#"read file "{}" then number lines"#, f1.display()),
    );
    assert!(numbered.contains("1\tline1"));
    assert!(numbered.contains("2\tline2"));

    // Networking: DNS + ephemeral TcpListener port test
    let dns_json = run_capture(&mut engine, r#"lookup domain "localhost" then as json"#);
    let dns: serde_json::Value = serde_json::from_str(dns_json.trim()).unwrap();
    assert!(!dns.as_array().unwrap().is_empty());

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let bound_port = listener.local_addr().unwrap().port();
    let port_json = run_capture(
        &mut engine,
        &format!(r#"test port {} on "127.0.0.1" then as json"#, bound_port),
    );
    let port_res: serde_json::Value = serde_json::from_str(port_json.trim()).unwrap();
    assert_eq!(port_res[0]["reachable"], true);
    drop(listener);

    // Identity & system
    let user = run_capture(&mut engine, "show current user");
    assert!(!user.trim().is_empty());
    let kernel = run_capture(&mut engine, "show kernel version");
    assert!(!kernel.trim().is_empty());
    let uptime = run_capture(&mut engine, "show system uptime then as json");
    assert!(uptime.contains("human_uptime"));

    // `how do i` discovery with synonym matching
    let help_ping = run_capture(&mut engine, r#"how do i "ping""#);
    assert!(help_ping.contains("check connection to"));
    let help_sql = run_capture(&mut engine, r#"how do i "sql database""#);
    assert!(help_sql.contains("get rows from database"));
}

#[test]
fn test_v3_csv_jsonl_aggregations_and_sqlite() {
    let tmp = tempdir().unwrap();
    let csv_in = tmp.path().join("employees.csv");
    let csv_out = tmp.path().join("eng_only.csv");
    let jsonl_out = tmp.path().join("employees.jsonl");
    let db_path = tmp.path().join("company.sqlite");

    fs::write(
        &csv_in,
        "name,dept,salary\nAlice,eng,120\nBob,sales,90\nCarol,eng,140\n",
    )
    .unwrap();

    let mut engine = Engine::new();

    let grouped_sum = run_capture(
        &mut engine,
        &format!(
            r#"read spreadsheet "{}" then calculate sum of salary grouped by dept then as json"#,
            csv_in.display()
        ),
    );
    let sums: serde_json::Value = serde_json::from_str(grouped_sum.trim()).unwrap();
    let eng_row = sums
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["dept"] == "eng")
        .unwrap();
    assert_eq!(eng_row["value"], 260);
    assert_eq!(eng_row["count"], 2);

    let grouped = run_capture(
        &mut engine,
        &format!(r#"read spreadsheet "{}" then group by dept then as json"#, csv_in.display()),
    );
    assert!(grouped.contains("\"items\""));

    // Save filtered CSV and JSONL, then read JSONL back
    engine
        .eval_source(&format!(
            r#"read spreadsheet "{}" then where dept equals "eng" then save as spreadsheet "{}""#,
            csv_in.display(),
            csv_out.display()
        ))
        .unwrap();
    assert!(fs::read_to_string(&csv_out).unwrap().contains("Alice"));
    assert!(!fs::read_to_string(&csv_out).unwrap().contains("Bob"));

    engine
        .eval_source(&format!(
            r#"read spreadsheet "{}" then save as json lines "{}""#,
            csv_in.display(),
            jsonl_out.display()
        ))
        .unwrap();
    let jsonl_count = run_capture(
        &mut engine,
        &format!(r#"read json lines "{}" then count lines"#, jsonl_out.display()),
    );
    assert_eq!(jsonl_count.trim(), "3");

    // Pure-English SQLite CRUD + pipeline querying (zero raw SQL strings)
    engine
        .eval_source(&format!(
            r#"
create table "users" in database "{db}" with columns ["id int", "name", "age int", "role"]
insert row {{"id": 1, "name": "Alice", "age": 30, "role": "admin"}} into database "{db}" table "users"
insert row {{"id": 2, "name": "Bob", "age": 16, "role": "guest"}} into database "{db}" table "users"
insert row {{"id": 3, "name": "Carol", "age": 25, "role": "admin"}} into database "{db}" table "users"
"#,
            db = db_path.display()
        ))
        .unwrap();

    let adults = run_capture(
        &mut engine,
        &format!(
            r#"get rows from database "{db}" table "users" then where age is greater than 18 then sort by name then select name, role then as json"#,
            db = db_path.display()
        ),
    );
    let adult_arr: serde_json::Value = serde_json::from_str(adults.trim()).unwrap();
    assert_eq!(adult_arr.as_array().unwrap().len(), 2);
    assert_eq!(adult_arr[0]["name"], "Alice");
    assert_eq!(adult_arr[1]["name"], "Carol");

    engine
        .eval_source(&format!(
            r#"
update rows in database "{db}" table "users" setting role to "member" where name equals "Bob"
delete rows from database "{db}" table "users" where id equals 3
"#,
            db = db_path.display()
        ))
        .unwrap();

    let remaining = run_capture(
        &mut engine,
        &format!(r#"get rows from database "{db}" table "users" then sort by id then as json"#, db = db_path.display()),
    );
    let rem_arr: serde_json::Value = serde_json::from_str(remaining.trim()).unwrap();
    assert_eq!(rem_arr.as_array().unwrap().len(), 2);
    assert_eq!(rem_arr[1]["role"], "member");
}

#[test]
#[cfg(unix)]
fn test_v3_git_containers_ssh_fleet_and_folder_watcher() {
    let _guard = V3_ENV_LOCK.lock().unwrap();
    let tmp = tempdir().unwrap();

    // 1. Pure-English Git in an isolated temp repository
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    assert!(Command::new("git").args(["init"]).current_dir(&repo).status().unwrap().success());
    Command::new("git").args(["config", "user.email", "test@hashbrowny.sh"]).current_dir(&repo).status().unwrap();
    Command::new("git").args(["config", "user.name", "Hashbrowny"]).current_dir(&repo).status().unwrap();

    fs::write(repo.join("README.txt"), "hello git\n").unwrap();
    let mut engine = Engine::new();
    engine.cwd = repo.clone();

    let st_json = run_capture(&mut engine, "show repository status then as json");
    assert!(st_json.contains("untracked"));

    engine
        .eval_source(
            r#"
save all changes with message "initial pure-english commit"
create branch "feat/v3"
switch to branch "feat/v3"
"#,
        )
        .unwrap();
    let hist_json = run_capture(&mut engine, "show commit history last 2 then as json");
    let hist: serde_json::Value = serde_json::from_str(hist_json.trim()).unwrap();
    assert_eq!(hist[0]["message"], "initial pure-english commit");

    // 2. Pure-English Containers with mock `HSB_CONTAINER_BIN`
    let mocks = tmp.path().join("mocks");
    fs::create_dir_all(&mocks).unwrap();
    let mock_ctr = write_mock_script(
        &mocks,
        "mock-docker",
        r#"
if [ "$1" = "ps" ]; then
  echo '{"ID":"abc123","Names":"api-server","Image":"nginx:alpine","Status":"Up 2h"}'
elif [ "$1" = "images" ]; then
  echo '{"Repository":"nginx","Tag":"alpine"}'
elif [ "$1" = "logs" ]; then
  echo "container log line 1"
else
  echo "ok:$*"
fi
"#,
    );
    std::env::set_var("HSB_CONTAINER_BIN", &mock_ctr);

    let ctr_json = run_capture(&mut engine, "list running containers then as json");
    assert!(ctr_json.contains("api-server"));
    let logs = run_capture(&mut engine, r#"show logs for container "api-server""#);
    assert!(logs.contains("container log line 1"));
    engine.eval_source(r#"start container "api-server"; stop container "api-server""#).unwrap();
    let imgs = run_capture(&mut engine, "list container images then as json");
    assert!(imgs.contains("nginx"));
    std::env::remove_var("HSB_CONTAINER_BIN");

    // 3. Remote SSH single + concurrent fleet + SCP send/fetch with mock `HSB_SSH_BIN` / `HSB_SCP_BIN`
    let mock_ssh = write_mock_script(
        &mocks,
        "mock-ssh",
        r#"echo "ran($*)""#,
    );
    let mock_scp = write_mock_script(
        &mocks,
        "mock-scp",
        r#"echo "scp($*)""#,
    );
    std::env::set_var("HSB_SSH_BIN", &mock_ssh);
    std::env::set_var("HSB_SCP_BIN", &mock_scp);

    let one_ssh = run_capture(
        &mut engine,
        r#"on remote server "ops@node1" port 2222 run "uptime" then as json"#,
    );
    assert!(one_ssh.contains("ops@node1"));
    assert!(one_ssh.contains("uptime"));

    let fleet_json = run_capture(
        &mut engine,
        r#"on all servers in ["web1", "web2"] run "hostname" then as json"#,
    );
    let fleet: serde_json::Value = serde_json::from_str(fleet_json.trim()).unwrap();
    assert_eq!(fleet.as_array().unwrap().len(), 2);
    assert_eq!(fleet[0]["host"], "web1");
    assert_eq!(fleet[1]["host"], "web2");

    let local_f = tmp.path().join("deploy.txt");
    fs::write(&local_f, "v3").unwrap();
    engine
        .eval_source(&format!(
            r#"
send "{f}" to remote server "ops@node1" at "/tmp/deploy.txt"
fetch "/tmp/deploy.txt" from remote server "ops@node1" to "{f}"
"#,
            f = local_f.display()
        ))
        .unwrap();
    std::env::remove_var("HSB_SSH_BIN");
    std::env::remove_var("HSB_SCP_BIN");

    // 4. Live Folder Watcher (`watch folder ... matching ... and whenever files change run ...`)
    let watch_dir = tmp.path().join("watched");
    let marker = tmp.path().join("watcher_fired.txt");
    fs::create_dir_all(&watch_dir).unwrap();
    std::env::set_var("HSB_WATCH_MAX_EVENTS", "1");

    let w_dir_clone = watch_dir.clone();
    let trigger = thread::spawn(move || {
        thread::sleep(Duration::from_millis(140));
        fs::write(w_dir_clone.join("trigger.hsb"), "show \"changed\"").unwrap();
    });

    engine
        .eval_source(&format!(
            r#"watch folder "{w}" matching "*.hsb" and whenever files change run "show \"detected\" saving output to \"{m}\"""#,
            w = watch_dir.display(),
            m = marker.display()
        ))
        .unwrap();
    trigger.join().unwrap();
    std::env::remove_var("HSB_WATCH_MAX_EVENTS");
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "detected");
}

#[test]
fn test_v3_aead_vault_crypto_and_standalone_bundler() {
    let _guard = V3_ENV_LOCK.lock().unwrap();
    let tmp = tempdir().unwrap();
    let vault_file = tmp.path().join("vault.db");
    std::env::set_var("HSB_VAULT_PATH", &vault_file);

    // 1. ChaCha20-Poly1305 AEAD storage format verification
    let mut engine = Engine::new();
    engine
        .eval_source(
            r#"
save secret "api_key" as "top-secret-v3"
set got to read secret "api_key"
"#,
        )
        .unwrap();
    assert_eq!(
        engine.get_var("got").unwrap(),
        Value::String("top-secret-v3".to_string())
    );
    let raw_vault = fs::read_to_string(&vault_file).unwrap();
    assert!(raw_vault.contains("aead:"), "Vault must use AEAD ciphertexts");
    assert!(!raw_vault.contains("top-secret-v3"));

    // 2. Transparent legacy v2 XOR+hex -> ChaCha20-Poly1305 migration
    let key = b"Hashbrowny-Vault-v2";
    let legacy_plain = "legacy-token";
    let mut legacy_hex = String::new();
    for (i, b) in legacy_plain.as_bytes().iter().enumerate() {
        legacy_hex.push_str(&format!("{:02x}", b ^ key[i % key.len()]));
    }
    let mut vault_json: serde_json::Value = serde_json::from_str(&raw_vault).unwrap();
    vault_json["legacy_key"] = serde_json::Value::String(legacy_hex);
    fs::write(&vault_file, serde_json::to_string_pretty(&vault_json).unwrap()).unwrap();

    engine.eval_source(r#"set migrated to read secret "legacy_key""#).unwrap();
    assert_eq!(
        engine.get_var("migrated").unwrap(),
        Value::String("legacy-token".to_string())
    );
    let upgraded_vault: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&vault_file).unwrap()).unwrap();
    assert!(upgraded_vault["legacy_key"].as_str().unwrap().starts_with("aead:"));
    std::env::remove_var("HSB_VAULT_PATH");

    // 3. SHA-256 hashing & random secret generation
    let sample_file = tmp.path().join("hashme.txt");
    fs::write(&sample_file, "hashbrowny-v3").unwrap();
    engine
        .eval_source(&format!(
            r#"
set h_text to hash text "hashbrowny-v3" with sha256
set h_file to hash file "{}" with sha256
set tok to generate secret length 24
"#,
            sample_file.display()
        ))
        .unwrap();
    let h_text = engine.get_var("h_text").unwrap().to_string();
    let h_file = engine.get_var("h_file").unwrap().to_string();
    let tok = engine.get_var("tok").unwrap().to_string();
    assert_eq!(h_text.len(), 64);
    assert_eq!(h_text, h_file);
    assert_eq!(tok.len(), 24);

    // 4. Standalone binary bundler (`hsb bundle script.hsb -o standalone_bin`)
    let proj_dir = tmp.path().join("bundle_proj");
    let mod_dir = proj_dir.join(".hsb_modules").join("greeter");
    fs::create_dir_all(&mod_dir).unwrap();
    fs::write(
        mod_dir.join("hashbrowny.toml"),
        "[package]\nname = \"greeter\"\nversion = \"1.0.0\"\nentry = \"main.hsb\"\n",
    )
    .unwrap();
    fs::write(
        mod_dir.join("main.hsb"),
        "define hello with who do\n  show \"Bundled greeting: Hello from greeter -> {who}\"\nend\n",
    )
    .unwrap();
    let app_script = proj_dir.join("app.hsb");
    fs::write(
        &app_script,
        "load module \"greeter\"\ncall hello with ARG1\n",
    )
    .unwrap();

    let out_bin_dir = tmp.path().join("isolated_run");
    fs::create_dir_all(&out_bin_dir).unwrap();
    let standalone_bin = out_bin_dir.join(if cfg!(windows) { "app.exe" } else { "app" });

    let hsb_bin = env!("CARGO_BIN_EXE_hsb");
    let bundle_status = Command::new(hsb_bin)
        .args([
            "bundle",
            app_script.to_str().unwrap(),
            "-o",
            standalone_bin.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(bundle_status.success());
    assert!(standalone_bin.is_file());

    // Execute standalone binary inside an empty directory with NO external scripts/modules
    let exec_out = Command::new(&standalone_bin)
        .arg("World")
        .current_dir(&out_bin_dir)
        .output()
        .unwrap();
    assert!(exec_out.status.success());
    let stdout_str = String::from_utf8_lossy(&exec_out.stdout);
    assert!(stdout_str.contains("Bundled greeting: Hello from greeter -> World"));
}

#[test]
fn test_v3_transpiler_and_studio_visibility() {
    let script = r#"
show details for "Cargo.toml"
compare files "a.txt" and "b.txt"
show folder size of "src"
hash file "Cargo.toml" with sha256
save all changes with message "release"
"#;

    let bash = compile_source(script, TargetShell::Bash).unwrap();
    assert!(bash.contains("stat \"Cargo.toml\""));
    assert!(bash.contains("diff -u"));
    assert!(bash.contains("du -sh"));
    assert!(bash.contains("sha256sum"));
    assert!(bash.contains("git add -A && git commit"));

    let pwsh = compile_source(script, TargetShell::Pwsh).unwrap();
    assert!(pwsh.contains("Get-Item \"Cargo.toml\""));
    assert!(pwsh.contains("Compare-Object"));
    assert!(pwsh.contains("Get-FileHash -Algorithm SHA256"));

    // Verify Studio Command Palette & Registry expose v3 verbs
    let engine = Engine::new();
    let palette = PaletteIndex::build(&engine);
    for verb in [
        "read spreadsheet",
        "get rows from database",
        "how do i",
        "on all servers in",
        "watch folder",
        "hash file",
    ] {
        assert!(
            palette.search(verb).iter().any(|e| e.verb == verb),
            "Missing '{}' in Studio Palette",
            verb
        );
        assert!(
            global_registry().iter().any(|s| s.verb == verb),
            "Missing '{}' in global_registry",
            verb
        );
    }
    assert!(!predict_next_tokens("calculate ").is_empty());
}
