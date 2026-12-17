//! Pure-English Git, Container Management & Live Folder Watcher (`src/builders/devops.rs`)

use crate::engine::value::{StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use glob::Pattern;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};
use walkdir::WalkDir;

// ============================================================================
// 1. Pure-English Git
// ============================================================================

fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .context("Failed to execute `git`. Ensure Git is installed.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err
        };
        bail!("Git error: {}", msg);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn git_status(cwd: &Path) -> Result<Vec<StreamRecord>> {
    let raw = run_git(cwd, &["status", "--porcelain"])?;
    let mut records = Vec::new();
    for line in raw.lines() {
        if line.len() < 3 {
            continue;
        }
        let code = line[..2].trim();
        let status_word = match code {
            "??" => "untracked",
            "M" | "MM" | "AM" => "modified",
            "A" => "added",
            "D" => "deleted",
            "R" => "renamed",
            other => other,
        };
        let file = line[3..].trim();
        let mut rec = StreamRecord::new();
        rec.insert("status".to_string(), Value::String(status_word.to_string()));
        rec.insert("code".to_string(), Value::String(code.to_string()));
        rec.insert("file".to_string(), Value::String(file.to_string()));
        records.push(rec);
    }
    Ok(records)
}

pub fn git_save_all(cwd: &Path, message: &str) -> Result<String> {
    run_git(cwd, &["add", "-A"])?;
    let out = run_git(cwd, &["commit", "-m", message])?;
    Ok(out.trim().to_string())
}

pub fn git_upload(cwd: &Path) -> Result<String> {
    let out = run_git(cwd, &["push"])?;
    Ok(out.trim().to_string())
}

pub fn git_download(cwd: &Path) -> Result<String> {
    let out = run_git(cwd, &["pull"])?;
    Ok(out.trim().to_string())
}

pub fn git_create_branch(cwd: &Path, name: &str) -> Result<String> {
    let out = run_git(cwd, &["checkout", "-b", name])?;
    Ok(if out.trim().is_empty() {
        format!("Created and switched to branch '{}'", name)
    } else {
        out.trim().to_string()
    })
}

pub fn git_switch_branch(cwd: &Path, name: &str) -> Result<String> {
    let out = run_git(cwd, &["checkout", name])?;
    Ok(if out.trim().is_empty() {
        format!("Switched to branch '{}'", name)
    } else {
        out.trim().to_string()
    })
}

pub fn git_history(cwd: &Path, limit: usize) -> Result<Vec<StreamRecord>> {
    let n = limit.clamp(1, 500).to_string();
    let raw = run_git(
        cwd,
        &[
            "log",
            "-n",
            &n,
            "--format=%H\x1f%an\x1f%ad\x1f%s",
            "--date=short",
        ],
    )?;
    let mut records = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\x1f').collect();
        if cols.len() >= 4 {
            let mut rec = StreamRecord::new();
            rec.insert("hash".to_string(), Value::String(cols[0].to_string()));
            rec.insert("author".to_string(), Value::String(cols[1].to_string()));
            rec.insert("date".to_string(), Value::String(cols[2].to_string()));
            rec.insert("message".to_string(), Value::String(cols[3].to_string()));
            records.push(rec);
        }
    }
    Ok(records)
}

// ============================================================================
// 2. Pure-English Containers (`docker` / `podman` / `HSB_CONTAINER_BIN`)
// ============================================================================

