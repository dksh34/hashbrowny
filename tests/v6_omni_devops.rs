//! Integration Tests for Hashbrowny v6 ("Omni-Terminal & DevOps Autopilot Edition", `tests/v6_omni_devops.rs`)

use hashbrowny::compiler::{compile_source, TargetShell};
use hashbrowny::engine::Engine;
use hashbrowny::grammar::parse_script;
use hashbrowny::grammar::registry::find_command;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use tempfile::tempdir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct CwdGuard(std::path::PathBuf);
impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

fn write_mock_script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{}", body)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn capture_cmd(src: &str, engine: &mut Engine) -> (i32, String) {
    let prog = parse_script(src).unwrap();
    let hashbrowny::grammar::ast::Statement::CommandChain(chain) = &prog.statements[0] else {
        panic!("Expected command chain: {}", src);
    };
    let out = engine.capture_pipeline_output(&chain.first).unwrap();
    (engine.last_exit_code, out)
}

#[test]
fn test_v6_docker_podman_containerize_stats_and_compose() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard(std::env::current_dir().unwrap());
    let dir = tempdir().unwrap();

    let log_file = dir.path().join("container_calls.log");
    let mock_docker = dir.path().join("mock_docker.sh");
    write_mock_script(
        &mock_docker,
        &format!(
            r#"echo "DOCKER: $*" >> "{log}"
if [ "$1" = "stats" ]; then
  echo '{{"Name":"web","CPUPerc":"12.5%","MemUsage":"64MiB / 1GiB","NetIO":"1MB / 2MB","PIDs":"8"}}'
  echo '{{"Name":"worker","CPUPerc":"1.0%","MemUsage":"16MiB / 1GiB","NetIO":"10KB / 5KB","PIDs":"2"}}'
  exit 0
fi
echo "ok-$1"
"#,
            log = log_file.display()
        ),
    );

    let mock_compose = dir.path().join("mock_compose.sh");
    write_mock_script(
        &mock_compose,
        &format!(
            r#"echo "COMPOSE: $*" >> "{log}"
echo "compose-$1"
"#,
            log = log_file.display()
        ),
    );

    let proj_dir = dir.path().join("my-node-svc");
    fs::create_dir_all(&proj_dir).unwrap();
    fs::write(proj_dir.join("package.json"), r#"{"name":"my-node-svc"}"#).unwrap();

    std::env::set_var("HSB_CONTAINER_BIN", &mock_docker);
    std::env::set_var("HSB_COMPOSE_BIN", &mock_compose);

    let mut eng = Engine::new();
    eng.cwd = proj_dir.clone();
    std::env::set_current_dir(&proj_dir).unwrap();

    // 1. install "<image>" with docker and launch on port 5000 named "web" in background
    let (code, _) = capture_cmd(
        "install \"nginx:alpine\" with docker and launch on port 5000 named \"web\" in background",
        &mut eng,
    );
    assert_eq!(code, 0);

    // 2. run image with port/name/volume/env
    let (code, _) = capture_cmd(
        "run image \"redis:7\" on port \"6379:6379\" named \"cache\" with volume \"/d:/data\" with env \"ROLE=primary\" in background",
        &mut eng,
    );
    assert_eq!(code, 0);

    // 3. containerize project on port 5000 -> generates Dockerfile + .dockerignore, builds, and launches
    let (code, _) = capture_cmd("containerize project on port 5000", &mut eng);
    assert_eq!(code, 0);
    assert!(proj_dir.join("Dockerfile").is_file());
    assert!(proj_dir.join(".dockerignore").is_file());
    assert!(fs::read_to_string(proj_dir.join("Dockerfile"))
        .unwrap()
        .contains("EXPOSE 5000"));

    // 4. lifecycle & exec verbs
    for cmd in [
        "build image \"app:v2\"",
        "pull image \"alpine:3\"",
        "push image \"app:v2\"",
        "restart container \"web\"",
        "execute \"echo inside\" inside container \"web\"",
        "remove container \"web\" force",
        "remove image \"alpine:3\"",
        "prune unused containers and images",
    ] {
        let (c, _) = capture_cmd(cmd, &mut eng);
        assert_eq!(c, 0, "failed cmd: {}", cmd);
    }

    // 5. show container stats structured pipeline (`where` + `select`)
    let (code, out) = capture_cmd(
        "show container stats then where name equals \"web\" then select name, cpu",
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("web") && out.contains("12.5%") && !out.contains("worker"), "got:\n{}", out);

    // 6. Compose stack + generate stack file
    let compose_out = proj_dir.join("custom-stack.yml");
    let (code, _) = capture_cmd(
        &format!(
            "generate stack file for [\"postgres\", \"redis\", \"api\"] saving to \"{}\"",
            compose_out.display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    let yml = fs::read_to_string(&compose_out).unwrap();
    assert!(yml.contains("postgres:16-alpine") && yml.contains("redis:7-alpine") && yml.contains("5000:5000"));

    for cmd in [
        "start stack",
        "restart stack",
        "show stack logs for \"api\" last 10 lines",
        "scale service \"api\" to 3 instances",
        "stop stack",
    ] {
        let (c, _) = capture_cmd(cmd, &mut eng);
        assert_eq!(c, 0, "failed compose cmd: {}", cmd);
    }

    let calls = fs::read_to_string(&log_file).unwrap();
    assert!(calls.contains("DOCKER: pull nginx:alpine"));
    assert!(calls.contains("DOCKER: run -d -p 5000:5000 -e PORT=5000 --name web nginx:alpine"));
    assert!(calls.contains("DOCKER: run -d -p 6379:6379 --name cache -v /d:/data -e ROLE=primary redis:7"));
    assert!(calls.contains("DOCKER: build -t my-node-svc:latest ."));
    assert!(calls.contains("COMPOSE: up -d --scale api=3"));

    std::env::remove_var("HSB_CONTAINER_BIN");
    std::env::remove_var("HSB_COMPOSE_BIN");
}

#[test]
fn test_v6_kubernetes_healthcheck_deploy_and_github_workflow() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard(std::env::current_dir().unwrap());
    let dir = tempdir().unwrap();

    let log_file = dir.path().join("k8s_deploy.log");
    let mock_kubectl = dir.path().join("mock_kubectl.sh");
    write_mock_script(
        &mock_kubectl,
        &format!(
            r#"echo "KUBECTL: $*" >> "{log}"
if [ "$1" = "get" ] && [ "$2" = "pods" ]; then
  echo '{{"items":[{{"metadata":{{"name":"api-1","namespace":"prod"}},"spec":{{"nodeName":"node-a"}},"status":{{"phase":"Running","containerStatuses":[{{"restartCount":1}}]}}}},{{"metadata":{{"name":"job-1","namespace":"prod"}},"spec":{{"nodeName":"node-b"}},"status":{{"phase":"Pending","containerStatuses":[]}}}}]}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "services" ]; then
  echo '{{"items":[{{"metadata":{{"name":"api-svc"}},"spec":{{"type":"ClusterIP","clusterIP":"10.0.0.10","ports":[{{"port":5000,"protocol":"TCP"}}]}}}}]}}'
  exit 0
fi
if [ "$1" = "config" ] && [ "$2" = "current-context" ]; then
  echo "prod-cluster"
  exit 0
fi
echo "kubectl-ok"
"#,
            log = log_file.display()
        ),
    );

    let mock_scp = dir.path().join("mock_scp.sh");
    write_mock_script(&mock_scp, &format!(r#"echo "SCP: $*" >> "{}""#, log_file.display()));
    let mock_ssh = dir.path().join("mock_ssh.sh");
    write_mock_script(
        &mock_ssh,
        &format!(r#"echo "SSH: $*" >> "{}"; echo "deployed""#, log_file.display()),
    );

    let app_dir = dir.path().join("rust-svc");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(app_dir.join("Cargo.toml"), "[package]\nname=\"rust-svc\"\n").unwrap();

    // Live healthcheck endpoint: first request returns 503, second returns 200
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let health_addr = listener.local_addr().unwrap();
    let srv_handle = std::thread::spawn(move || {
        for idx in 0..3 {
            if let Ok((mut s, _)) = listener.accept() {
                let mut tmp = [0u8; 512];
                let _ = s.read(&mut tmp);
                if idx == 0 {
                    let _ = s.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\nwait");
                } else {
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                }
            }
        }
    });

    std::env::set_var("HSB_KUBECTL_BIN", &mock_kubectl);
    std::env::set_var("HSB_SCP_BIN", &mock_scp);
    std::env::set_var("HSB_SSH_BIN", &mock_ssh);
    std::env::set_var("HSB_DEPLOY_HEALTH_URL", format!("http://{}/ready", health_addr));

    let mut eng = Engine::new();
    eng.cwd = app_dir.clone();
    std::env::set_current_dir(&app_dir).unwrap();

    let (code, out) = capture_cmd(
        "list cluster pods in namespace \"prod\" then where status equals \"Running\" then select name, node",
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("api-1") && out.contains("node-a") && !out.contains("job-1"), "got:\n{}", out);

    let (code, out) = capture_cmd("list cluster services then select name, ports", &mut eng);
    assert_eq!(code, 0);
    assert!(out.contains("api-svc") && out.contains("5000/TCP"));

    let (code, out) = capture_cmd("show current cluster context", &mut eng);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "prod-cluster");

    for cmd in [
        "deploy manifest \"k8s.yaml\" in namespace \"prod\"",
        "scale deployment \"api\" to 4 replicas in namespace \"prod\"",
        "show logs for pod \"api-1\" in namespace \"prod\" last 25 lines",
        "forward port 9090 to pod \"api-1\" port 5000 in namespace \"prod\"",
        "switch cluster context to \"staging\"",
    ] {
        let (c, _) = capture_cmd(cmd, &mut eng);
        assert_eq!(c, 0, "failed k8s cmd: {}", cmd);
    }

    // wait until url responds (retries 503 -> 200)
    let (code, out) = capture_cmd(
        &format!(
            "wait until url \"http://{}/ready\" responds with status 200 timeout 5 seconds",
            health_addr
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("responded with status 200"), "got:\n{}", out);

    // deploy project to server (uses mock SCP, mock SSH, and 3rd probe to health_addr)
    let (code, out) = capture_cmd(
        "deploy project to server \"ops@prod.example\" on port 5000 named \"rustsvc\"",
        &mut eng,
    );
    srv_handle.join().unwrap();
    assert_eq!(code, 0);
    assert!(out.contains("Deployed 'rustsvc' to 'ops@prod.example' on port 5000"));

    // generate github workflow
    let (code, _) = capture_cmd("generate github workflow for \"rust\"", &mut eng);
    assert_eq!(code, 0);
    let wf = fs::read_to_string(app_dir.join(".github/workflows/ci.yml")).unwrap();
    assert!(wf.contains("cargo test --locked"));

    let calls = fs::read_to_string(&log_file).unwrap();
    assert!(calls.contains("KUBECTL: scale deployment/api --replicas=4 -n prod"));
    assert!(calls.contains("SCP:"));
    assert!(calls.contains("SSH:"));

    std::env::remove_var("HSB_KUBECTL_BIN");
    std::env::remove_var("HSB_SCP_BIN");
    std::env::remove_var("HSB_SSH_BIN");
    std::env::remove_var("HSB_DEPLOY_HEALTH_URL");
}

#[test]
fn test_v6_omni_terminal_and_legacy_auto_bridge() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let trash_dir = dir.path().join("trash");
    fs::create_dir_all(&trash_dir).unwrap();
    fs::write(trash_dir.join("old.tmp"), "bye").unwrap();

    std::env::set_var("HSB_TRASH_DIR", &trash_dir);
    std::env::set_var("HSB_DRY_SYSTEM_ACTION", "1");
    std::env::set_var("HSB_V6_TEST_VAR", "omni-ok");

    let mut eng = Engine::new();
    eng.cwd = dir.path().to_path_buf();

    // Structured records & OS queries
    let (code, out) = capture_cmd(
        "show environment variables then where name equals \"HSB_V6_TEST_VAR\" then select value",
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(out.contains("omni-ok"));

    for cmd in [
        "show block devices",
        "show loaded modules",
        "show battery status",
        "show routing table",
        "show arp table",
        "show active connections",
        "show open files",
        "show kernel logs",
    ] {
        let (c, _) = capture_cmd(cmd, &mut eng);
        assert_eq!(c, 0, "failed omni cmd: {}", cmd);
    }

    // File helpers
    let empty_file = dir.path().join("touched.txt");
    let (code, _) = capture_cmd(
        &format!("create empty file \"{}\"", empty_file.display()),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(empty_file.is_file());

    let (code, tmpf) = capture_cmd("create temporary file", &mut eng);
    assert_eq!(code, 0);
    assert!(Path::new(tmpf.trim()).is_file());
    let _ = fs::remove_file(tmpf.trim());

    let (code, tmpd) = capture_cmd("create temporary folder", &mut eng);
    assert_eq!(code, 0);
    assert!(Path::new(tmpd.trim()).is_dir());
    let _ = fs::remove_dir_all(tmpd.trim());

    let (code, fullp) = capture_cmd(
        &format!("resolve full path of \"{}\"", empty_file.display()),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(fullp.trim().ends_with("touched.txt"));

    let (code, ft) = capture_cmd(
        &format!("show file type of \"{}\"", empty_file.display()),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(ft.contains("text/plain"));

    let (code, sh_path) = capture_cmd("find command \"sh\"", &mut eng);
    assert_eq!(code, 0);
    assert!(sh_path.contains("sh"));

    let (code, cal) = capture_cmd("show calendar", &mut eng);
    assert_eq!(code, 0);
    assert!(cal.contains("Su Mo Tu We Th Fr Sa"));

    let (code, dt) = capture_cmd("show date and time", &mut eng);
    assert_eq!(code, 0);
    assert!(dt.contains("UTC"));

    let (code, shot) = capture_cmd(
        &format!(
            "take screenshot saving to \"{}\"",
            dir.path().join("screen.png").display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(shot.contains("[dry] Captured screenshot"));

    let (code, lock) = capture_cmd("lock screen", &mut eng);
    assert_eq!(code, 0);
    assert!(lock.contains("[dry] Locked screen"));

    let (code, _) = capture_cmd("empty recycle bin", &mut eng);
    assert_eq!(code, 0);
    assert!(!trash_dir.join("old.tmp").exists());

    // Legacy CLI Auto-Bridge via `hsb` binary (verifying pure-English hints on stderr + output on stdout)
    let hsb_bin = env!("CARGO_BIN_EXE_hsb");
    let cls_out = Command::new(hsb_bin).args(["-c", "cls"]).output().unwrap();
    assert!(cls_out.status.success());
    assert!(String::from_utf8_lossy(&cls_out.stderr).contains("[hsb tip] Pure English equivalent"));

    let pe_out = Command::new(hsb_bin)
        .args(["-c", "printenv HSB_V6_TEST_VAR"])
        .output()
        .unwrap();
    assert!(pe_out.status.success());
    assert_eq!(String::from_utf8_lossy(&pe_out.stdout).trim(), "omni-ok");
    assert!(String::from_utf8_lossy(&pe_out.stderr).contains("show environment variables"));

    let rp_out = Command::new(hsb_bin)
        .args(["-c", &format!("realpath {}", empty_file.display())])
        .output()
        .unwrap();
    assert!(rp_out.status.success());
    assert!(String::from_utf8_lossy(&rp_out.stderr).contains("resolve full path of"));

    std::env::remove_var("HSB_TRASH_DIR");
    std::env::remove_var("HSB_DRY_SYSTEM_ACTION");
    std::env::remove_var("HSB_V6_TEST_VAR");
}

#[test]
fn test_v6_qr_code_weather_media_transpiler_and_registry() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();

    let qr_svg = dir.path().join("site.svg");
    let mut eng = Engine::new();

    // 1. Pure-Rust QR code Unicode + SVG output
    let (code, qr_out) = capture_cmd(
        &format!(
            "generate qr code for \"https://hashbrowny.sh\" saving to \"{}\"",
            qr_svg.display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(qr_out.contains('█') || qr_out.contains('▀') || qr_out.contains('▄'));
    let svg_raw = fs::read_to_string(&qr_svg).unwrap();
    assert!(svg_raw.starts_with("<svg ") && svg_raw.contains("<rect ") && svg_raw.contains("</svg>"));

    // 2. Weather structured Record pipeline (`HSB_WEATHER_JSON_OVERRIDE`)
    std::env::set_var(
        "HSB_WEATHER_JSON_OVERRIDE",
        r#"{"current_condition":[{"temp_C":"18","temp_F":"64","humidity":"55","windspeedKmph":"12","weatherDesc":[{"value":"Clear"}]}]}"#,
    );
    let (code, weather_out) = capture_cmd(
        "show weather for \"Tokyo\" then select city, temp_c, condition",
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(weather_out.contains("Tokyo") && weather_out.contains("18") && weather_out.contains("Clear"));
    std::env::remove_var("HSB_WEATHER_JSON_OVERRIDE");

    // 3. Media conversion (`HSB_MEDIA_BIN` mock)
    let src_media = dir.path().join("in.wav");
    let dst_media = dir.path().join("out.mp3");
    fs::write(&src_media, b"RIFF").unwrap();
    let mock_media = dir.path().join("mock_media.sh");
    write_mock_script(&mock_media, r#"cp "$1" "$2""#);
    std::env::set_var("HSB_MEDIA_BIN", &mock_media);

    let (code, _) = capture_cmd(
        &format!(
            "convert media \"{}\" to \"{}\"",
            src_media.display(),
            dst_media.display()
        ),
        &mut eng,
    );
    assert_eq!(code, 0);
    assert!(dst_media.is_file());
    std::env::remove_var("HSB_MEDIA_BIN");

    // 4. Registry & transpiler checks for v6 verbs
    for verb in [
        "run image",
        "containerize project",
        "build image",
        "pull image",
        "push image",
        "restart container",
        "remove container",
        "remove image",
        "prune unused containers and images",
        "show container stats",
        "start stack",
        "stop stack",
        "scale service",
        "generate stack file for",
        "list cluster pods",
        "list cluster services",
        "deploy manifest",
        "scale deployment",
        "show logs for pod",
        "forward port",
        "switch cluster context to",
        "show current cluster context",
        "wait until url",
        "deploy project to server",
        "generate github workflow for",
        "show block devices",
        "show routing table",
        "show arp table",
        "show active connections",
        "create empty file",
        "create temporary folder",
        "resolve full path of",
        "show file type of",
        "show environment variables",
        "show calendar",
        "show date and time",
        "generate qr code for",
        "show weather for",
        "convert media",
    ] {
        assert!(find_command(verb).is_some(), "Missing registry command: {}", verb);
    }

    let v6_sample = r#"
install "nginx" with docker and launch on port 5000 named "web" in background
containerize project on port 5000
show container stats
list cluster pods in namespace "prod"
wait until url "http://127.0.0.1:5000/health" responds with status 200 timeout 5 seconds
show routing table
create empty file "ready.flag"
generate qr code for "https://hashbrowny.sh"
"#;
    assert!(parse_script(v6_sample).is_ok());
    for shell in [TargetShell::Bash, TargetShell::Pwsh, TargetShell::Zsh] {
        let compiled = compile_source(v6_sample, shell).unwrap();
        assert!(!compiled.is_empty());
    }
}
