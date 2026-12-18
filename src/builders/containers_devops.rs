//! Pure-English Docker, Podman & Compose Autopilot (`src/builders/containers_devops.rs`)
//!
//! Auto-detects `docker` or `podman` (honoring `HSB_CONTAINER_BIN` and `HSB_COMPOSE_BIN`),
//! auto-containerizes projects on port 5000 with multi-stage Dockerfiles, exposes container
//! stats as `StreamRecord` pipelines, and manages multi-container Compose stacks.

use crate::builders::project::detect_project_stack;
use crate::engine::value::{StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn detect_container_bin() -> Result<String> {
    if let Ok(custom) = std::env::var("HSB_CONTAINER_BIN") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    for bin in ["docker", "podman"] {
        if command_exists(bin) {
            return Ok(bin.to_string());
        }
    }
    Err(anyhow!(
        "Neither `docker` nor `podman` was found on PATH (or set HSB_CONTAINER_BIN)"
    ))
}

pub fn detect_compose_cmd() -> Result<(String, Vec<String>)> {
    if let Ok(custom) = std::env::var("HSB_COMPOSE_BIN") {
        let parts: Vec<String> = custom.split_whitespace().map(|s| s.to_string()).collect();
        if let Some((first, rest)) = parts.split_first() {
            return Ok((first.clone(), rest.to_vec()));
        }
    }
    if let Ok(custom_bin) = std::env::var("HSB_CONTAINER_BIN") {
        let trimmed = custom_bin.trim();
        if !trimmed.is_empty() {
            return Ok((trimmed.to_string(), vec!["compose".to_string()]));
        }
    }
    if command_exists("docker") {
        return Ok(("docker".to_string(), vec!["compose".to_string()]));
    }
    if command_exists("podman-compose") {
        return Ok(("podman-compose".to_string(), Vec::new()));
    }
    if command_exists("podman") {
        return Ok(("podman".to_string(), vec!["compose".to_string()]));
    }
    if command_exists("docker-compose") {
        return Ok(("docker-compose".to_string(), Vec::new()));
    }
    Err(anyhow!(
        "No Compose CLI found (`docker compose`, `podman compose`, or HSB_COMPOSE_BIN)"
    ))
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|d| {
        d.join(bin).is_file() || (cfg!(windows) && d.join(format!("{}.exe", bin)).is_file())
    })
}

