//! Pure-English Kubernetes, Healthchecks & Deployment Pipelines (`src/builders/k8s_devops.rs`)
//!
//! Wraps `kubectl` (`HSB_KUBECTL_BIN` override) cleanly in structured English, provides
//! pure-Rust URL healthcheck waiting (`wait until url`), packages & deploys projects over
//! SCP/SSH defaulting to port 5000, and generates `.github/workflows/ci.yml`.

use crate::engine::value::{StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tar::Builder;
use walkdir::WalkDir;

fn kubectl_bin() -> String {
    if let Ok(b) = std::env::var("HSB_KUBECTL_BIN") {
        let trimmed = b.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "kubectl".to_string()
}

fn run_kubectl(args: &[String]) -> Result<String> {
    let bin = kubectl_bin();
    let out = Command::new(&bin)
        .args(args)
        .output()
        .with_context(|| format!("Failed to invoke Kubernetes CLI '{}'", bin))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!(
            "kubectl `{}` failed: {}",
            args.join(" "),
            if err.is_empty() { stdout } else { err }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn list_cluster_pods(namespace: Option<&str>) -> Result<Vec<StreamRecord>> {
    let mut args = vec!["get".to_string(), "pods".to_string()];
    if let Some(ns) = namespace {
        args.push("-n".to_string());
        args.push(ns.to_string());
    }
    args.push("-o".to_string());
    args.push("json".to_string());

    let raw = run_kubectl(&args)?;
    let doc: serde_json::Value =
        serde_json::from_str(&raw).context("Failed to parse kubectl get pods JSON")?;
    let items = doc
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut rows = Vec::new();
    for item in items {
        let meta = item.get("metadata");
        let spec = item.get("spec");
        let status = item.get("status");

        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let ns = meta
            .and_then(|m| m.get("namespace"))
            .and_then(|v| v.as_str())
            .unwrap_or("default")
            .to_string();
        let phase = status
            .and_then(|s| s.get("phase"))
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let node = spec
            .and_then(|s| s.get("nodeName"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let restarts: i64 = status
            .and_then(|s| s.get("containerStatuses"))
            .and_then(|cs| cs.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| c.get("restartCount").and_then(|v| v.as_i64()))
                    .sum()
            })
            .unwrap_or(0);

        let mut rec = StreamRecord::new();
        rec.insert("name".to_string(), Value::String(name));
        rec.insert("namespace".to_string(), Value::String(ns));
        rec.insert("status".to_string(), Value::String(phase));
        rec.insert("restarts".to_string(), Value::Int(restarts));
        rec.insert("node".to_string(), Value::String(node));
        rows.push(rec);
    }
    Ok(rows)
}

pub fn list_cluster_services(namespace: Option<&str>) -> Result<Vec<StreamRecord>> {
    let mut args = vec!["get".to_string(), "services".to_string()];
    if let Some(ns) = namespace {
        args.push("-n".to_string());
        args.push(ns.to_string());
    }
    args.push("-o".to_string());
    args.push("json".to_string());

    let raw = run_kubectl(&args)?;
    let doc: serde_json::Value =
        serde_json::from_str(&raw).context("Failed to parse kubectl get services JSON")?;
    let items = doc
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut rows = Vec::new();
    for item in items {
        let meta = item.get("metadata");
        let spec = item.get("spec");
        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let svc_type = spec
            .and_then(|s| s.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("ClusterIP")
            .to_string();
        let cluster_ip = spec
            .and_then(|s| s.get("clusterIP"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let ports = spec
            .and_then(|s| s.get("ports"))
            .and_then(|p| p.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        let port = p.get("port")?.as_i64()?;
                        let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
                        Some(format!("{}/{}", port, proto))
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();

        let mut rec = StreamRecord::new();
        rec.insert("name".to_string(), Value::String(name));
        rec.insert("type".to_string(), Value::String(svc_type));
        rec.insert("cluster_ip".to_string(), Value::String(cluster_ip));
        rec.insert("ports".to_string(), Value::String(ports));
        rows.push(rec);
    }
    Ok(rows)
}

pub fn deploy_manifest(file: &Path, namespace: Option<&str>) -> Result<String> {
    let mut args = vec!["apply".to_string(), "-f".to_string(), file.display().to_string()];
    if let Some(ns) = namespace {
        args.push("-n".to_string());
        args.push(ns.to_string());
    }
    run_kubectl(&args)
}

pub fn scale_deployment(name: &str, replicas: u32, namespace: Option<&str>) -> Result<String> {
    let mut args = vec![
        "scale".to_string(),
        format!("deployment/{}", name),
        format!("--replicas={}", replicas),
    ];
    if let Some(ns) = namespace {
        args.push("-n".to_string());
        args.push(ns.to_string());
    }
    let out = run_kubectl(&args)?;
    Ok(if out.is_empty() {
        format!("Scaled deployment '{}' to {} replica(s)", name, replicas)
    } else {
        out
    })
}

pub fn pod_logs(name: &str, namespace: Option<&str>, tail: Option<usize>) -> Result<String> {
    let mut args = vec!["logs".to_string(), name.to_string()];
    if let Some(ns) = namespace {
        args.push("-n".to_string());
        args.push(ns.to_string());
    }
    if let Some(n) = tail {
        args.push(format!("--tail={}", n));
    }
    run_kubectl(&args)
}

pub fn port_forward(
    local_port: u16,
    pod: &str,
    remote_port: u16,
    namespace: Option<&str>,
) -> Result<String> {
    let mut args = vec![
        "port-forward".to_string(),
        format!("pod/{}", pod),
        format!("{}:{}", local_port, remote_port),
    ];
    if let Some(ns) = namespace {
        args.push("-n".to_string());
        args.push(ns.to_string());
    }
    run_kubectl(&args)
}

pub fn switch_context(context: &str) -> Result<String> {
    run_kubectl(&[
        "config".to_string(),
        "use-context".to_string(),
        context.to_string(),
    ])
}

pub fn current_context() -> Result<String> {
    run_kubectl(&["config".to_string(), "current-context".to_string()])
}

pub fn wait_until_url(
    url: &str,
    expected_status: u16,
    timeout_secs: u64,
    cancel: &AtomicBool,
) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("Healthcheck wait cancelled");
        }
        if let Ok(code) = probe_http_status(url) {
            if code == expected_status {
                return Ok(format!("URL '{}' responded with status {}", url, code));
            }
        }
        if Instant::now() >= deadline {
            bail!(
                "Timed out after {}s waiting for '{}' to return status {}",
                timeout_secs,
                url,
                expected_status
            );
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn probe_http_status(url: &str) -> Result<u16> {
    if let Some(rest) = url.strip_prefix("http://") {
        let (host_port, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let target = if host_port.contains(':') {
            host_port.to_string()
        } else {
            format!("{}:80", host_port)
        };
        let sa = target
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow!("Cannot resolve '{}'", target))?;
        let mut stream = TcpStream::connect_timeout(&sa, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            path, host_port
        );
        stream.write_all(req.as_bytes())?;
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf)?;
        let line = String::from_utf8_lossy(&buf[..n]);
        let code = line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| anyhow!("Invalid HTTP status line"))?;
        return Ok(code);
    }

    let out = Command::new("curl")
        .args(["-s", "-o", "/dev/null", "-w", "%{http_code}", url])
        .output()?;
    let code = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    Ok(code)
}

pub fn deploy_project_to_server(
    cwd: &Path,
    server: &str,
    port: Option<u16>,
    app_name: Option<&str>,
    cancel: &AtomicBool,
) -> Result<String> {
    let target_port = port.unwrap_or(5000);
    let app = app_name
        .map(|s| s.to_string())
        .or_else(|| {
            cwd.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "hsb_app".to_string());

    let bundle_tar = std::env::temp_dir().join(format!("hsb-deploy-{}-{}.tar.gz", app, std::process::id()));
    package_project_tar_gz(cwd, &bundle_tar)?;

    let remote_bundle = format!("/tmp/{}.tar.gz", app);
    let scp_msg = crate::builders::remote::send_to_remote(
        &bundle_tar,
        server,
        &remote_bundle,
        None,
        None,
    );
    let _ = fs::remove_file(&bundle_tar);
    scp_msg?;

    let remote_cmd = format!(
        "mkdir -p /opt/{app} && tar -xzf {bundle} -C /opt/{app} && cd /opt/{app} && PORT={port} sh -c 'if command -v docker >/dev/null 2>&1 && [ -f Dockerfile ]; then docker build -t {app} . && docker rm -f {app} >/dev/null 2>&1 || true && docker run -d --name {app} -p {port}:{port} -e PORT={port} {app}; fi'",
        app = app,
        bundle = remote_bundle,
        port = target_port
    );
    let remote_rec = crate::builders::remote::run_remote_single(server, None, None, &remote_cmd)?;
    let remote_exit = remote_rec
        .get("exit_code")
        .and_then(|v| v.as_int().ok())
        .unwrap_or(1);
    if remote_exit != 0 {
        let err = remote_rec
            .get("stderr")
            .map(|v| v.to_string())
            .unwrap_or_default();
        bail!("Remote deploy failed on '{}': {}", server, err);
    }

    if std::env::var("HSB_SKIP_DEPLOY_HEALTHCHECK").as_deref() != Ok("1") {
        let health_url = std::env::var("HSB_DEPLOY_HEALTH_URL").unwrap_or_else(|_| {
            let host = server.split('@').next_back().unwrap_or(server);
            format!("http://{}:{}", host, target_port)
        });
        let _ = wait_until_url(&health_url, 200, 10, cancel)?;
    }

    Ok(format!(
        "Deployed '{}' to '{}' on port {}",
        app, server, target_port
    ))
}

fn package_project_tar_gz(src_dir: &Path, dest: &Path) -> Result<()> {
    let f = File::create(dest)?;
    let enc = GzEncoder::new(f, Compression::default());
    let mut tar = Builder::new(enc);
    let walker = WalkDir::new(src_dir).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        if e.file_type().is_dir() {
            let n = e.file_name().to_string_lossy();
            return !matches!(n.as_ref(), ".git" | "target" | "node_modules" | "__pycache__" | ".venv");
        }
        true
    });

    for entry in walker.flatten() {
        if entry.file_type().is_file() {
            if let Ok(rel) = entry.path().strip_prefix(src_dir) {
                if !rel.as_os_str().is_empty() {
                    tar.append_path_with_name(entry.path(), rel)?;
                }
            }
        }
    }
    tar.finish()?;
    Ok(())
}

pub fn generate_github_workflow(cwd: &Path, stack: &str) -> Result<PathBuf> {
    let lower = stack.trim().to_ascii_lowercase();
    let steps = match lower.as_str() {
        "rust" | "rs" => {
            "      - uses: actions/checkout@v4\n\
             \x20     - uses: dtolnay/rust-toolchain@stable\n\
             \x20     - run: cargo test --locked\n"
        }
        "node" | "js" | "ts" => {
            "      - uses: actions/checkout@v4\n\
             \x20     - uses: actions/setup-node@v4\n\
             \x20       with:\n\
             \x20         node-version: 22\n\
             \x20     - run: npm ci && npm test\n"
        }
        "python" | "py" => {
            "      - uses: actions/checkout@v4\n\
             \x20     - uses: actions/setup-python@v5\n\
             \x20       with:\n\
             \x20         python-version: '3.12'\n\
             \x20     - run: pip install -r requirements.txt && pytest\n"
        }
        "go" | "golang" => {
            "      - uses: actions/checkout@v4\n\
             \x20     - uses: actions/setup-go@v5\n\
             \x20       with:\n\
             \x20         go-version: '1.23'\n\
             \x20     - run: go test ./...\n"
        }
        _ => {
            "      - uses: actions/checkout@v4\n\
             \x20     - run: hsb test\n"
        }
    };

    let yml = format!(
        "name: Hashbrowny CI\n\non:\n  push:\n    branches: [\"main\"]\n  pull_request:\n\njobs:\n  ci:\n    runs-on: ubuntu-latest\n    steps:\n{}",
        steps
    );
    let wf_dir = cwd.join(".github").join("workflows");
    fs::create_dir_all(&wf_dir)?;
    let dest = wf_dir.join("ci.yml");
    fs::write(&dest, yml)?;
    Ok(dest)
}
