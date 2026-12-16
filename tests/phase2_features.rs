//! Phase 2 Integration Tests: Object Pipelines, Windows/Cross-OS Builders,
//! Shims, Built-in Package Manager, and Grammar Introspection Registry

use hashbrowny::engine::value::{parse_byte_size, Value};
use hashbrowny::engine::Engine;
use hashbrowny::grammar::registry::{find_command, global_registry, predict_next_tokens, ParamType};
use hashbrowny::pkg::{init_project, install_package, publish_package, remove_package};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::thread;
use tempfile::tempdir;

/// Serialize tests that adjust process-wide test isolation env vars (`HSB_*`).
static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn test_byte_size_parsing_and_structured_object_pipeline() {
    assert_eq!(parse_byte_size("500mb"), Some(500 * 1024 * 1024));
    assert_eq!(parse_byte_size("2kb"), Some(2048));
    assert_eq!(parse_byte_size("1.5gb"), Some((1.5 * 1024.0 * 1024.0 * 1024.0) as u64));

    let dir = tempdir().unwrap();
    let json_path = dir.path().join("procs.json");
    let out_json = dir.path().join("filtered.json");
    let out_table = dir.path().join("filtered.txt");

    fs::write(
        &json_path,
        r#"[
            {"pid": 102, "name": "small-worker", "memory": 10485760},
            {"pid": 205, "name": "rust-analyzer", "memory": 734003200},
            {"pid": 150, "name": "chrome-renderer", "memory": 943718400}
        ]"#,
    )
    .unwrap();

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        read file "{src}" then from json then where memory is greater than 500mb then sort by pid then select name, pid saving output to "{out_json}"
        read file "{src}" then from json then where memory is greater than 500mb then sort by pid then select name, pid then as table saving output to "{out_table}"
        set matched to output of read file "{src}" then from json then where memory is greater than 500mb then sort by pid then select name, pid
        set matched_count to length of matched
        set first_name to matched[0][name]
    "#,
        src = json_path.display(),
        out_json = out_json.display(),
        out_table = out_table.display()
    );
    engine.eval_source(&script).unwrap();

    assert_eq!(engine.get_var("matched_count"), Some(Value::Int(2)));
    assert_eq!(
        engine.get_var("first_name"),
        Some(Value::String("chrome-renderer".to_string()))
    );

    let json_text = fs::read_to_string(&out_json).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 2);
    assert_eq!(parsed[0]["name"], "chrome-renderer");
    assert_eq!(parsed[0]["pid"], 150);
    assert_eq!(parsed[1]["name"], "rust-analyzer");
    assert_eq!(parsed[1]["pid"], 205);

    let table_text = fs::read_to_string(&out_table).unwrap();
    assert!(table_text.contains("chrome-renderer"));
    assert!(table_text.contains("rust-analyzer"));
    assert!(!table_text.contains("small-worker"));

    // Live OS process enumeration pipeline
    let live_script = r#"
        set live_procs to output of get processes where memory is greater than 0b then sort by pid then select name, pid
        set live_count to length of live_procs
    "#;
    engine.eval_source(live_script).unwrap();
    let count = engine.get_var("live_count").unwrap().as_int().unwrap();
    assert!(count >= 1, "expected at least 1 running process on host");
}

#[test]
fn test_virtualized_registry_persistence() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let reg_file = dir.path().join("registry.db");
    std::env::set_var("HSB_REGISTRY_PATH", &reg_file);

    {
        let mut engine1 = Engine::new();
        engine1
            .eval_source(
                r#"
                set config key "app/theme" to "golden-hashbrowny"
                set config key "app/port" to 8443
                set keys_list to output of list config keys under "app/"
                set keys_len to length of keys_list
            "#,
            )
            .unwrap();
        assert_eq!(engine1.get_var("keys_len"), Some(Value::Int(2)));
    }

    // Verify persistence in a brand-new Engine instance
    let mut engine2 = Engine::new();
    engine2
        .eval_source(
            r#"
            set loaded_theme to read config key "app/theme"
            set loaded_port to read config key "app/port"
            delete config key "app/theme"
            set after_delete to read config key "app/theme"
        "#,
        )
        .unwrap();

    assert_eq!(
        engine2.get_var("loaded_theme"),
        Some(Value::String("golden-hashbrowny".to_string()))
    );
    assert_eq!(engine2.get_var("loaded_port"), Some(Value::Int(8443)));
    assert_eq!(engine2.get_var("after_delete"), Some(Value::Null));

    std::env::remove_var("HSB_REGISTRY_PATH");
}