fn detect_container_runtime() -> Result<String> {
    if let Ok(b) = std::env::var("HSB_CONTAINER_BIN") {
        if !b.is_empty() {
            return Ok(b);
        }
    }
    for bin in ["docker", "podman"] {
        if command_exists(bin) {
            return Ok(bin.to_string());
        }
    }
    Err(anyhow!(
        "No container runtime found (`docker` or `podman`). Install one or set `HSB_CONTAINER_BIN`."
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

pub fn list_containers(all: bool) -> Result<Vec<StreamRecord>> {
    let bin = detect_container_runtime()?;
    let mut args = vec!["ps"];
    if all {
        args.push("-a");
    }
    args.push("--format");
    args.push("{{json .}}");

    let out = Command::new(&bin)
        .args(&args)
        .output()
        .with_context(|| format!("Failed to invoke container runtime '{}'", bin))?;
    if !out.status.success() {
        bail!(
            "Container list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut records = Vec::new();
    for line in txt.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(t) {
            let mut rec = StreamRecord::new();
            let id = obj
                .get("ID")
                .or_else(|| obj.get("Id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let name = obj
                .get("Names")
                .or_else(|| obj.get("Name"))
                .map(|v| match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let image = obj
                .get("Image")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let status = obj
                .get("Status")
                .or_else(|| obj.get("State"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            rec.insert("id".to_string(), Value::String(id.to_string()));
            rec.insert("name".to_string(), Value::String(name));
            rec.insert("image".to_string(), Value::String(image.to_string()));
            rec.insert("status".to_string(), Value::String(status.to_string()));
            records.push(rec);
        }
    }
    Ok(records)
}

pub fn start_container(name: &str) -> Result<String> {
    let bin = detect_container_runtime()?;
    let out = Command::new(&bin).args(["start", name]).output()?;
    if !out.status.success() {
        bail!(
            "Failed to start container '{}': {}",
            name,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!("Started container '{}'", name))
}

pub fn stop_container(name: &str) -> Result<String> {
    let bin = detect_container_runtime()?;
    let out = Command::new(&bin).args(["stop", name]).output()?;
    if !out.status.success() {
        bail!(
            "Failed to stop container '{}': {}",
            name,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!("Stopped container '{}'", name))
}

pub fn container_logs(name: &str) -> Result<String> {
    let bin = detect_container_runtime()?;
    let out = Command::new(&bin).args(["logs", name]).output()?;
    if !out.status.success() {
        bail!(
            "Failed to get logs for '{}': {}",
            name,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

pub fn list_container_images() -> Result<Vec<StreamRecord>> {
    let bin = detect_container_runtime()?;
    let out = Command::new(&bin)
        .args(["images", "--format", "{{json .}}"])
        .output()?;
    if !out.status.success() {
        bail!(
            "Failed to list container images: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut records = Vec::new();
    for line in txt.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(t) {
            let mut rec = StreamRecord::new();
            for (k, v) in obj {
                rec.insert(k.to_ascii_lowercase(), Value::from_json(&v));
            }
            records.push(rec);
        }
    }
    Ok(records)
}

// ============================================================================
// 3. Pure-English Live Folder Watcher
// ============================================================================

/// Polls `dir` for added, modified, or removed files (optionally matching `glob_pat`),
/// invoking `on_change` on every detected batch of modifications until cancelled or `max_events` is reached.
pub fn watch_folder(
    dir: &Path,
    glob_pat: Option<&str>,
    cancel: &Arc<AtomicBool>,
    max_events: Option<usize>,
    mut on_change: impl FnMut(Vec<PathBuf>) -> Result<()>,
) -> Result<usize> {
    if !dir.is_dir() {
        bail!("Cannot watch '{}': directory does not exist", dir.display());
    }
    let limit = max_events.or_else(|| {
        std::env::var("HSB_WATCH_MAX_EVENTS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
    });

    let pattern = glob_pat.and_then(|g| Pattern::new(g).ok());
    let mut prev = snapshot_dir(dir, pattern.as_ref());
    let mut events_fired = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Some(max) = limit {
            if events_fired >= max {
                break;
            }
        }
        thread::sleep(Duration::from_millis(80));
        let next = snapshot_dir(dir, pattern.as_ref());

        let mut changed = Vec::new();
        for (p, sig) in &next {
            if prev.get(p) != Some(sig) {
                changed.push(p.clone());
            }
        }
        for p in prev.keys() {
            if !next.contains_key(p) {
                changed.push(p.clone());
            }
        }

        if !changed.is_empty() {
            changed.sort();
            on_change(changed)?;
            events_fired += 1;
        }
        prev = next;
    }
    Ok(events_fired)
}

fn snapshot_dir(dir: &Path, pattern: Option<&Pattern>) -> BTreeMap<PathBuf, (u64, u128)> {
    let mut map = BTreeMap::new();
    for entry in WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        if entry.file_type().is_dir() {
            continue;
        }
        let path = entry.path();
        if let Some(pat) = pattern {
            let name = entry.file_name().to_string_lossy();
            let rel = path.strip_prefix(dir).unwrap_or(path).to_string_lossy();
            if !pat.matches(&name) && !pat.matches(&rel) {
                continue;
            }
        }
        if let Ok(meta) = entry.metadata() {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            map.insert(path.to_path_buf(), (meta.len(), mtime));
        }
    }
    map
}
