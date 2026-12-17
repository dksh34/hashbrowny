//! Integration Tests for Hashbrowny v5 ("Project Autopilot & Complete Daily-Driver Edition", `tests/v5_autopilot.rs`)

use hashbrowny::builders::doctor::diagnose_last_error;
use hashbrowny::compiler::{compile_source, TargetShell};
use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::parse_script;
use hashbrowny::grammar::registry::find_command;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::tempdir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn capture_engine(src: &str, engine: &mut Engine) -> (i32, String) {
    let prog = parse_script(src).unwrap();
    let hashbrowny::grammar::ast::Statement::CommandChain(chain) = &prog.statements[0] else {
        panic!("Expected command chain statement in capture_engine: {}", src);
    };
    let out = engine.capture_pipeline_output(&chain.first).unwrap();
    (engine.last_exit_code, out)
}

fn send_http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (String, String, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    let req = if let Some(b) = body {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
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

    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        if n == 0 || line.trim().is_empty() {
            break;
        }
        headers.push_str(&line);
    }
    let mut raw_body = String::new();
    reader.read_to_string(&mut raw_body).unwrap();
    (status, headers, raw_body)
}

fn wait_for_port_file(port_file: &Path) -> u16 {
    for _ in 0..100 {
        if let Ok(txt) = fs::read_to_string(port_file) {
            if let Ok(p) = txt.trim().parse::<u16>() {
                if p > 0 {
                    return p;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("Timed out waiting for bound port file '{}'", port_file.display());
}

#[test]
fn test_v5_project_autopilot_discovery_open_start_clean_cloc_and_generators() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig_cwd = std::env::current_dir().unwrap();

    let dir = tempdir().unwrap();
    let ws = dir.path().join("workspace");
    let non_project = dir.path().join("empty_folder");
    let trash_dir = dir.path().join("trash");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&non_project).unwrap();
    fs::create_dir_all(&trash_dir).unwrap();

    // Rust project with heavy target dir
    let rust_proj = ws.join("my-rust-app");
    fs::create_dir_all(rust_proj.join("src")).unwrap();
    fs::create_dir_all(rust_proj.join(".git")).unwrap();
    fs::create_dir_all(rust_proj.join("target/debug")).unwrap();
    fs::write(rust_proj.join("Cargo.toml"), "[package]\nname = \"my-rust-app\"\n").unwrap();
    fs::write(
        rust_proj.join("src/main.rs"),
        "fn main() {\n\n    println!(\"hello\");\n}\n",
    )
    .unwrap();
    fs::write(rust_proj.join("target/debug/blob"), vec![b'X'; 4096]).unwrap();

    // Node project with package.json
    let node_proj = ws.join("web-ui");
    fs::create_dir_all(&node_proj).unwrap();
    fs::write(
        node_proj.join("package.json"),
        r#"{"name":"web-ui","scripts":{"dev":"vite"}}"#,
    )
    .unwrap();

    // Python + Hashbrowny projects
    let py_proj = ws.join("py-api");
    fs::create_dir_all(&py_proj).unwrap();
    fs::write(py_proj.join("requirements.txt"), "flask\n").unwrap();
    fs::write(py_proj.join("app.py"), "print('hi')\n").unwrap();

    let hsb_proj = ws.join("hsb-svc");
    fs::create_dir_all(&hsb_proj).unwrap();
    fs::write(
        hsb_proj.join("hashbrowny.toml"),
        "[package]\nname = \"hsb-svc\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        hsb_proj.join("app_test.hsb"),
        "test \"watch check\" do\n  assert 1 plus 1 equals 2\nend\n",
    )
    .unwrap();

    std::env::set_var("HSB_PROJECTS_ROOT", &ws);
    std::env::set_var("HSB_DRY_PROJECT_START", "1");
    std::env::set_var("HSB_TRASH_DIR", &trash_dir);

    let mut engine = Engine::new();
    engine.cwd = non_project.clone();
    std::env::set_current_dir(&non_project).unwrap();

    // 1. list projects + structured filter
    let (code, out) = capture_engine("list projects then where stack equals \"rust\" then select name, has_git", &mut engine);
    assert_eq!(code, 0);
    assert!(out.contains("my-rust-app") && out.contains("true"), "got:\n{}", out);

    // 2. open project by name updates engine.cwd
    let (code, _) = capture_engine("open project \"my-rust-app\"", &mut engine);
    assert_eq!(code, 0);
    assert_eq!(
        fs::canonicalize(&engine.cwd).unwrap(),
        fs::canonicalize(&rust_proj).unwrap()
    );

    // 3. start project OUTSIDE any project auto-prompts via choose_prompt -> picks web-ui (4th sorted) and defaults to port 5000
    engine.cwd = non_project.clone();
    std::env::set_current_dir(&non_project).unwrap();
    // Alphabetical order: hsb-svc (1), my-rust-app (2), py-api (3), web-ui (4)
    let reader: Box<dyn BufRead + Send> = Box::new(Cursor::new(b"4\n".to_vec()));
    engine.input_override = Some(Arc::new(Mutex::new(reader)));
    let (code, out) = capture_engine("start project", &mut engine);
    assert_eq!(code, 0);
    assert!(out.contains("on port 5000"), "got:\n{}", out);
    assert!(out.contains("PORT=5000"), "got:\n{}", out);
    assert!(out.contains("--port 5000"), "got:\n{}", out);
    assert_eq!(
        fs::canonicalize(&engine.cwd).unwrap(),
        fs::canonicalize(&node_proj).unwrap()
    );
    engine.input_override = None;

    // 4. custom port override (`start project on port 8080`)
    let (code, out) = capture_engine("start project on port 8080", &mut engine);
    assert_eq!(code, 0);
    assert!(out.contains("on port 8080") && out.contains("PORT=8080"), "got:\n{}", out);

    // 5. clean project moves `target` to Universal Safe Trash & count code lines
    let (code, _) = capture_engine("open project \"my-rust-app\"", &mut engine);
    assert_eq!(code, 0);
    let (code, out) = capture_engine("clean project", &mut engine);
    assert_eq!(code, 0);
    assert!(!rust_proj.join("target").exists());
    assert!(trash_dir.join("target").exists());
    assert!(out.contains("Cleaned 1 build/cache directory(s)"), "got:\n{}", out);

    let (code, out) = capture_engine("count code lines then where language equals \"Rust\" then select language, files, lines, blank_lines", &mut engine);
    assert_eq!(code, 0);
    assert!(out.contains("Rust") && out.contains("3"), "got:\n{}", out);

    // 6. generate gitignore & generate readme
    let (code, _) = capture_engine("generate gitignore for \"rust\"", &mut engine);
    assert_eq!(code, 0);
    assert!(fs::read_to_string(rust_proj.join(".gitignore")).unwrap().contains("/target/"));

    let (code, _) = capture_engine("generate readme for \"DemoApp\"", &mut engine);
    assert_eq!(code, 0);
    assert!(fs::read_to_string(rust_proj.join("README.md")).unwrap().contains("# DemoApp"));

    // 7. watch and test (with HSB_WATCH_MAX_EVENTS=1)
    let (code, _) = capture_engine("open project \"hsb-svc\"", &mut engine);
    assert_eq!(code, 0);
    std::env::set_var("HSB_WATCH_MAX_EVENTS", "1");
    std::env::set_var("HSB_WATCH_INTERVAL_MS", "30");
    let watch_target = hsb_proj.join("app_test.hsb");
    let changer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        fs::write(
            &watch_target,
            "test \"watch check\" do\n  assert 2 plus 2 equals 4\nend\n",
        )
        .unwrap();
    });
    let (code, out) = capture_engine("watch and test", &mut engine);
    changer.join().unwrap();
    assert_eq!(code, 0);
    assert!(out.contains("1 passed, 0 failed"), "got:\n{}", out);

    std::env::remove_var("HSB_PROJECTS_ROOT");
    std::env::remove_var("HSB_DRY_PROJECT_START");
    std::env::remove_var("HSB_TRASH_DIR");
    std::env::remove_var("HSB_WATCH_MAX_EVENTS");
    std::env::remove_var("HSB_WATCH_INTERVAL_MS");
    std::env::set_current_dir(&orig_cwd).unwrap();
}

