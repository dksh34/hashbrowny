//! Integration Tests for Hashbrowny v4 ("The Definitive Edition", `tests/v4_definitive.rs`)

use hashbrowny::compiler::importer::{import_script, translate_command};
use hashbrowny::engine::testing::run_test_suite;
use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::parse_script;
use hashbrowny::playground::spawn_playground_server;
use hashbrowny::wasm_api::{
    compile_hsb_to_bash, compile_hsb_to_ps1, dump_registry_json, validate_hsb_syntax,
};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tempfile::tempdir;

fn send_http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (String, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    let req = if let Some(b) = body {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            method, path, addr, b.len(), b
        )
    } else {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            method, path, addr
        )
    };
    stream.write_all(req.as_bytes()).unwrap();
    stream.flush().unwrap();

    let mut raw = String::new();
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        if n == 0 || line.trim().is_empty() {
            break;
        }
    }
    reader.read_to_string(&mut raw).unwrap();
    (status, raw)
}

#[test]
fn test_v4_reverse_shell_translator_and_importer() {
    let b1 = translate_command(r#"grep -i "error" app.log | sort -r | uniq | head -n 5 > out.txt"#);
    assert_eq!(
        b1,
        r#"find text "error" in "app.log" ignoring case then sort lines in reverse then remove duplicate lines then first 5 lines saving output to "out.txt""#
    );
    assert!(parse_script(&b1).is_ok());

    let b2 = translate_command(r#"awk -F "," '{print $2}' data.csv"#);
    assert_eq!(b2, r#"split by "," taking column 2"#);
    assert!(parse_script(&b2).is_ok());

    let b3 = translate_command("tar -czf backup.tar.gz src && chmod +x run.sh");
    assert_eq!(
        b3,
        r#"compress "src" to "backup.tar.gz" and if that succeeds change permissions of "run.sh" to "executable""#
    );
    assert!(parse_script(&b3).is_ok());

    let pwsh = translate_command("Get-Process | Where-Object { $_.CPU -gt 10 } | Select-Object Name, Id");
    assert_eq!(
        pwsh,
        "get processes then where CPU is greater than 10 then select Name, Id"
    );
    assert!(parse_script(&pwsh).is_ok());

    // Multi-line Bash script import (`if`, `for`, variables, fallback `run`)
    let bash_script = r#"#!/usr/bin/env bash
name="Hashbrowny"
if [ -f "Cargo.toml" ]; then
  echo "Found Cargo for $name"
else
  mkdir -p build
fi
for item in alpha beta; do
  echo "$item"
done
"#;
    let imported = import_script(bash_script, false);
    assert!(imported.contains(r#"set name to "Hashbrowny""#));
    assert!(imported.contains(r#"if file "Cargo.toml" exists then"#));
    assert!(imported.contains(r#"show "Found Cargo for {name}""#));
    assert!(parse_script(&imported).is_ok(), "Imported script failed to parse:\n{}", imported);

    // CLI `hsb translate` + `hsb import`
    let tmp = tempdir().unwrap();
    let in_sh = tmp.path().join("legacy.sh");
    let out_hsb = tmp.path().join("migrated.hsb");
    fs::write(&in_sh, "wc -l Cargo.toml\n").unwrap();

    let hsb_bin = env!("CARGO_BIN_EXE_hsb");
    let tr = Command::new(hsb_bin)
        .args(["translate", "cat Cargo.toml | wc -l"])
        .output()
        .unwrap();
    assert!(tr.status.success());
    assert!(String::from_utf8_lossy(&tr.stdout).contains("read file \"Cargo.toml\" then count lines"));

    let imp = Command::new(hsb_bin)
        .args([
            "import",
            in_sh.to_str().unwrap(),
            "-o",
            out_hsb.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(imp.success());
    assert_eq!(
        fs::read_to_string(&out_hsb).unwrap().trim(),
        r#"count lines in "Cargo.toml""#
    );
}

#[test]
fn test_v4_interactive_prompts_spinner_and_progress_bar() {
    let mut engine = Engine::new();
    let simulated_stdin = b"Alice\nsuper-pw\n\n2\n";
    let reader: Box<dyn std::io::BufRead + Send> =
        Box::new(std::io::BufReader::new(std::io::Cursor::new(&simulated_stdin[..])));
    engine.input_override = Some(Arc::new(Mutex::new(reader)));

    let script = r#"
ask "Your name" default "Anon" saving to user_name
ask secret "API secret" saving to api_pw
confirm "Continue deployment" default yes saving to confirmed
choose one from ["dev", "staging", "prod"] with prompt "Target env" saving to env_choice
with spinner "Warming up" run show "spinner_done"
for each step_item in ["a", "b", "c"] with progress bar "Progress" do
    set last_step to step_item
end
"#;
    assert_eq!(engine.eval_source(script).unwrap(), 0);
    assert_eq!(engine.get_var("user_name").unwrap(), Value::String("Alice".to_string()));
    assert_eq!(engine.get_var("api_pw").unwrap(), Value::String("super-pw".to_string()));
    assert_eq!(engine.get_var("confirmed").unwrap(), Value::Bool(true));
    assert_eq!(engine.get_var("env_choice").unwrap(), Value::String("staging".to_string()));
    assert_eq!(engine.get_var("last_step").unwrap(), Value::String("c".to_string()));
}

#[test]
fn test_v4_native_test_runner_and_cli_exit_codes() {
    let tmp = tempdir().unwrap();
    let data_file = tmp.path().join("present.txt");
    fs::write(&data_file, "ok").unwrap();

    let pass_test = tmp.path().join("math_test.hsb");
    fs::write(
        &pass_test,
        format!(
            r#"
set shared_base to 40

test "arithmetic and isolation" do
    set sum to shared_base plus 2
    assert sum equals 42
    set shared_base to 999
end

test "file exists and command output" do
    assert shared_base equals 40
    assert file "{f}" exists
    assert output of running "echo hello_hsb_test" contains "hello_hsb_test"
end
"#,
            f = data_file.display()
        ),
    )
    .unwrap();

    let summary_ok = run_test_suite(&pass_test).unwrap();
    assert_eq!(summary_ok.passed, 2);
    assert_eq!(summary_ok.failed, 0);

    let fail_test = tmp.path().join("broken_test.hsb");
    fs::write(
        &fail_test,
        r#"
test "intentional failure" do
    assert 1 equals 2 with message "math broke"
end
"#,
    )
    .unwrap();

    let summary_dir = run_test_suite(tmp.path()).unwrap();
    assert_eq!(summary_dir.passed, 2);
    assert_eq!(summary_dir.failed, 1);

    let hsb_bin = env!("CARGO_BIN_EXE_hsb");
    let ok_cli = Command::new(hsb_bin)
        .args(["test", pass_test.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(ok_cli.success());

    let fail_cli = Command::new(hsb_bin)
        .args(["test", tmp.path().to_str().unwrap()])
        .status()
        .unwrap();
    assert!(!fail_cli.success());
}

#[test]
fn test_v4_local_web_playground_http_server() {
    let (addr, handle, stop) = spawn_playground_server("127.0.0.1:0").unwrap();

    // 1. GET /
    let (st_home, body_home) = send_http(addr, "GET", "/", None);
    assert!(st_home.contains("200 OK"));
    assert!(body_home.contains("Hashbrowny Studio Playground"));

    // 2. GET /api/registry
    let (st_reg, body_reg) = send_http(addr, "GET", "/api/registry", None);
    assert!(st_reg.contains("200 OK"));
    let reg: serde_json::Value = serde_json::from_str(&body_reg).unwrap();
    assert!(!reg.as_array().unwrap().is_empty());

    // 3. POST /api/run
    let run_payload = json!({ "source": "set n to 7\nshow \"val={n}\"" }).to_string();
    let (st_run, body_run) = send_http(addr, "POST", "/api/run", Some(&run_payload));
    assert!(st_run.contains("200 OK"));
    let run_res: serde_json::Value = serde_json::from_str(&body_run).unwrap();
    assert_eq!(run_res["ok"], true);
    assert_eq!(run_res["output"], "val=7\n");

    // 4. POST /api/compile
    let comp_payload = json!({ "source": "show \"hi\"", "target": "pwsh" }).to_string();
    let (_, body_comp) = send_http(addr, "POST", "/api/compile", Some(&comp_payload));
    let comp_res: serde_json::Value = serde_json::from_str(&body_comp).unwrap();
    assert_eq!(comp_res["ok"], true);
    assert!(comp_res["code"].as_str().unwrap().contains("Write-Output"));

    // 5. POST /api/translate
    let tr_payload = json!({ "command": "grep foo bar.txt | sort", "pwsh": false }).to_string();
    let (_, body_tr) = send_http(addr, "POST", "/api/translate", Some(&tr_payload));
    let tr_res: serde_json::Value = serde_json::from_str(&body_tr).unwrap();
    assert_eq!(tr_res["ok"], true);
    assert_eq!(
        tr_res["hsb"].as_str().unwrap().trim(),
        r#"find text "foo" in "bar.txt" then sort lines"#
    );

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn test_v4_wasm_sandbox_bindings_and_tour_script() {
    let val_ok: serde_json::Value =
        serde_json::from_str(&validate_hsb_syntax("set x to 10\nshow x\n")).unwrap();
    assert_eq!(val_ok["valid"], true);
    assert_eq!(val_ok["statement_count"], 2);

    let val_err: serde_json::Value =
        serde_json::from_str(&validate_hsb_syntax("set x to\n")).unwrap();
    assert_eq!(val_err["valid"], false);
    assert_eq!(val_err["line"], 1);

    let bash = compile_hsb_to_bash("show \"hello\"\n");
    assert!(bash.starts_with("#!/usr/bin/env bash"));
    let ps1 = compile_hsb_to_ps1("show \"hello\"\n");
    assert!(ps1.contains("Write-Output"));
    let reg: serde_json::Value = serde_json::from_str(&dump_registry_json()).unwrap();
    assert!(!reg.as_array().unwrap().is_empty());

    // Execute `examples/tour.hsb` end-to-end
    let tour_src = fs::read_to_string("examples/tour.hsb").unwrap();
    let mut engine = Engine::new();
    assert_eq!(engine.eval_source(&tour_src).unwrap(), 0);
}