#[test]
fn test_archive_compression_and_extraction() {
    let dir = tempdir().unwrap();
    let src_dir = dir.path().join("payload");
    fs::create_dir_all(src_dir.join("nested")).unwrap();
    fs::write(src_dir.join("hello.txt"), "hello hashbrowny").unwrap();
    fs::write(src_dir.join("nested/data.hsb"), "show \"nested\"").unwrap();

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    engine
        .eval_source(
            r#"
            compress "payload" to "bundle.zip"
            extract "bundle.zip" to "out_zip"
            compress "payload" to "bundle.tar.gz"
            extract "bundle.tar.gz" to "out_tar"
        "#,
        )
        .unwrap();

    assert_eq!(
        fs::read_to_string(dir.path().join("out_zip/payload/hello.txt")).unwrap(),
        "hello hashbrowny"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("out_zip/payload/nested/data.hsb")).unwrap(),
        "show \"nested\""
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("out_tar/payload/hello.txt")).unwrap(),
        "hello hashbrowny"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("out_tar/payload/nested/data.hsb")).unwrap(),
        "show \"nested\""
    );
}

#[test]
fn test_clipboard_and_legacy_shims() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let clip_file = dir.path().join("clip.txt");
    std::env::set_var("HSB_CLIPBOARD_FILE", &clip_file);
    std::env::set_var("HSB_FORCE_SHIMS", "1");

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    engine
        .eval_source(
            r#"
            copy "phase2-clipboard-value" to clipboard
            set pasted to paste from clipboard
            show "from-pbcopy" then pbcopy
            set from_shim to output of pbpaste
            set net_info to output of ipconfig
        "#,
        )
        .unwrap();

    assert_eq!(
        engine.get_var("pasted"),
        Some(Value::String("phase2-clipboard-value".to_string()))
    );
    assert_eq!(
        engine.get_var("from_shim"),
        Some(Value::String("from-pbcopy".to_string()))
    );
    let net_str = engine.get_var("net_info").unwrap().to_string();
    assert!(!net_str.is_empty(), "ipconfig shim should return interface info");

    std::env::remove_var("HSB_CLIPBOARD_FILE");
    std::env::remove_var("HSB_FORCE_SHIMS");
}

#[test]
fn test_open_ports_and_http_network_builders() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let server_handle = thread::spawn(move || {
        // Serve 2 HTTP requests (one for fetch json, one for download)
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let req_str = String::from_utf8_lossy(&req_buf);
                if req_str.contains("/items.json") {
                    let body = r#"[{"service":"api","port":8080},{"service":"metrics","port":9090}]"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let body = "hashbrowny-downloaded-payload";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        }
    });

    let dir = tempdir().unwrap();
    let dl_path = dir.path().join("downloaded.txt");
    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        set open_port_rows to output of show open ports then where port equals {port}
        set found_ports to length of open_port_rows
        set api_rows to output of fetch json from "http://127.0.0.1:{port}/items.json" then where port is greater than 8500
        set api_service to api_rows[0][service]
        download "http://127.0.0.1:{port}/file.txt" to "{dl}"
    "#,
        port = port,
        dl = dl_path.display()
    );
    engine.eval_source(&script).unwrap();

    assert!(
        engine.get_var("found_ports").unwrap().as_int().unwrap() >= 1,
        "expected show open ports to detect bound TcpListener port {}",
        port
    );
    assert_eq!(
        engine.get_var("api_service"),
        Some(Value::String("metrics".to_string()))
    );
    assert_eq!(
        fs::read_to_string(&dl_path).unwrap(),
        "hashbrowny-downloaded-payload"
    );

    let _ = server_handle.join();
}

