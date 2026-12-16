//! Universal Cross-OS Task Scheduler (`src/builders/scheduler.rs`)
//!
//! Abstracts recurring and time-of-day script schedules across:
//! - Windows: `schtasks`
//! - Linux: `systemd` user timers (`~/.config/systemd/user/`) with `crontab` fallback
//! - macOS: `launchd` LaunchAgents (`~/Library/LaunchAgents/`)
//! - Hermetic mode: `HSB_SCHEDULER_DIR` env override writes deterministic task manifests
//!   for CI/unit testing without mutating host system daemons.

use crate::engine::value::{StreamRecord, Value};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ScheduleSpec {
    Every { amount: u64, unit: String },
    At { time_hhmm: String },
}

impl ScheduleSpec {
    pub fn describe(&self) -> String {
        match self {
            ScheduleSpec::Every { amount, unit } => format!("every {} {}", amount, unit),
            ScheduleSpec::At { time_hhmm } => format!("at {}", time_hhmm),
        }
    }

    pub fn to_systemd_on_calendar(&self) -> Result<String> {
        match self {
            ScheduleSpec::At { time_hhmm } => {
                validate_hhmm(time_hhmm)?;
                Ok(format!("*-*-* {}:00", time_hhmm))
            }
            ScheduleSpec::Every { amount, unit } => {
                let u = unit.to_ascii_lowercase();
                if u.starts_with("day") {
                    Ok(format!("*-*-1/{} 00:00:00", (*amount).max(1)))
                } else if u.starts_with("hour") {
                    Ok(format!("*-*-* 0/{}:00:00", (*amount).max(1)))
                } else {
                    Ok(format!("*-*-* *:0/{}:00", (*amount).max(1)))
                }
            }
        }
    }

    pub fn to_cron_expr(&self) -> Result<String> {
        match self {
            ScheduleSpec::At { time_hhmm } => {
                let (hh, mm) = validate_hhmm(time_hhmm)?;
                Ok(format!("{} {} * * *", mm, hh))
            }
            ScheduleSpec::Every { amount, unit } => {
                let amt = (*amount).max(1);
                let u = unit.to_ascii_lowercase();
                if u.starts_with("hour") {
                    Ok(format!("0 */{} * * *", amt))
                } else if u.starts_with("day") {
                    Ok(format!("0 0 */{} * *", amt))
                } else {
                    Ok(format!("*/{} * * * *", amt))
                }
            }
        }
    }
}

fn validate_hhmm(s: &str) -> Result<(u32, u32)> {
    let Some((h_str, m_str)) = s.trim().split_once(':') else {
        bail!("Expected HH:MM time format, got '{}'", s);
    };
    let hh: u32 = h_str
        .parse()
        .with_context(|| format!("Invalid hour in '{}'", s))?;
    let mm: u32 = m_str
        .parse()
        .with_context(|| format!("Invalid minute in '{}'", s))?;
    if hh > 23 || mm > 59 {
        bail!("Time '{}' out of 00:00..23:59 range", s);
    }
    Ok((hh, mm))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TaskMetadata {
    name: String,
    script: String,
    schedule: String,
    backend: String,
}

fn sanitize_task_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    cleaned.trim_matches('-').to_string()
}

fn derive_task_name(script_path: &Path, explicit_name: Option<&str>) -> String {
    if let Some(n) = explicit_name {
        let clean = sanitize_task_name(n);
        if !clean.is_empty() {
            return clean;
        }
    }
    let stem = script_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("task");
    sanitize_task_name(stem)
}