fn run_container_cli(args: &[String], cwd: Option<&Path>) -> Result<String> {
    let bin = detect_container_bin()?;
    let mut cmd = Command::new(&bin);
    cmd.args(args);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let out = cmd
        .output()
        .with_context(|| format!("Failed to invoke container runtime '{}'", bin))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!(
            "Container command `{} {}` failed: {}",
            bin,
            args.join(" "),
            if err.is_empty() { stdout } else { err }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run_compose_cli(args: &[String], file: Option<&Path>, cwd: &Path) -> Result<String> {
    let (bin, mut prefix) = detect_compose_cmd()?;
    if let Some(f) = file {
        prefix.push("-f".to_string());
        prefix.push(f.display().to_string());
    }
    prefix.extend(args.iter().cloned());

    let out = Command::new(&bin)
        .args(&prefix)
        .current_dir(cwd)
        .output()
        .with_context(|| format!("Failed to invoke compose CLI '{}'", bin))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!(
            "Compose command `{}` failed: {}",
            bin,
            if err.is_empty() { stdout } else { err }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn install_and_launch(
    image: &str,
    port: Option<u16>,
    name: Option<&str>,
    detached: bool,
) -> Result<String> {
    let target_port = port.unwrap_or(5000);
    let _ = run_container_cli(&["pull".to_string(), image.to_string()], None)?;

    let mut run_args = vec!["run".to_string()];
    if detached {
        run_args.push("-d".to_string());
    }
    run_args.push("-p".to_string());
    run_args.push(format!("{}:{}", target_port, target_port));
    run_args.push("-e".to_string());
    run_args.push(format!("PORT={}", target_port));
    if let Some(n) = name {
        run_args.push("--name".to_string());
        run_args.push(n.to_string());
    }
    run_args.push(image.to_string());

    let out = run_container_cli(&run_args, None)?;
    Ok(format!(
        "Launched '{}' on port {}{}",
        image,
        target_port,
        if out.is_empty() {
            String::new()
        } else {
            format!(" ({})", out.lines().next().unwrap_or(""))
        }
    ))
}

pub fn run_image(
    image: &str,
    port_mapping: Option<&str>,
    name: Option<&str>,
    volumes: &[String],
    envs: &[String],
    detached: bool,
) -> Result<String> {
    let mut args = vec!["run".to_string()];
    if detached {
        args.push("-d".to_string());
    }
    if let Some(pm) = port_mapping {
        let mapped = if pm.contains(':') {
            pm.to_string()
        } else {
            format!("{}:{}", pm, pm)
        };
        args.push("-p".to_string());
        args.push(mapped);
    }
    if let Some(n) = name {
        args.push("--name".to_string());
        args.push(n.to_string());
    }
    for v in volumes {
        args.push("-v".to_string());
        args.push(v.clone());
    }
    for e in envs {
        args.push("-e".to_string());
        args.push(e.clone());
    }
    args.push(image.to_string());

    let out = run_container_cli(&args, None)?;
    Ok(if out.is_empty() {
        format!("Started container from '{}'", image)
    } else {
        out
    })
}

pub fn containerize_project(cwd: &Path, port: Option<u16>, tag: Option<&str>) -> Result<String> {
    let target_port = port.unwrap_or(5000);
    let stack = detect_project_stack(cwd).unwrap_or_else(|| "hashbrowny".to_string());
    let proj_name = cwd
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app")
        .to_ascii_lowercase()
        .replace(' ', "-");
    let image_tag = tag
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}:latest", proj_name));

    let dockerfile_path = cwd.join("Dockerfile");
    if !dockerfile_path.is_file() {
        let dockerfile = generate_dockerfile_for_stack(&stack, target_port);
        fs::write(&dockerfile_path, dockerfile)?;
    }
    let dockerignore_path = cwd.join(".dockerignore");
    if !dockerignore_path.is_file() {
        fs::write(
            &dockerignore_path,
            "target/\nnode_modules/\n.git/\n__pycache__/\n.venv/\ndist/\n",
        )?;
    }

    run_container_cli(
        &[
            "build".to_string(),
            "-t".to_string(),
            image_tag.clone(),
            ".".to_string(),
        ],
        Some(cwd),
    )?;

    let out = run_container_cli(
        &[
            "run".to_string(),
            "-d".to_string(),
            "-p".to_string(),
            format!("{}:{}", target_port, target_port),
            "-e".to_string(),
            format!("PORT={}", target_port),
            "--name".to_string(),
            proj_name,
            image_tag.clone(),
        ],
        Some(cwd),
    )?;

    Ok(format!(
        "Containerized {} project as '{}' and launched on port {}{}",
        stack,
        image_tag,
        target_port,
        if out.is_empty() {
            String::new()
        } else {
            format!(" ({})", out.lines().next().unwrap_or(""))
        }
    ))
}

fn generate_dockerfile_for_stack(stack: &str, port: u16) -> String {
    match stack {
        "rust" => format!(
            "# Multi-stage Rust Dockerfile generated by Hashbrowny\n\
FROM rust:1.83-slim AS builder\n\
WORKDIR /app\n\
COPY . .\n\
RUN cargo build --release\n\
\n\
FROM debian:bookworm-slim\n\
WORKDIR /app\n\
COPY --from=builder /app/target/release/* /usr/local/bin/app\n\
ENV PORT={}\n\
EXPOSE {}\n\
CMD [\"/usr/local/bin/app\"]\n",
            port, port
        ),
        "node" => format!(
            "# Multi-stage Node.js Dockerfile generated by Hashbrowny\n\
FROM node:22-alpine AS deps\n\
WORKDIR /app\n\
COPY package*.json ./\n\
RUN npm ci --omit=dev || npm install --omit=dev\n\
\n\
FROM node:22-alpine\n\
WORKDIR /app\n\
COPY --from=deps /app/node_modules ./node_modules\n\
COPY . .\n\
ENV PORT={}\n\
EXPOSE {}\n\
CMD [\"npm\", \"start\"]\n",
            port, port
        ),
        "python" => format!(
            "# Python Dockerfile generated by Hashbrowny\n\
FROM python:3.12-slim\n\
WORKDIR /app\n\
COPY . .\n\
RUN pip install --no-cache-dir -r requirements.txt || true\n\
ENV PORT={}\n\
EXPOSE {}\n\
CMD [\"python3\", \"app.py\"]\n",
            port, port
        ),
        "go" => format!(
            "# Multi-stage Go Dockerfile generated by Hashbrowny\n\
FROM golang:1.23-alpine AS builder\n\
WORKDIR /app\n\
COPY . .\n\
RUN go build -o /app/server .\n\
\n\
FROM alpine:3.20\n\
WORKDIR /app\n\
COPY --from=builder /app/server /usr/local/bin/server\n\
ENV PORT={}\n\
EXPOSE {}\n\
CMD [\"/usr/local/bin/server\"]\n",
            port, port
        ),
        _ => format!(
            "# Hashbrowny Dockerfile generated by Hashbrowny\n\
FROM debian:bookworm-slim\n\
WORKDIR /app\n\
COPY . .\n\
ENV PORT={}\n\
EXPOSE {}\n\
CMD [\"hsb\", \"main.hsb\"]\n",
            port, port
        ),
    }
}

pub fn build_image(tag: &str, dir: &Path) -> Result<String> {
    let out = run_container_cli(
        &[
            "build".to_string(),
            "-t".to_string(),
            tag.to_string(),
            dir.display().to_string(),
        ],
        None,
    )?;
    Ok(if out.is_empty() {
        format!("Built image '{}'", tag)
    } else {
        out
    })
}

pub fn pull_image(image: &str) -> Result<String> {
    let out = run_container_cli(&["pull".to_string(), image.to_string()], None)?;
    Ok(if out.is_empty() {
        format!("Pulled image '{}'", image)
    } else {
        out
    })
}

pub fn push_image(image: &str) -> Result<String> {
    let out = run_container_cli(&["push".to_string(), image.to_string()], None)?;
    Ok(if out.is_empty() {
        format!("Pushed image '{}'", image)
    } else {
        out
    })
}

pub fn restart_container(name: &str) -> Result<String> {
    let _ = run_container_cli(&["restart".to_string(), name.to_string()], None)?;
    Ok(format!("Restarted container '{}'", name))
}

pub fn remove_container(name: &str, force: bool) -> Result<String> {
    let mut args = vec!["rm".to_string()];
    if force {
        args.push("-f".to_string());
    }
    args.push(name.to_string());
    let _ = run_container_cli(&args, None)?;
    Ok(format!("Removed container '{}'", name))
}

pub fn remove_image(image: &str) -> Result<String> {
    let _ = run_container_cli(&["rmi".to_string(), image.to_string()], None)?;
    Ok(format!("Removed image '{}'", image))
}

pub fn prune_unused() -> Result<String> {
    let out = run_container_cli(
        &["system".to_string(), "prune".to_string(), "-af".to_string()],
        None,
    )?;
    Ok(if out.is_empty() {
        "Pruned unused containers, networks, and images".to_string()
    } else {
        out
    })
}

pub fn exec_in_container(command: &str, container: &str) -> Result<String> {
    run_container_cli(
        &[
            "exec".to_string(),
            container.to_string(),
            "sh".to_string(),
            "-c".to_string(),
            command.to_string(),
        ],
        None,
    )
}

pub fn show_container_stats() -> Result<Vec<StreamRecord>> {
    let out = run_container_cli(
        &[
            "stats".to_string(),
            "--no-stream".to_string(),
            "--format".to_string(),
            "{{json .}}".to_string(),
        ],
        None,
    )?;

    let mut rows = Vec::new();
    for line in out.lines().filter(|l| !l.trim().is_empty()) {
        if let Ok(serde_json::Value::Object(obj)) =
            serde_json::from_str::<serde_json::Value>(line.trim())
        {
            let mut rec = StreamRecord::new();
            let get_s = |keys: &[&str]| -> String {
                keys.iter()
                    .find_map(|k| obj.get(*k))
                    .and_then(|v| match v {
                        serde_json::Value::String(s) => Some(s.clone()),
                        other => Some(other.to_string()),
                    })
                    .unwrap_or_default()
            };
            rec.insert("name".to_string(), Value::String(get_s(&["Name", "name"])));
            let cpu_str = match obj
                .get("CPUPerc")
                .or_else(|| obj.get("cpu_percent"))
                .or_else(|| obj.get("cpu"))
                .or_else(|| obj.get("CPU"))
                .or_else(|| obj.get("AvgCPU"))
            {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(serde_json::Value::Number(n)) => n
                    .as_f64()
                    .map(|f| format!("{:.2}%", f))
                    .unwrap_or_else(|| n.to_string()),
                _ => String::new(),
            };
            rec.insert("cpu".to_string(), Value::String(cpu_str));

            let mem_str = match obj
                .get("MemUsage")
                .or_else(|| obj.get("mem_usage"))
                .or_else(|| obj.get("memory"))
            {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(serde_json::Value::Number(n)) => n
                    .as_u64()
                    .map(|b| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0)))
                    .unwrap_or_else(|| n.to_string()),
                _ => String::new(),
            };
            rec.insert("memory".to_string(), Value::String(mem_str));

            let net_str = match obj.get("NetIO").or_else(|| obj.get("net_io")) {
                Some(serde_json::Value::String(s)) => s.clone(),
                _ => match obj.get("Network") {
                    Some(serde_json::Value::Object(nets)) => {
                        let mut rx: u64 = 0;
                        let mut tx: u64 = 0;
                        for iface in nets.values() {
                            if let Some(m) = iface.as_object() {
                                rx = rx.saturating_add(
                                    m.get("RxBytes").and_then(|v| v.as_u64()).unwrap_or(0),
                                );
                                tx = tx.saturating_add(
                                    m.get("TxBytes").and_then(|v| v.as_u64()).unwrap_or(0),
                                );
                            }
                        }
                        format!("{} B / {} B", rx, tx)
                    }
                    _ => String::new(),
                },
            };
            rec.insert("net_io".to_string(), Value::String(net_str));
            rec.insert("pids".to_string(), Value::String(get_s(&["PIDs", "pids"])));
            rows.push(rec);
        }
    }
    Ok(rows)
}

pub fn compose_start(cwd: &Path, file: Option<&Path>) -> Result<String> {
    let out = run_compose_cli(&["up".to_string(), "-d".to_string()], file, cwd)?;
    Ok(if out.is_empty() {
        "Started Compose stack".to_string()
    } else {
        out
    })
}

pub fn compose_stop(cwd: &Path, file: Option<&Path>) -> Result<String> {
    let out = run_compose_cli(&["down".to_string()], file, cwd)?;
    Ok(if out.is_empty() {
        "Stopped Compose stack".to_string()
    } else {
        out
    })
}

pub fn compose_restart(cwd: &Path, file: Option<&Path>) -> Result<String> {
    let out = run_compose_cli(&["restart".to_string()], file, cwd)?;
    Ok(if out.is_empty() {
        "Restarted Compose stack".to_string()
    } else {
        out
    })
}

pub fn compose_logs(cwd: &Path, service: Option<&str>, tail: Option<usize>) -> Result<String> {
    let mut args = vec!["logs".to_string()];
    if let Some(n) = tail {
        args.push("--tail".to_string());
        args.push(n.to_string());
    }
    if let Some(svc) = service {
        args.push(svc.to_string());
    }
    run_compose_cli(&args, None, cwd)
}

pub fn compose_scale(cwd: &Path, service: &str, replicas: u32) -> Result<String> {
    let out = run_compose_cli(
        &[
            "up".to_string(),
            "-d".to_string(),
            "--scale".to_string(),
            format!("{}={}", service, replicas),
        ],
        None,
        cwd,
    )?;
    Ok(if out.is_empty() {
        format!("Scaled service '{}' to {} instance(s)", service, replicas)
    } else {
        out
    })
}

pub fn generate_stack_file(
    cwd: &Path,
    services: &[String],
    output_file: Option<&Path>,
) -> Result<PathBuf> {
    let mut yaml = String::from("services:\n");
    for raw in services {
        let name = raw.trim().to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        match name.as_str() {
            "postgres" | "postgresql" => {
                yaml.push_str(
                    "  postgres:\n\
                     \x20   image: postgres:16-alpine\n\
                     \x20   environment:\n\
                     \x20     POSTGRES_PASSWORD: password\n\
                     \x20   ports:\n\
                     \x20     - \"5432:5432\"\n\
                     \x20   volumes:\n\
                     \x20     - postgres_data:/var/lib/postgresql/data\n",
                );
            }
            "redis" => {
                yaml.push_str(
                    "  redis:\n\
                     \x20   image: redis:7-alpine\n\
                     \x20   ports:\n\
                     \x20     - \"6379:6379\"\n",
                );
            }
            "nginx" | "proxy" => {
                yaml.push_str(
                    "  nginx:\n\
                     \x20   image: nginx:alpine\n\
                     \x20   ports:\n\
                     \x20     - \"80:80\"\n",
                );
            }
            "mongo" | "mongodb" => {
                yaml.push_str(
                    "  mongo:\n\
                     \x20   image: mongo:7\n\
                     \x20   ports:\n\
                     \x20     - \"27017:27017\"\n",
                );
            }
            "mysql" => {
                yaml.push_str(
                    "  mysql:\n\
                     \x20   image: mysql:8\n\
                     \x20   environment:\n\
                     \x20     MYSQL_ROOT_PASSWORD: password\n\
                     \x20   ports:\n\
                     \x20     - \"3306:3306\"\n",
                );
            }
            "app" | "web" | "api" => {
                yaml.push_str(&format!(
                    "  {}:\n\
                     \x20   build: .\n\
                     \x20   environment:\n\
                     \x20     PORT: \"5000\"\n\
                     \x20   ports:\n\
                     \x20     - \"5000:5000\"\n",
                    name
                ));
            }
            other => {
                yaml.push_str(&format!(
                    "  {}:\n\
                     \x20   image: {}:latest\n",
                    other, other
                ));
            }
        }
    }

    if services.iter().any(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "postgres" | "postgresql")) {
        yaml.push_str("\nvolumes:\n  postgres_data:\n");
    }

    let dest = match output_file {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(p) => cwd.join(p),
        None => cwd.join("docker-compose.yml"),
    };
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(&dest, yaml)?;
    Ok(dest)
}
