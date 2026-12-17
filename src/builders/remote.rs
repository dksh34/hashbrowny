//! Pure-English Remote Server & Concurrent Fleet Execution (`src/builders/remote.rs`)
//!
//! Uses system `ssh` / `scp` (or `HSB_SSH_BIN` / `HSB_SCP_BIN` for hermetic testing)
//! to execute commands across single or concurrent server fleets returning structured
//! `StreamRecord` rows (`{ host, exit_code, stdout, stderr }`).

use crate::engine::value::{StreamRecord, Value};
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;
use std::thread;

fn ssh_bin() -> String {
    std::env::var("HSB_SSH_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ssh".to_string())
}

fn scp_bin() -> String {
    std::env::var("HSB_SCP_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "scp".to_string())
}

pub fn run_remote_single(
    host: &str,
    port: Option<u16>,
    key: Option<&Path>,
    command: &str,
) -> Result<StreamRecord> {
    let bin = ssh_bin();
    let mut cmd = Command::new(&bin);
    if let Some(p) = port {
        cmd.arg("-p").arg(p.to_string());
    }
    if let Some(k) = key {
        cmd.arg("-i").arg(k);
    }
    cmd.arg("-o").arg("BatchMode=yes");
    cmd.arg(host).arg(command);

    let out = cmd
        .output()
        .with_context(|| format!("Failed to invoke '{}' for remote host '{}'", bin, host))?;

    let mut rec = StreamRecord::new();
    rec.insert("host".to_string(), Value::String(host.to_string()));
    rec.insert(
        "exit_code".to_string(),
        Value::Int(out.status.code().unwrap_or(1) as i64),
    );
    rec.insert(
        "stdout".to_string(),
        Value::String(String::from_utf8_lossy(&out.stdout).trim().to_string()),
    );
    rec.insert(
        "stderr".to_string(),
        Value::String(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    );
    Ok(rec)
}

/// Runs `command` concurrently across all hosts in `hosts`, preserving order in output records.
pub fn run_remote_fleet(
    hosts: &[String],
    port: Option<u16>,
    key: Option<&Path>,
    command: &str,
) -> Result<Vec<StreamRecord>> {
    let mut handles = Vec::with_capacity(hosts.len());
    for host in hosts {
        let h = host.clone();
        let c = command.to_string();
        let k = key.map(Path::to_path_buf);
        handles.push(thread::spawn(move || {
            run_remote_single(&h, port, k.as_deref(), &c).unwrap_or_else(|e| {
                let mut rec = StreamRecord::new();
                rec.insert("host".to_string(), Value::String(h));
                rec.insert("exit_code".to_string(), Value::Int(1));
                rec.insert("stdout".to_string(), Value::String(String::new()));
                rec.insert("stderr".to_string(), Value::String(e.to_string()));
                rec
            })
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        results.push(
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("Remote fleet worker thread panicked"))?,
        );
    }
    Ok(results)
}

pub fn send_to_remote(
    local: &Path,
    host: &str,
    remote_path: &str,
    port: Option<u16>,
    key: Option<&Path>,
) -> Result<String> {
    let bin = scp_bin();
    let mut cmd = Command::new(&bin);
    if let Some(p) = port {
        cmd.arg("-P").arg(p.to_string());
    }
    if let Some(k) = key {
        cmd.arg("-i").arg(k);
    }
    if local.is_dir() {
        cmd.arg("-r");
    }
    let dest = format!("{}:{}", host, remote_path);
    cmd.arg(local).arg(&dest);

    let out = cmd
        .output()
        .with_context(|| format!("Failed to invoke '{}' to send to '{}'", bin, dest))?;
    if !out.status.success() {
        bail!(
            "Remote send failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!("Sent '{}' to '{}'", local.display(), dest))
}

pub fn fetch_from_remote(
    remote_path: &str,
    host: &str,
    local: &Path,
    port: Option<u16>,
    key: Option<&Path>,
) -> Result<String> {
    let bin = scp_bin();
    let mut cmd = Command::new(&bin);
    if let Some(p) = port {
        cmd.arg("-P").arg(p.to_string());
    }
    if let Some(k) = key {
        cmd.arg("-i").arg(k);
    }
    let src = format!("{}:{}", host, remote_path);
    cmd.arg(&src).arg(local);

    let out = cmd
        .output()
        .with_context(|| format!("Failed to invoke '{}' to fetch from '{}'", bin, src))?;
    if !out.status.success() {
        bail!(
            "Remote fetch failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!("Fetched '{}' to '{}'", src, local.display()))
}