fn hermetic_dir() -> Option<PathBuf> {
    std::env::var_os("HSB_SCHEDULER_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn meta_store_dir() -> PathBuf {
    if let Some(d) = hermetic_dir() {
        return d;
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("hsb")
        .join("schedules")
}

pub fn schedule_task(
    script_path: &Path,
    spec: &ScheduleSpec,
    explicit_name: Option<&str>,
) -> Result<StreamRecord> {
    let name = derive_task_name(script_path, explicit_name);
    let abs_script = fs::canonicalize(script_path).unwrap_or_else(|_| script_path.to_path_buf());
    let script_str = abs_script.to_string_lossy().into_owned();
    let hsb_bin = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "hsb".to_string());

    let backend = if let Some(dir) = hermetic_dir() {
        fs::create_dir_all(&dir)?;
        let unit_file = dir.join(format!("hashbrowny-{}.timer", name));
        let calendar = spec.to_systemd_on_calendar()?;
        fs::write(
            &unit_file,
            format!(
                "[Unit]\nDescription=Hashbrowny Task {}\n[Timer]\nOnCalendar={}\nPersistent=true\n",
                name, calendar
            ),
        )?;
        "hermetic".to_string()
    } else if cfg!(windows) {
        let task_id = format!("Hashbrowny\\{}", name);
        let cmd_str = format!("\"{}\" \"{}\"", hsb_bin, script_str);
        let mut args = vec![
            "/Create".to_string(),
            "/F".to_string(),
            "/TN".to_string(),
            task_id,
            "/TR".to_string(),
            cmd_str,
        ];
        match spec {
            ScheduleSpec::At { time_hhmm } => {
                validate_hhmm(time_hhmm)?;
                args.extend([
                    "/SC".to_string(),
                    "DAILY".to_string(),
                    "/ST".to_string(),
                    time_hhmm.clone(),
                ]);
            }
            ScheduleSpec::Every { amount, unit } => {
                let u = unit.to_ascii_lowercase();
                if u.starts_with("hour") {
                    args.extend([
                        "/SC".to_string(),
                        "HOURLY".to_string(),
                        "/MO".to_string(),
                        (*amount).max(1).to_string(),
                    ]);
                } else if u.starts_with("day") {
                    args.extend([
                        "/SC".to_string(),
                        "DAILY".to_string(),
                        "/MO".to_string(),
                        (*amount).max(1).to_string(),
                    ]);
                } else {
                    args.extend([
                        "/SC".to_string(),
                        "MINUTE".to_string(),
                        "/MO".to_string(),
                        (*amount).max(1).to_string(),
                    ]);
                }
            }
        }
        let st = Command::new("schtasks")
            .args(&args)
            .status()
            .context("Failed to execute schtasks")?;
        if !st.success() {
            bail!("schtasks /Create failed with status {}", st);
        }
        "schtasks".to_string()
    } else if cfg!(target_os = "macos") {
        let agents_dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("LaunchAgents");
        fs::create_dir_all(&agents_dir)?;
        let label = format!("sh.hashbrowny.{}", name);
        let plist_path = agents_dir.join(format!("{}.plist", label));
        let trigger_xml = match spec {
            ScheduleSpec::Every { amount, unit } => {
                let mult = if unit.to_ascii_lowercase().starts_with("hour") {
                    3600
                } else if unit.to_ascii_lowercase().starts_with("day") {
                    86400
                } else {
                    60
                };
                format!(
                    "<key>StartInterval</key>\n  <integer>{}</integer>",
                    (*amount).max(1) * mult
                )
            }
            ScheduleSpec::At { time_hhmm } => {
                let (hh, mm) = validate_hhmm(time_hhmm)?;
                format!(
                    "<key>StartCalendarInterval</key>\n  <dict><key>Hour</key><integer>{}</integer><key>Minute</key><integer>{}</integer></dict>",
                    hh, mm
                )
            }
        };
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{}</string>\n  <key>ProgramArguments</key>\n  <array><string>{}</string><string>{}</string></array>\n  {}\n</dict>\n</plist>\n",
            label, hsb_bin, script_str, trigger_xml
        );
        fs::write(&plist_path, plist)?;
        let _ = Command::new("launchctl")
            .args(["load", "-w"])
            .arg(&plist_path)
            .status();
        "launchd".to_string()
    } else {
        // Linux: prefer systemd user timer, fallback to user crontab
        let systemd_dir = dirs::config_dir()
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".config")
            })
            .join("systemd")
            .join("user");
        fs::create_dir_all(&systemd_dir)?;

        let unit_base = format!("hashbrowny-{}", name);
        let service_path = systemd_dir.join(format!("{}.service", unit_base));
        let timer_path = systemd_dir.join(format!("{}.timer", unit_base));
        let calendar = spec.to_systemd_on_calendar()?;

        fs::write(
            &service_path,
            format!(
                "[Unit]\nDescription=Hashbrowny scheduled task {}\n\n[Service]\nType=oneshot\nExecStart=\"{}\" \"{}\"\n",
                name, hsb_bin, script_str
            ),
        )?;
        fs::write(
            &timer_path,
            format!(
                "[Unit]\nDescription=Hashbrowny timer for {}\n\n[Timer]\nOnCalendar={}\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n",
                name, calendar
            ),
        )?;

        let systemd_ok = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()
            .is_ok_and(|s| s.success())
            && Command::new("systemctl")
                .args(["--user", "enable", "--now", &format!("{}.timer", unit_base)])
                .status()
                .is_ok_and(|s| s.success());

        if systemd_ok {
            "systemd-user".to_string()
        } else {
            // Crontab fallback if user systemd D-Bus session is unavailable (e.g., containers/headless)
            let cron_expr = spec.to_cron_expr()?;
            install_cron_entry(&name, &cron_expr, &hsb_bin, &script_str)?;
            "cron".to_string()
        }
    };

    let meta_dir = meta_store_dir();
    fs::create_dir_all(&meta_dir)?;
    let meta = TaskMetadata {
        name: name.clone(),
        script: script_str.clone(),
        schedule: spec.describe(),
        backend: backend.clone(),
    };
    fs::write(
        meta_dir.join(format!("{}.json", name)),
        serde_json::to_string_pretty(&meta)?,
    )?;

    let mut rec = StreamRecord::new();
    rec.insert("name".to_string(), Value::String(name));
    rec.insert("script".to_string(), Value::String(script_str));
    rec.insert("schedule".to_string(), Value::String(spec.describe()));
    rec.insert("backend".to_string(), Value::String(backend));
    Ok(rec)
}

