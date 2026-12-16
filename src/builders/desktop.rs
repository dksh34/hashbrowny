//! Cross-OS Desktop & macOS-Inspired Builders (`src/builders/desktop.rs`)
//!
//! Provides unified implementations across macOS, Linux, and Windows for:
//! - Desktop Notifications (`notify "<title>" with "<message>"`)
//! - Spotlight / Instant File Search (`spotlight search "<query>" [in "<dir>"]`)
//! - Native App & URL Opener (`open app "<name>"`, `open url "<url>"`)
//! - Keep Awake / Prevent Sleep (`keep awake for <duration>`, `keep awake while running "<cmd>"`)

use crate::engine::value::{StreamRecord, Value};
use anyhow::{bail, Context, Result};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;
use walkdir::WalkDir;

fn append_jsonl_log(path: &Path, entry: &serde_json::Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", serde_json::to_string(entry)?)?;
    Ok(())
}

/// Sends a native desktop notification (`osascript` on macOS, `notify-send` on Linux,
/// PowerShell balloon/toast on Windows, or `HSB_NOTIFY_LOG` in hermetic mode).
pub fn send_notification(title: &str, message: &str) -> Result<()> {
    if let Some(log_path) = std::env::var_os("HSB_NOTIFY_LOG").filter(|v| !v.is_empty()) {
        return append_jsonl_log(
            Path::new(&log_path),
            &serde_json::json!({ "title": title, "message": message }),
        );
    }

    if cfg!(target_os = "macos") {
        let esc_msg = message.replace('\\', "\\\\").replace('"', "\\\"");
        let esc_title = title.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            esc_msg, esc_title
        );
        let st = Command::new("osascript")
            .args(["-e", &script])
            .status()
            .context("Failed to execute osascript notification")?;
        if !st.success() {
            bail!("osascript notification failed with status {}", st);
        }
        return Ok(());
    }

    if cfg!(windows) {
        let esc_title = title.replace('\'', "''");
        let esc_msg = message.replace('\'', "''");
        let ps_script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $n = New-Object System.Windows.Forms.NotifyIcon; $n.Icon = [System.Drawing.SystemIcons]::Information; $n.BalloonTipTitle = '{t}'; $n.BalloonTipText = '{m}'; $n.Visible = $true; $n.ShowBalloonTip(4000)",
            t = esc_title,
            m = esc_msg
        );
        let st = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &ps_script])
            .status()
            .context("Failed to send Windows toast/balloon notification")?;
        if !st.success() {
            println!("[{}] {}", title, message);
        }
        return Ok(());
    }

    // Linux: try `notify-send` when a desktop notification bus is available; fall back to stdout
    if let Ok(st) = Command::new("notify-send").args([title, message]).status() {
        if st.success() {
            return Ok(());
        }
    }
    println!("[Notification: {}] {}", title, message);
    Ok(())
}

/// Searches files instantaneously across macOS (`mdfind`), Linux (`plocate`/`locate` or parallel `WalkDir`),
/// and Windows (`WalkDir`), emitting structured [`StreamRecord`] objects (`name`, `path`, `dir`, `size`, `backend`).
pub fn spotlight_search(query: &str, dir: Option<&Path>) -> Result<Vec<StreamRecord>> {
    let force_walk = std::env::var("HSB_SPOTLIGHT_FALLBACK").as_deref() == Ok("1");

    if cfg!(target_os = "macos") && !force_walk {
        let mut cmd = Command::new("mdfind");
        if let Some(d) = dir {
            cmd.arg("-onlyin").arg(d);
        }
        cmd.arg("-name").arg(query);
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let mut records = Vec::new();
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let p = line.trim();
                    if !p.is_empty() {
                        records.push(path_to_record(Path::new(p), "mdfind"));
                    }
                }
                return Ok(records);
            }
        }
    }

    if cfg!(target_os = "linux") && dir.is_none() && !force_walk {
        for bin in ["plocate", "locate"] {
            if let Ok(out) = Command::new(bin).args(["-i", "-l", "200", query]).output() {
                if out.status.success() {
                    let mut records = Vec::new();
                    for line in String::from_utf8_lossy(&out.stdout).lines() {
                        let p = line.trim();
                        if !p.is_empty() {
                            records.push(path_to_record(Path::new(p), bin));
                        }
                    }
                    return Ok(records);
                }
            }
        }
    }

    // Cross-platform fast recursive filename/content-name walk fallback
    let search_root = dir
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let q_lower = query.to_ascii_lowercase();
    let mut records = Vec::new();

    for entry in WalkDir::new(&search_root)
        .max_depth(8)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            name != ".git" && name != "target" && name != "node_modules"
        })
        .flatten()
    {
        if records.len() >= 200 {
            break;
        }
        let path = entry.path();
        if path == search_root {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy();
        if file_name.to_ascii_lowercase().contains(&q_lower)
            || path.to_string_lossy().to_ascii_lowercase().contains(&q_lower)
        {
            records.push(path_to_record(path, "walkdir"));
        }
    }

    Ok(records)
}

fn path_to_record(path: &Path, backend: &str) -> StreamRecord {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let dir = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let size = fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0);

    let mut rec = StreamRecord::new();
    rec.insert("name".to_string(), Value::String(name));
    rec.insert(
        "path".to_string(),
        Value::String(path.to_string_lossy().into_owned()),
    );
    rec.insert("dir".to_string(), Value::String(dir));
    rec.insert("size".to_string(), Value::Int(size));
    rec.insert("backend".to_string(), Value::String(backend.to_string()));
    rec
}