#[test]
fn test_v5_http_static_and_programmable_webhook_server() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();

    // 1. Static folder server
    let site_dir = dir.path().join("site");
    fs::create_dir_all(&site_dir).unwrap();
    fs::write(site_dir.join("index.html"), "<h1>Hello Hashbrowny v5</h1>").unwrap();
    fs::write(dir.path().join("secret.txt"), "top-secret").unwrap();

    let static_port_file = dir.path().join("static.port");
    std::env::set_var("HSB_SERVER_PORT_FILE", &static_port_file);
    std::env::set_var("HSB_SERVER_MAX_REQUESTS", "2");

    let site_str = site_dir.display().to_string();
    let static_handle = std::thread::spawn(move || {
        let mut eng = Engine::new();
        eng.eval_source(&format!("serve folder \"{}\" on port 0", site_str))
            .unwrap()
    });

    let static_port = wait_for_port_file(&static_port_file);
    let addr: SocketAddr = format!("127.0.0.1:{}", static_port).parse().unwrap();

    let (st1, hdr1, body1) = send_http(addr, "GET", "/", None);
    assert!(st1.contains("200 OK"), "status: {}", st1);
    assert!(hdr1.to_ascii_lowercase().contains("text/html"), "hdr: {}", hdr1);
    assert!(body1.contains("Hello Hashbrowny v5"));

    let (st2, _, _) = send_http(addr, "GET", "/../secret.txt", None);
    assert!(st2.contains("403"), "expected 403 traversal block, got: {}", st2);
    assert_eq!(static_handle.join().unwrap(), 0);

    // 2. Programmable webhook/REST server (`listen on port ...`)
    let listen_port_file = dir.path().join("listen.port");
    std::env::set_var("HSB_SERVER_PORT_FILE", &listen_port_file);
    std::env::set_var("HSB_SERVER_MAX_REQUESTS", "2");

    let listen_src = r#"
