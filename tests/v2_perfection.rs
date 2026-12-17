//! Integration Tests for Hashbrowny v2 (`tests/v2_perfection.rs`)
//!
//! Covers:
//! - Universal Cross-OS Feature Matrix (JSON/TOML/YAML query & set, live OS/hardware telemetry,
//!   symlinks/executable chmod, PATH manager, event logs, secret vault, safe trash, terminal QuickLook)
//! - Zero-Lock-In Shell Transpiler (Bash, Zsh, PowerShell + bash syntax verification)
//! - Sandboxed WebAssembly (`wasmi`) Plugin Runtime & host ABI (`hsb_read_input`, `hsb_write_output`,
//!   `hsb_log`, `hsb_get_env`) + `load module` `.wasm` package loading
//! - Built-in JSON-RPC Language Server (`hsb lsp`: initialize, didOpen, didChange diagnostics,
//!   hover, documentSymbol, completion, shutdown/exit)
//! - `--dry-run`, `--trace`, and interactive step debugger
//! - Codebase perfection pass: caret diagnostics + "Did you mean...?", concurrent user-function
//!   pipelines, cohesive background `CommandChain`, and `hsb --studio` v2 command visibility.

use hashbrowny::compiler::{compile_source, TargetShell};
use hashbrowny::engine::debug::{prompt_debug_step, DebugPromptAction, ExecutionMode};
use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::diagnostics::{parse_script_with_diagnostics, suggest_command};
use hashbrowny::grammar::parse_script;
use hashbrowny::grammar::registry::{global_registry, predict_next_tokens};
use hashbrowny::lsp::{read_lsp_message, serve_lsp, write_lsp_message};
use hashbrowny::pkg::wasm_host::run_wasm_bytes;
use hashbrowny::pkg::{install_package, publish_package};
use hashbrowny::tui::palette::PaletteIndex;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufReader, Cursor};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use tempfile::tempdir;

static V2_ENV_LOCK: Mutex<()> = Mutex::new(());

fn run_capture(engine: &mut Engine, src: &str) -> String {
    let pipe = match parse_script(src).unwrap().statements.into_iter().next().unwrap() {
        hashbrowny::grammar::ast::Statement::CommandChain(c) => c.first,
        _ => panic!("expected command chain"),
    };
    engine.capture_pipeline_output(&pipe).unwrap()
}

#[test]
fn test_universal_cross_os_json_toml_yaml_and_fs() {
    let tmp = tempdir().unwrap();
    let json_path = tmp.path().join("cfg.json");
    let toml_path = tmp.path().join("cfg.toml");
    let yaml_path = tmp.path().join("cfg.yaml");
    let target_file = tmp.path().join("hello.sh");
    let link_path = tmp.path().join("hello_link.sh");

    fs::write(&json_path, r#"{"server":{"port":8080,"host":"localhost"}}"#).unwrap();
    fs::write(&toml_path, "[server]\nport = 9000\n").unwrap();
    fs::write(&yaml_path, "server:\n  port: 7070\n  tls: true\n").unwrap();
    fs::write(&target_file, "#!/bin/sh\necho ok\n").unwrap();

    let mut engine = Engine::new();
    let script = format!(
        r#"
set j_port to query json "server.port" in "{j}"
set t_port to query toml "server.port" in "{t}"
set y_tls to query yaml "server.tls" in "{y}"
set json "server.port" in "{j}" to 8443
set updated_port to query json "server.port" in "{j}"
link "{src}" to "{dst}"
make "{src}" executable
"#,
        j = json_path.display(),
        t = toml_path.display(),
        y = yaml_path.display(),
        src = target_file.display(),
        dst = link_path.display(),
    );
    assert_eq!(engine.eval_source(&script).unwrap(), 0);
    assert_eq!(engine.get_var("j_port").unwrap(), Value::Int(8080));
    assert_eq!(engine.get_var("t_port").unwrap(), Value::Int(9000));
    assert_eq!(engine.get_var("y_tls").unwrap(), Value::Bool(true));
    assert_eq!(engine.get_var("updated_port").unwrap(), Value::Int(8443));
    assert!(fs::symlink_metadata(&link_path).unwrap().file_type().is_symlink());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&target_file).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0);
    }
}