/// Opens a desktop application by name (`open -a` on macOS, `gtk-launch`/binary on Linux,
/// `Start-Process` on Windows).
pub fn open_app(name: &str) -> Result<()> {
    if let Some(log_path) = std::env::var_os("HSB_OPEN_LOG").filter(|v| !v.is_empty()) {
        return append_jsonl_log(
            Path::new(&log_path),
            &serde_json::json!({ "kind": "app", "target": name }),
        );
    }

    if cfg!(target_os = "macos") {
        let st = Command::new("open")
            .args(["-a", name])
            .status()
            .with_context(|| format!("Failed to launch macOS app '{}'", name))?;
        if !st.success() {
            bail!("open -a '{}' failed with status {}", name, st);
        }
        return Ok(());
    }

    if cfg!(windows) {
        let esc = name.replace('\'', "''");
        let st = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &format!("Start-Process '{}'", esc)])
            .status()
            .with_context(|| format!("Failed to launch Windows app '{}'", name))?;
        if !st.success() {
            bail!("Start-Process '{}' failed with status {}", name, st);
        }
        return Ok(());
    }

    // Linux: try `gtk-launch`, then direct binary spawn, then `xdg-open`
    if let Ok(st) = Command::new("gtk-launch").arg(name).status() {
        if st.success() {
            return Ok(());
        }
    }
    if Command::new(name).spawn().is_ok() {
        return Ok(());
    }
    let st = Command::new("xdg-open")
        .arg(name)
        .status()
        .with_context(|| format!("Failed to open application '{}'", name))?;
    if !st.success() {
        bail!("Failed to open app '{}'", name);
    }
    Ok(())
}

/// Opens a URL or file path with the host OS default handler.
pub fn open_url(url: &str) -> Result<()> {
    if let Some(log_path) = std::env::var_os("HSB_OPEN_LOG").filter(|v| !v.is_empty()) {
        return append_jsonl_log(
            Path::new(&log_path),
            &serde_json::json!({ "kind": "url", "target": url }),
        );
    }

    if cfg!(target_os = "macos") {
        let st = Command::new("open")
            .arg(url)
            .status()
            .with_context(|| format!("Failed to open '{}'", url))?;
        if !st.success() {
            bail!("open '{}' failed with status {}", url, st);
        }
        return Ok(());
    }

    if cfg!(windows) {
        let st = Command::new("cmd")
            .args(["/C", "start", "", url])
            .status()
            .with_context(|| format!("Failed to open '{}'", url))?;
        if !st.success() {
            bail!("start '{}' failed with status {}", url, st);
        }
        return Ok(());
    }

    let st = Command::new("xdg-open")
        .arg(url)
        .status()
        .with_context(|| format!("Failed to xdg-open '{}'", url))?;
    if !st.success() {
        bail!("xdg-open '{}' failed with status {}", url, st);
    }
    Ok(())
}

/// Prevents the system from sleeping for `duration`.
pub fn keep_awake_for(duration: Duration) -> Result<()> {
    if std::env::var("HSB_AWAKE_DRY_RUN").as_deref() == Ok("1") {
        thread::sleep(duration);
        return Ok(());
    }

    if cfg!(target_os = "macos") {
        let secs = duration.as_secs().max(1);
        let st = Command::new("caffeinate")
            .args(["-dimsu", "-t", &secs.to_string()])
            .status()
            .context("Failed to execute caffeinate")?;
        if !st.success() {
            bail!("caffeinate exited with status {}", st);
        }
        return Ok(());
    }

    if cfg!(windows) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
            };
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
            }
            thread::sleep(duration);
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
            return Ok(());
        }
    }

    let secs = duration.as_secs_f64().max(0.01);
    if let Ok(st) = Command::new("systemd-inhibit")
        .args([
            "--what=idle:sleep",
            "--who=Hashbrowny",
            "--why=keep awake",
            "sleep",
            &format!("{:.3}", secs),
        ])
        .status()
    {
        if st.success() {
            return Ok(());
        }
    }
    thread::sleep(duration);
    Ok(())
}

/// Prevents the system from sleeping while executing `command`.
pub fn keep_awake_while_running(command: &str) -> Result<i32> {
    if std::env::var("HSB_AWAKE_DRY_RUN").as_deref() == Ok("1") {
        return run_shell_command(command);
    }

    if cfg!(target_os = "macos") {
        let st = Command::new("caffeinate")
            .args(["-dimsu", "--", "sh", "-c", command])
            .status()
            .context("Failed to execute caffeinate")?;
        return Ok(st.code().unwrap_or(1));
    }

    if cfg!(windows) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
            };
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
            }
            let res = run_shell_command(command);
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
            return res;
        }
    }

    if let Ok(st) = Command::new("systemd-inhibit")
        .args([
            "--what=idle:sleep",
            "--who=Hashbrowny",
            "--why=keep awake",
            "sh",
            "-c",
            command,
        ])
        .status()
    {
        return Ok(st.code().unwrap_or(1));
    }
    run_shell_command(command)
}

fn run_shell_command(command: &str) -> Result<i32> {
    let st = if cfg!(windows) {
        Command::new("cmd").args(["/C", command]).status()?
    } else {
        Command::new("sh").args(["-c", command]).status()?
    };
    Ok(st.code().unwrap_or(1))
}