listen on port 0 do
  when get "/health" do
    respond with json "ok"
  end
  when post "/echo" saving body to payload do
    respond with text "got:{payload}"
  end
end
"#;
    let listen_handle = std::thread::spawn(move || {
        let mut eng = Engine::new();
        eng.eval_source(listen_src).unwrap()
    });

    let listen_port = wait_for_port_file(&listen_port_file);
    let laddr: SocketAddr = format!("127.0.0.1:{}", listen_port).parse().unwrap();

    let (lst1, lhdr1, lbody1) = send_http(laddr, "GET", "/health", None);
    assert!(lst1.contains("200 OK"));
    assert!(lhdr1.to_ascii_lowercase().contains("application/json"));
    assert_eq!(lbody1, "\"ok\"");

    let (lst2, _, lbody2) = send_http(laddr, "POST", "/echo", Some("webhook-payload"));
    assert!(lst2.contains("200 OK"));
    assert_eq!(lbody2, "got:webhook-payload");
    assert_eq!(listen_handle.join().unwrap(), 0);

    std::env::remove_var("HSB_SERVER_PORT_FILE");
    std::env::remove_var("HSB_SERVER_MAX_REQUESTS");
}

#[test]
fn test_v5_content_addressed_snapshots_and_gc() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let snap_root = dir.path().join("snaps");
    let src_dir = dir.path().join("work");
    let restore_dir = dir.path().join("restored");
    fs::create_dir_all(src_dir.join("nested")).unwrap();
    // Same content in 2 files should deduplicate to a single SHA-256 blob!
    fs::write(src_dir.join("a.txt"), "identical-content").unwrap();
    fs::write(src_dir.join("nested/b.txt"), "identical-content").unwrap();
    fs::write(src_dir.join("c.txt"), "unique-content").unwrap();

    std::env::set_var("HSB_SNAPSHOTS_DIR", &snap_root);

    let mut eng = Engine::new();
    let (code, out) = capture_engine(
        &format!("snapshot folder \"{}\" as \"v1\"", src_dir.display()),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("3 file(s)"), "got:\n{}", out);

    // Deduplication check: 3 files, 2 unique hashes -> 2 blobs
    let blobs_count = fs::read_dir(snap_root.join("blobs")).unwrap().count();
    assert_eq!(blobs_count, 2, "expected SHA-256 deduplication to store 2 blobs");

    let (code, out) = capture_engine("list snapshots then select name, files", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("v1") && out.contains("3"), "got:\n{}", out);

    // Mutate original workspace, restore to clean destination, verify parity
    fs::write(src_dir.join("a.txt"), "corrupted").unwrap();
    let (code, _) = capture_engine(
        &format!("restore snapshot \"v1\" to \"{}\"", restore_dir.display()),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert_eq!(fs::read_to_string(restore_dir.join("a.txt")).unwrap(), "identical-content");
    assert_eq!(
        fs::read_to_string(restore_dir.join("nested/b.txt")).unwrap(),
        "identical-content"
    );
    assert_eq!(fs::read_to_string(restore_dir.join("c.txt")).unwrap(), "unique-content");

    // Delete snapshot -> garbage-collects all blobs
    let (code, out) = capture_engine("delete snapshot \"v1\"", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("garbage-collected 2 blob(s)"), "got:\n{}", out);
    assert_eq!(fs::read_dir(snap_root.join("blobs")).unwrap().count(), 0);

    std::env::remove_var("HSB_SNAPSHOTS_DIR");
}