#[test]
fn test_universal_telemetry_pipelines() {
    let mut engine = Engine::new();

    let sys_json = run_capture(&mut engine, "get system info then select os, arch, cpu_cores then as json");
    let sys: serde_json::Value = serde_json::from_str(sys_json.trim()).unwrap();
    let sys_arr = sys.as_array().unwrap();
    assert_eq!(sys_arr.len(), 1);
    assert!(sys_arr[0].get("os").is_some());
    assert!(sys_arr[0].get("cpu_cores").unwrap().as_i64().unwrap() >= 1);

    let cpu_json = run_capture(&mut engine, "get cpu usage then as json");
    let cpu: serde_json::Value = serde_json::from_str(cpu_json.trim()).unwrap();
    assert!(cpu.as_array().unwrap()[0].get("cpu_cores").is_some());

    let mem_json = run_capture(&mut engine, "get memory usage then as json");
    let mem: serde_json::Value = serde_json::from_str(mem_json.trim()).unwrap();
    assert!(mem.as_array().unwrap()[0].get("total_bytes").is_some());

    let disk_json = run_capture(&mut engine, "get disk usage then as json");
    let disk: serde_json::Value = serde_json::from_str(disk_json.trim()).unwrap();
    assert!(!disk.as_array().unwrap().is_empty());
}