fn install_cron_entry(name: &str, cron_expr: &str, hsb_bin: &str, script_str: &str) -> Result<()> {
    let existing = Command::new("crontab").arg("-l").output();
    let mut lines: Vec<String> = match existing {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.contains(&format!("# hashbrowny:{}", name)))
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    };
    lines.push(format!(
        "{} \"{}\" \"{}\" # hashbrowny:{}",
        cron_expr, hsb_bin, script_str, name
    ));
    let payload = format!("{}\n", lines.join("\n"));

    let mut child = Command::new("crontab")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("Failed to invoke crontab")?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin.write_all(payload.as_bytes())?;
    }
    let st = child.wait()?;
    if !st.success() {
        bail!("crontab update failed with status {}", st);
    }
    Ok(())
}

pub fn list_scheduled_tasks() -> Result<Vec<StreamRecord>> {
    let dir = meta_store_dir();
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(meta) = serde_json::from_str::<TaskMetadata>(&raw) {
                    let mut rec = StreamRecord::new();
                    rec.insert("name".to_string(), Value::String(meta.name));
                    rec.insert("script".to_string(), Value::String(meta.script));
                    rec.insert("schedule".to_string(), Value::String(meta.schedule));
                    rec.insert("backend".to_string(), Value::String(meta.backend));
                    out.push(rec);
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.get("name")
            .map(|v| v.to_string())
            .cmp(&b.get("name").map(|v| v.to_string()))
    });
    Ok(out)
}

pub fn unschedule_task(raw_name: &str) -> Result<bool> {
    let name = sanitize_task_name(raw_name);
    let meta_path = meta_store_dir().join(format!("{}.json", name));
    let existed = meta_path.exists();

    if let Some(dir) = hermetic_dir() {
        let _ = fs::remove_file(dir.join(format!("hashbrowny-{}.timer", name)));
        let _ = fs::remove_file(&meta_path);
        return Ok(existed);
    }

    if cfg!(windows) {
        let _ = Command::new("schtasks")
            .args(["/Delete", "/F", "/TN", &format!("Hashbrowny\\{}", name)])
            .status();
    } else if cfg!(target_os = "macos") {
        let plist = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("LaunchAgents")
            .join(format!("sh.hashbrowny.{}.plist", name));
        if plist.exists() {
            let _ = Command::new("launchctl")
                .args(["unload", "-w"])
                .arg(&plist)
                .status();
            let _ = fs::remove_file(plist);
        }
    } else {
        let unit_base = format!("hashbrowny-{}", name);
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", &format!("{}.timer", unit_base)])
            .status();
        let systemd_dir = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("systemd")
            .join("user");
        let _ = fs::remove_file(systemd_dir.join(format!("{}.timer", unit_base)));
        let _ = fs::remove_file(systemd_dir.join(format!("{}.service", unit_base)));
        if let Ok(out) = Command::new("crontab").arg("-l").output() {
            if out.status.success() {
                let marker = format!("# hashbrowny:{}", name);
                let original = String::from_utf8_lossy(&out.stdout);
                if original.contains(&marker) {
                    let filtered: Vec<&str> = original
                        .lines()
                        .filter(|l| !l.contains(&marker))
                        .collect();
                    let payload = if filtered.is_empty() {
                        String::new()
                    } else {
                        format!("{}\n", filtered.join("\n"))
                    };
                    if let Ok(mut child) = Command::new("crontab")
                        .arg("-")
                        .stdin(std::process::Stdio::piped())
                        .spawn()
                    {
                        if let Some(mut stdin) = child.stdin.take() {
                            use std::io::Write;
                            let _ = stdin.write_all(payload.as_bytes());
                        }
                        let _ = child.wait();
                    }
                }
            }
        }
    }

    if existed {
        let _ = fs::remove_file(&meta_path);
    }
    Ok(existed)
}
