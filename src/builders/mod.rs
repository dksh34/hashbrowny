//! Universal Cross-OS Command Builders & Legacy Shims (`src/builders/mod.rs`)

pub mod all_commands;
pub mod archive;
pub mod clipboard;
pub mod containers_devops;
pub mod data;
pub mod desktop;
pub mod devops;
pub mod doctor;
pub mod interactive;
pub mod k8s_devops;
pub mod media_extras;
pub mod network;
pub mod omni_bridge;
pub mod omni_terminal;
pub mod patterns;
pub mod power_suite;
pub mod project;
pub mod registry_store;
pub mod remote;
pub mod scheduler;
pub mod shims;
pub mod snapshots;
pub mod universal_os;
pub mod web_server;

use crate::engine::value::{parse_records_from_json_str, StreamRecord, Value};
use anyhow::{bail, Context, Result};
use std::process::Command;

pub enum PowerShellOutput {
    Records(Vec<StreamRecord>),
    Value(Value),
    Text(String),
}

/// Executes raw PowerShell (`pwsh` or `powershell.exe`) and automatically attempts
/// structured JSON parsing into native Hashbrowny records/values.
pub fn run_powershell(command: &str) -> Result<PowerShellOutput> {
    let shell = if cfg!(windows) {
        if command_exists("pwsh.exe") {
            "pwsh.exe"
        } else {
            "powershell.exe"
        }
    } else if command_exists("pwsh") {
        "pwsh"
    } else {
        bail!("PowerShell (`pwsh` / `powershell.exe`) was not found on PATH");
    };

    // Wrap command to capture objects as JSON when possible while preserving plain text fallback
    let wrapped = format!(
        "$__hsb_out = & {{ {} }}; if ($null -eq $__hsb_out) {{ '' }} elseif ($__hsb_out -is [string]) {{ $__hsb_out }} else {{ $__hsb_out | ConvertTo-Json -Depth 6 -Compress }}",
        command
    );

    let out = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-Command", &wrapped])
        .output()
        .with_context(|| format!("Failed to invoke {}", shell))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "PowerShell exited with status {}: {}",
            out.status.code().unwrap_or(1),
            err
        );
    }

    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Ok(PowerShellOutput::Text(String::new()));
    }

    if let Some(records) = parse_records_from_json_str(&text) {
        return Ok(PowerShellOutput::Records(records));
    }

    if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(&text) {
        return Ok(PowerShellOutput::Value(Value::from_json(&json_val)));
    }

    Ok(PowerShellOutput::Text(text))
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|d| d.join(bin).is_file())
}