#[test]
fn test_universal_path_events_vault_trash_and_preview() {
    let _guard = V2_ENV_LOCK.lock().unwrap();
    let tmp = tempdir().unwrap();
    let rc_file = tmp.path().join(".testrc");
    let events_file = tmp.path().join("events.jsonl");
    let vault_file = tmp.path().join("vault.db");
    let trash_dir = tmp.path().join("Trash");
    let bin_dir = tmp.path().join("custom_bin");
    let sample_file = tmp.path().join("victim.txt");
    let csv_file = tmp.path().join("users.csv");

    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(&sample_file, "temporary secret data").unwrap();
    fs::write(&csv_file, "name,role\nAlice,admin\nBob,user\n").unwrap();

    std::env::set_var("HSB_RC_FILE", &rc_file);
    std::env::set_var("HSB_EVENTS_LOG", &events_file);
    std::env::set_var("HSB_VAULT_PATH", &vault_file);
    std::env::set_var("HSB_TRASH_DIR", &trash_dir);

    let mut engine = Engine::new();
    let script = format!(
        r#"
add "{bin}" to user path
log event "service booted" with level "info"
log event "disk threshold critical" with level "error"
save secret "deploy_token" as "tok-abc-999"
set loaded_tok to read secret "deploy_token"
"#,
        bin = bin_dir.display(),
    );
    engine.eval_source(&script).unwrap();

    let rc_contents = fs::read_to_string(&rc_file).unwrap();
    assert!(rc_contents.contains(&bin_dir.display().to_string()));

    let err_count = run_capture(
        &mut engine,
        r#"get event logs where level is "error" then count lines"#,
    );
    assert_eq!(err_count.trim(), "1");

    assert_eq!(
        engine.get_var("loaded_tok").unwrap(),
        Value::String("tok-abc-999".to_string())
    );

    // QuickLook preview
    let csv_preview = run_capture(&mut engine, &format!(r#"preview "{}""#, csv_file.display()));
    assert!(csv_preview.contains("Alice"));
    assert!(csv_preview.contains("admin"));

    // Remove PATH, delete secret, trash file, empty trash
    let cleanup = format!(
        r#"
remove "{bin}" from user path
delete secret "deploy_token"
trash "{victim}"
"#,
        bin = bin_dir.display(),
        victim = sample_file.display(),
    );
    engine.eval_source(&cleanup).unwrap();
    assert!(!sample_file.exists());
    assert!(trash_dir.join("victim.txt").is_file());
    assert!(!fs::read_to_string(&rc_file).unwrap().contains(&bin_dir.display().to_string()));

    engine.eval_source("empty trash").unwrap();
    assert_eq!(fs::read_dir(&trash_dir).unwrap().count(), 0);

    std::env::remove_var("HSB_RC_FILE");
    std::env::remove_var("HSB_EVENTS_LOG");
    std::env::remove_var("HSB_VAULT_PATH");
    std::env::remove_var("HSB_TRASH_DIR");
}

#[test]
fn test_shell_transpiler_bash_zsh_pwsh() {
    let script = r#"
set name to "Hashbrowny"
set items to ["alpha", "beta"]
define greet with who do
    show "Hello {who}"
end
if name equals "Hashbrowny" then
    call greet with name
else
    show "unknown"
end
for each item in items do
    show item
end
read file "Cargo.toml" then count lines saving output to "lines.txt"
"#;

    let bash_out = compile_source(script, TargetShell::Bash).unwrap();
    assert!(bash_out.starts_with("#!/usr/bin/env bash"));
    assert!(bash_out.contains("name=\"Hashbrowny\""));
    assert!(bash_out.contains("greet() {"));
    assert!(bash_out.contains("wc -l"));

    // Validate generated Bash script syntax directly via `bash -n`
    let tmp = tempdir().unwrap();
    let bash_path = tmp.path().join("compiled.sh");
    fs::write(&bash_path, &bash_out).unwrap();
    let status = Command::new("bash").arg("-n").arg(&bash_path).status().unwrap();
    assert!(status.success(), "Generated bash failed syntax check:\n{}", bash_out);

    let zsh_out = compile_source(script, TargetShell::Zsh).unwrap();
    assert!(zsh_out.starts_with("#!/usr/bin/env zsh"));

    let pwsh_out = compile_source(script, TargetShell::Pwsh).unwrap();
    assert!(pwsh_out.contains("$name = \"Hashbrowny\""));
    assert!(pwsh_out.contains("function greet {"));
    assert!(pwsh_out.contains("Measure-Object -Line"));
}

#[test]
fn test_wasmi_sandbox_plugin_and_module_loading() {
    let _guard = V2_ENV_LOCK.lock().unwrap();
    // WAT plugin reading input + scoped env key "GREETING", denying "SECRET_HOST_VAR", logging & echoing
    let wat_src = r#"
(module
  (import "hsb" "hsb_read_input" (func $read_input (param i32 i32) (result i32)))
  (import "hsb" "hsb_write_output" (func $write_output (param i32 i32) (result i32)))
  (import "hsb" "hsb_log" (func $log (param i32 i32) (result i32)))
  (import "hsb" "hsb_get_env" (func $get_env (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "GREETING")
  (data (i32.const 16) "SECRET_HOST_VAR")
  (data (i32.const 48) "wasm-log-ok")
  (data (i32.const 64) ":")
  (func (export "hsb_main") (result i32)
    (local $env_len i32)
    (local $in_len i32)
    (local $secret_res i32)
    ;; log message
    (drop (call $log (i32.const 48) (i32.const 11)))
    ;; read allowed env var "GREETING" into 128
    (local.set $env_len (call $get_env (i32.const 0) (i32.const 8) (i32.const 128) (i32.const 64)))
    ;; try denied env var "SECRET_HOST_VAR" -> must return -1
    (local.set $secret_res (call $get_env (i32.const 16) (i32.const 15) (i32.const 192) (i32.const 64)))
    (if (i32.ne (local.get $secret_res) (i32.const -1))
      (then (return (i32.const 9)))
    )
    ;; write greeting env + ":" + input
    (if (i32.gt_s (local.get $env_len) (i32.const 0))
      (then (drop (call $write_output (i32.const 128) (local.get $env_len))))
    )
    (drop (call $write_output (i32.const 64) (i32.const 1)))
    (local.set $in_len (call $read_input (i32.const 256) (i32.const 128)))
    (if (i32.gt_s (local.get $in_len) (i32.const 0))
      (then (drop (call $write_output (i32.const 256) (local.get $in_len))))
    )
    (i32.const 0)
  )
)
"#;
    let wasm_bytes = wat::parse_str(wat_src).unwrap();

    std::env::set_var("SECRET_HOST_VAR", "must-stay-hidden");
    let mut allowed = HashMap::new();
    allowed.insert("GREETING".to_string(), "Hi".to_string());
    let direct_res = run_wasm_bytes(&wasm_bytes, b"world", allowed).unwrap();
    assert_eq!(direct_res.exit_code, 0);
    assert_eq!(String::from_utf8_lossy(&direct_res.output), "Hi:world");
    assert_eq!(direct_res.logs, vec!["wasm-log-ok".to_string()]);
    std::env::remove_var("SECRET_HOST_VAR");

    // Package + install + load module + execute as verb in pipeline
    let tmp = tempdir().unwrap();
    let pkgs_dir = tmp.path().join("pkgs");
    let reg_dir = tmp.path().join("reg");
    let mod_src = tmp.path().join("wasm_greeter_pkg");
    let consumer = tmp.path().join("consumer");
    fs::create_dir_all(&mod_src).unwrap();
    fs::create_dir_all(&consumer).unwrap();

    fs::write(
        mod_src.join("hashbrowny.toml"),
        "[package]\nname = \"wasm_greeter\"\nversion = \"0.2.0\"\nentry = \"plugin.wasm\"\n",
    )
    .unwrap();
    fs::write(mod_src.join("plugin.wasm"), &wasm_bytes).unwrap();

    std::env::set_var("HSB_PACKAGES_DIR", &pkgs_dir);
    std::env::set_var("HSB_REGISTRY_DIR", &reg_dir);

    let archive = publish_package(&mod_src).unwrap();
    assert!(archive.is_file());
    let installed = install_package(&consumer, Some(mod_src.to_str().unwrap())).unwrap();
    assert_eq!(installed, vec!["wasm_greeter".to_string()]);

    let mut engine = Engine::new();
    engine
        .eval_source("set GREETING to \"Hola\"\nload module \"wasm_greeter\"")
        .unwrap();
    let out = run_capture(&mut engine, "wasm_greeter \"amigo\"");
    assert_eq!(out, "Hola:amigo");

    std::env::remove_var("HSB_PACKAGES_DIR");
    std::env::remove_var("HSB_REGISTRY_DIR");
}

#[test]
fn test_lsp_json_rpc_lifecycle() {
    let mut input_bytes = Vec::new();
    let reqs = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file:///test.hsb",
                    "languageId": "hashbrowny",
                    "version": 1,
                    "text": "define greet with who do\n    show \"Hi {who}\"\nend\nquery json \"a.b\" in \"x.json\"\n"
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/documentSymbol",
            "params": {"textDocument": {"uri": "file:///test.hsb"}}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/hover",
            "params": {"textDocument": {"uri": "file:///test.hsb"}, "position": {"line": 3, "character": 2}}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/completion",
            "params": {"textDocument": {"uri": "file:///test.hsb"}, "position": {"line": 3, "character": 10}}
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": "file:///test.hsb", "version": 2},
                "contentChanges": [{"text": "show \"ok\"\nset broken to\n"}]
            }
        }),
        json!({"jsonrpc": "2.0", "id": 5, "method": "shutdown"}),
        json!({"jsonrpc": "2.0", "method": "exit"}),
    ];

    for r in &reqs {
        write_lsp_message(&mut input_bytes, r).unwrap();
    }

    let mut out_bytes = Vec::new();
    serve_lsp(BufReader::new(Cursor::new(input_bytes)), &mut out_bytes).unwrap();

    let mut reader = BufReader::new(Cursor::new(out_bytes));
    let mut messages = Vec::new();
    while let Some(msg) = read_lsp_message(&mut reader).unwrap() {
        messages.push(msg);
    }

    // 1. initialize response
    assert_eq!(messages[0]["id"], 1);
    assert_eq!(messages[0]["result"]["serverInfo"]["name"], "hashbrowny-lsp");

    // 2. didOpen clean diagnostics
    assert_eq!(messages[1]["method"], "textDocument/publishDiagnostics");
    assert_eq!(messages[1]["params"]["diagnostics"].as_array().unwrap().len(), 0);

    // 3. documentSymbol contains `greet`
    assert_eq!(messages[2]["id"], 2);
    assert_eq!(messages[2]["result"][0]["name"], "greet");

    // 4. hover on `query json`
    assert_eq!(messages[3]["id"], 3);
    assert!(messages[3]["result"]["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("query json"));

    // 5. completion items
    assert_eq!(messages[4]["id"], 4);
    assert!(!messages[4]["result"]["items"].as_array().unwrap().is_empty());

    // 6. didChange broken syntax produces exact line 1 diagnostic
    assert_eq!(messages[5]["method"], "textDocument/publishDiagnostics");
    let diags = messages[5]["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["range"]["start"]["line"], 1);

    // 7. shutdown
    assert_eq!(messages[6]["id"], 5);
}

#[test]
fn test_dry_run_trace_and_step_debugger() {
    let tmp = tempdir().unwrap();
    let victim_dir = tmp.path().join("would_be_created");

    let mut dry_engine = Engine::new();
    dry_engine.set_execution_mode(ExecutionMode::DryRun);
    dry_engine
        .eval_source(&format!(
            r#"
set folder_name to "{}"
make directory folder_name
"#,
            victim_dir.display()
        ))
        .unwrap();
    assert!(!victim_dir.exists(), "DryRun must NOT mutate filesystem");
    assert!(!dry_engine.debug.dry_run_plan.is_empty());

    let mut trace_engine = Engine::new();
    trace_engine.set_execution_mode(ExecutionMode::Trace);
    trace_engine
        .eval_source("set counter to 42\nshow \"count={counter}\"")
        .unwrap();
    assert!(trace_engine
        .debug
        .trace_log
        .iter()
        .any(|l| l.contains("var counter = 42")));

    // Interactive step debugger prompt test
    let mut vars = BTreeMap::new();
    vars.insert("counter".to_string(), Value::Int(42));
    let mut input = BufReader::new(Cursor::new(b"vars\nprint counter\ncontinue\n" as &[u8]));
    let mut output = Vec::new();
    let action =
        prompt_debug_step(&mut input, &mut output, 1, "set counter to 42", &vars).unwrap();
    assert!(matches!(action, DebugPromptAction::Continue));
    let out_str = String::from_utf8_lossy(&output);
    assert!(out_str.contains("counter = 42"));
}

#[test]
fn test_v2_perfection_caret_diagnostics_concurrent_fn_and_bg_chain() {
    // 1. Caret diagnostics + Did you mean
    let broken_src = "set ok to 1\nset broken to\n";
    let diag = parse_script_with_diagnostics(broken_src).unwrap_err();
    assert_eq!(diag.line, 2);
    let rendered = diag.render(broken_src);
    assert!(rendered.contains("Error at line 2"));
    assert!(rendered.contains("^^^"));
    assert!(suggest_command("shwo \"hi\"").unwrap().contains("show"));
    assert!(suggest_command("qurey json").unwrap().contains("query json"));

    // 2. Concurrent user-defined function streaming inside multi-stage pipeline
    let mut engine = Engine::new();
    engine
        .eval_source(
            r#"
define emit_unsorted do
    show "zeta"
    show "alpha"
    show "beta"
end
"#,
        )
        .unwrap();
    let sorted = run_capture(&mut engine, "emit_unsorted then sort lines");
    assert_eq!(sorted, "alpha\nbeta\nzeta");

    // 3. Compound `CommandChain` backgrounding (`in background` after `and if that succeeds`)
    let tmp = tempdir().unwrap();
    let out_file = tmp.path().join("bg_chain.txt");
    engine
        .eval_source(&format!(
            r#"wait 20 milliseconds and if that succeeds show "bg_chain_ok" saving output to "{}" in background"#,
            out_file.display()
        ))
        .unwrap();
    assert_eq!(engine.jobs.active_jobs().len(), 1);
    let mut job = engine.jobs.remove_job(1).unwrap();
    for h in job.worker_threads.drain(..) {
        h.join().unwrap();
    }
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(fs::read_to_string(&out_file).unwrap().trim(), "bg_chain_ok");

    // 4. `hsb --studio` palette & IntelliSense surface all v2 commands automatically
    let palette = PaletteIndex::build(&engine);
    assert!(palette
        .search("query json")
        .iter()
        .any(|e| e.verb == "query json"));
    assert!(palette
        .search("save secret")
        .iter()
        .any(|e| e.verb == "save secret"));
    assert!(global_registry().iter().any(|s| s.verb == "get system info"));
    assert!(global_registry().iter().any(|s| s.verb == "run wasm"));
    assert!(!predict_next_tokens("trash ").is_empty());
}