#[test]
fn test_universal_scheduler_hermetic() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let sched_dir = dir.path().join("schedules");
    let script_path = dir.path().join("nightly.hsb");
    fs::write(&script_path, "show \"nightly tick\"\n").unwrap();

    std::env::set_var("HSB_SCHEDULER_DIR", &sched_dir);

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    engine
        .eval_source(
            r#"
            schedule "nightly.hsb" every 15 minutes as "nightly-job"
            set tasks to output of list scheduled tasks
            set task_count to length of tasks
            set task_name to tasks[0][name]
            unschedule "nightly-job"
            set after_unsched to output of list scheduled tasks
            set after_count to length of after_unsched
        "#,
        )
        .unwrap();

    assert_eq!(engine.get_var("task_count"), Some(Value::Int(1)));
    assert_eq!(
        engine.get_var("task_name"),
        Some(Value::String("nightly-job".to_string()))
    );
    assert_eq!(engine.get_var("after_count"), Some(Value::Int(0)));

    std::env::remove_var("HSB_SCHEDULER_DIR");
}

#[test]
fn test_builtin_package_manager_and_load_module() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let pkg_store = dir.path().join("pkg_store");
    let reg_store = dir.path().join("reg_store");
    std::env::set_var("HSB_PACKAGES_DIR", &pkg_store);
    std::env::set_var("HSB_REGISTRY_DIR", &reg_store);

    // 1. Create and publish a reusable `.hsb` module
    let mod_src_dir = dir.path().join("greet-mod");
    fs::create_dir_all(&mod_src_dir).unwrap();
    init_project(&mod_src_dir, Some("greet-mod")).unwrap();
    fs::write(
        mod_src_dir.join("main.hsb"),
        r#"
        define module_greet with who do
            return "module-hi:" + who
        end
    "#,
    )
    .unwrap();
    let published_tar = publish_package(&mod_src_dir).unwrap();
    assert!(published_tar.is_file());

    // 2. Initialize a consumer project and install the module via English + CLI API
    let app_dir = dir.path().join("consumer-app");
    fs::create_dir_all(&app_dir).unwrap();
    init_project(&app_dir, Some("consumer-app")).unwrap();
    assert!(app_dir.join("hashbrowny.toml").is_file());
    assert!(app_dir.join("hashbrowny.lock").is_file());

    let installed = install_package(&app_dir, Some("greet-mod")).unwrap();
    assert_eq!(installed, vec!["greet-mod".to_string()]);

    let mut engine = Engine::new();
    engine.cwd = app_dir.clone();
    engine
        .eval_source(
            r#"
            load module "greet-mod"
            set msg to output of call module_greet with "Hashbrowny"
        "#,
        )
        .unwrap();
    assert_eq!(
        engine.get_var("msg"),
        Some(Value::String("module-hi:Hashbrowny".to_string()))
    );

    // 3. Remove the module
    remove_package(&app_dir, "greet-mod").unwrap();
    assert!(!pkg_store.join("greet-mod").exists());

    std::env::remove_var("HSB_PACKAGES_DIR");
    std::env::remove_var("HSB_REGISTRY_DIR");
}

#[test]
fn test_grammar_introspection_registry() {
    let reg = global_registry();
    assert!(reg.len() >= 45);

    let spec = find_command("stop process on port").expect("command should exist in registry");
    assert_eq!(spec.params[0].param_type, ParamType::Port);

    let preds = predict_next_tokens("get processes ");
    assert!(preds.iter().any(|p| p.token == "where"));

    let pipe_preds = predict_next_tokens("show open ports then ");
    assert!(pipe_preds.len() >= 40);
}