#[test]
fn test_v5_pure_english_patterns_extract_filter_replace() {
    let dir = tempdir().unwrap();
    let log_file = dir.path().join("app.log");
    fs::write(
        &log_file,
        "2026-12-17 INFO user alice@example.com from 10.0.0.5\n\
         2026-12-18 ERROR code 503 for bob@corp.org from 192.168.1.1\n\
         2026-12-19 ERROR code 404\n",
    )
    .unwrap();

    let mut eng = Engine::new();

    // Extract from file as named field
    let (code, out) = capture_engine(
        &format!(
            "extract pattern \"email\" as \"contact\" from \"{}\" then select line, contact",
            log_file.display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("alice@example.com") && out.contains("bob@corp.org"), "got:\n{}", out);

    // Piped extract pattern
    let (code, out) = capture_engine(
        &format!(
            "read file \"{}\" then extract pattern \"date\" as \"day\" then select day",
            log_file.display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("2026-12-17") && out.contains("2026-12-19"), "got:\n{}", out);

    // Keep lines matching pattern + replace pattern
    let (code, out) = capture_engine(
        &format!(
            "read file \"{}\" then keep lines matching pattern \"ERROR code digits\" then replace pattern \"ip\" with \"[REDACTED]\"",
            log_file.display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(!out.contains("INFO"));
    assert!(out.contains("ERROR code 503 for bob@corp.org from [REDACTED]"), "got:\n{}", out);
    assert!(out.contains("ERROR code 404"));
}

#[test]
fn test_v5_doctor_fix_last_error_and_headless_monitor() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let home = dir.path().join("hsb_home");
    let cfg = dir.path().join("hsb_cfg");

    std::env::set_var("HSB_HOME_DIR", &home);
    std::env::set_var("HSB_CONFIG_DIR", &cfg);

    let mut eng = Engine::new();

    // 1. Audit shows missing dirs before fix
    let (code, out) = capture_engine("run system doctor then where status equals \"warn\" then select check, status", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("hsb_home_dir") && out.contains("config_registry"), "got:\n{}", out);

    // 2. Repair fixes them (`repair system setup`)
    let (code, out) = capture_engine("repair system setup then where fixed equals true then select check, status, fixed", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("hsb_home_dir") && out.contains("config_registry"), "got:\n{}", out);
    assert!(home.join("packages").is_dir());
    assert!(cfg.join("registry.db").is_file());

    // 3. CLI `hsb doctor --fix`
    let cli_out = Command::new(env!("CARGO_BIN_EXE_hsb"))
        .args(["doctor", "--fix"])
        .env("HSB_HOME_DIR", &home)
        .env("HSB_CONFIG_DIR", &cfg)
        .output()
        .unwrap();
    assert!(cli_out.status.success());
    let cli_txt = String::from_utf8_lossy(&cli_out.stdout);
    assert!(cli_txt.contains("hsb_home_dir") && cli_txt.contains("ok"));

    // 4. Error diagnosis helpers + `fix last error`
    let perm_diag = diagnose_last_error(Some("open \"/etc/shadow\""), Some("Permission denied (os error 13)"));
    assert!(perm_diag.contains("change permissions"));
    let port_diag = diagnose_last_error(Some("serve folder \".\" on port 5000"), Some("Address already in use on port 5000"));
    assert!(port_diag.contains("stop process on port 5000"));
    let typo_diag = diagnose_last_error(Some("lst files"), Some("Syntax error"));
    assert!(typo_diag.contains("Did you mean:"));

    // Live session error memory -> `fix last error` (command not found returns exit 127)
    let bad_code = eng.eval_source("shw \"hi\"").unwrap();
    assert_ne!(bad_code, 0);
    let (code, out) = capture_engine("fix last error", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("Last failure") && out.contains("Did you mean"), "got:\n{}", out);

    // 5. Headless monitor TUI rendering
    std::env::set_var("HSB_MONITOR_MAX_TICKS", "2");
    let (code, out) = capture_engine("monitor \"show hello-monitor\" every 0 seconds", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("ticks=2") && out.contains("hello-monitor"), "got:\n{}", out);

    std::env::remove_var("HSB_HOME_DIR");
    std::env::remove_var("HSB_CONFIG_DIR");
    std::env::remove_var("HSB_MONITOR_MAX_TICKS");
}

#[test]
fn test_v5_power_suite_transpiler_and_registry() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig_cwd = std::env::current_dir().unwrap();
    let dir = tempdir().unwrap();

    // Setup isolated paths
    let bm_path = dir.path().join("bookmarks.json");
    let notes_path = dir.path().join("notes.jsonl");
    let bm_target = dir.path().join("jump_target");
    fs::create_dir_all(&bm_target).unwrap();

    std::env::set_var("HSB_BOOKMARKS_PATH", &bm_path);
    std::env::set_var("HSB_NOTES_PATH", &notes_path);
    std::env::set_var("HSB_PUBLIC_IP_OVERRIDE", "203.0.113.42");

    // Local UDP listener to verify Wake-on-LAN 102-byte magic packet
    let udp_recv = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp_recv.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let udp_addr = udp_recv.local_addr().unwrap();
    std::env::set_var("HSB_WOL_TARGET", udp_addr.to_string());

    // Local HTTP endpoint for `load test url`
    let http_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    let http_srv = std::thread::spawn(move || {
        for _ in 0..6 {
            if let Ok((mut s, _)) = http_listener.accept() {
                let mut tmp = [0u8; 512];
                let _ = s.read(&mut tmp);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        }
    });

    let mut eng = Engine::new();

    // Benchmark & load test
    let (code, out) = capture_engine("benchmark \"show ok\" repeat 3 times then select runs, success_count", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("3"), "got:\n{}", out);

    let (code, out) = capture_engine(
        &format!(
            "load test url \"http://{}/ping\" requests 6 concurrency 2 then select total_requests, succeeded",
            http_addr
        ),
        &mut eng,
    );
    http_srv.join().unwrap();
    assert_eq!(code, 0);
    assert!(out.contains("6"), "got:\n{}", out);

    // Encode / decode (base64, hex, url)
    let (_, b64_enc) = capture_engine("encode \"hello hsb\" as base64", &mut eng);
    assert_eq!(b64_enc.trim(), "aGVsbG8gaHNi");
    let (_, b64_dec) = capture_engine("decode \"aGVsbG8gaHNi\" from base64", &mut eng);
    assert_eq!(b64_dec.trim(), "hello hsb");

    let (_, hex_enc) = capture_engine("encode \"AB\" as hex", &mut eng);
    assert_eq!(hex_enc.trim(), "4142");
    let (_, hex_dec) = capture_engine("decode \"4142\" from hex", &mut eng);
    assert_eq!(hex_dec.trim(), "AB");

    let (_, url_enc) = capture_engine("encode \"hi there!\" as url", &mut eng);
    assert_eq!(url_enc.trim(), "hi%20there%21");
    let (_, url_dec) = capture_engine("decode \"hi%20there%21\" from url", &mut eng);
    assert_eq!(url_dec.trim(), "hi there!");

    // UUID, timestamp, sleep, unit conversions, IPs, Wake-on-LAN
    let (_, uuid) = capture_engine("generate uuid", &mut eng);
    assert_eq!(uuid.trim().len(), 36);
    let (_, ts) = capture_engine("show current timestamp", &mut eng);
    assert!(ts.contains("T") && ts.contains("Z (epoch "));

    let (code, _) = capture_engine("sleep for 5 milliseconds", &mut eng);
    assert_eq!(code, 0);

    let (_, bytes_conv) = capture_engine("convert 2048 mb to gb", &mut eng);
    assert_eq!(bytes_conv.trim(), "2 gb");
    let (_, temp_conv) = capture_engine("convert 100 c to f", &mut eng);
    assert_eq!(temp_conv.trim(), "212 f");

    let (_, lip) = capture_engine("show local ip", &mut eng);
    assert!(!lip.trim().is_empty());
    let (_, pip) = capture_engine("show public ip", &mut eng);
    assert_eq!(pip.trim(), "203.0.113.42");

    let (code, _) = capture_engine("wake device \"AA:BB:CC:DD:EE:FF\"", &mut eng);
    assert_eq!(code, 0);
    let mut wol_buf = [0u8; 128];
    let (n, _) = udp_recv.recv_from(&mut wol_buf).unwrap();
    assert_eq!(n, 102);
    assert_eq!(&wol_buf[..6], &[0xFF; 6]);
    assert_eq!(&wol_buf[6..12], &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);

    // Bookmarks & jump
    let (code, _) = capture_engine(
        &format!("bookmark folder \"{}\" as \"tgt\"", bm_target.display()),
        &mut eng,
    );
    assert_eq!(code, 0);
    let (code, out) = capture_engine("list bookmarks then select alias, path", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("tgt"));
    let (code, _) = capture_engine("jump to \"tgt\"", &mut eng);
    assert_eq!(code, 0);
    assert_eq!(
        fs::canonicalize(&eng.cwd).unwrap(),
        fs::canonicalize(&bm_target).unwrap()
    );

    // Quick notes
    let (code, _) = capture_engine("save note \"rotate deploy keys\" tagged \"ops\"", &mut eng);
    assert_eq!(code, 0);
    let (code, _) = capture_engine("save note \"buy coffee\" tagged \"home\"", &mut eng);
    assert_eq!(code, 0);
    let (_, out) = capture_engine("list notes tagged \"ops\" then select text", &mut eng);
    assert!(out.contains("rotate deploy keys") && !out.contains("buy coffee"));
    let (_, out) = capture_engine("search notes for \"coffee\" then select tag, text", &mut eng);
    assert!(out.contains("home") && out.contains("buy coffee"));

    // Registry + transpiler parity check for every v5 command
    for verb in [
        "list projects",
        "open project",
        "start project",
        "clean project",
        "count code lines",
        "generate gitignore for",
        "generate readme for",
        "watch and test",
        "serve folder",
        "listen",
        "snapshot folder",
        "restore snapshot",
        "list snapshots",
        "delete snapshot",
        "extract pattern",
        "keep lines matching pattern",
        "replace pattern",
        "run system doctor",
        "repair system setup",
        "fix last error",
        "monitor",
        "benchmark",
        "load test url",
        "encode",
        "decode",
        "generate uuid",
        "show current timestamp",
        "sleep for",
        "convert",
        "show local ip",
        "show public ip",
        "wake device",
        "bookmark folder",
        "jump to",
        "list bookmarks",
        "save note",
        "list notes",
        "search notes for",
    ] {
        assert!(find_command(verb).is_some(), "Missing registry entry for '{}'", verb);
    }

    let sample_v5 = r#"
list projects
start project on port 5000
clean project
count code lines
serve folder "." on port 5000
snapshot folder "." as "snap1"
keep lines matching pattern "error digits"
replace pattern "ip" with "[REDACTED]"
run system doctor
generate uuid
show current timestamp
show local ip
"#;
    assert!(parse_script(sample_v5).is_ok());
    for target in [TargetShell::Bash, TargetShell::Pwsh, TargetShell::Zsh] {
        let compiled = compile_source(sample_v5, target).unwrap();
        assert!(!compiled.is_empty());
    }

    std::env::remove_var("HSB_BOOKMARKS_PATH");
    std::env::remove_var("HSB_NOTES_PATH");
    std::env::remove_var("HSB_PUBLIC_IP_OVERRIDE");
    std::env::remove_var("HSB_WOL_TARGET");
    std::env::set_current_dir(&orig_cwd).unwrap();
    let _ = Value::Null;
}
