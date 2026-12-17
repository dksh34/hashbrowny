//! Self-Healing System Doctor & Smart Error Diagnosis (`src/builders/doctor.rs`)
//!
//! Audits Hashbrowny installation health (`PATH`, desktop launcher, `~/.hsb`, `~/.config/hsb`,
//! `vault.db`, and common host tools), repairs missing directories/config stores cleanly when
//! `--fix` or `repair system setup` is used, and diagnoses failed commands (`fix last error` / `Ctrl+F`).

use crate::engine::value::{StreamRecord, Value};
use crate::grammar::diagnostics::suggest_command;
use anyhow::Result;
use std::fs;
use std::path::PathBuf;

fn hsb_home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("HSB_HOME_DIR") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hsb")
}

fn hsb_config_dir() -> PathBuf {
    if let Ok(p) = std::env::var("HSB_CONFIG_DIR") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("hsb")
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let p = dir.join(bin);
        if p.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            if dir.join(format!("{}.exe", bin)).is_file() {
                return true;
            }
        }
        false
    })
}

fn make_check(check: &str, status: &str, detail: String, fixed: bool) -> StreamRecord {
    let mut rec = StreamRecord::new();
    rec.insert("check".to_string(), Value::String(check.to_string()));
    rec.insert("status".to_string(), Value::String(status.to_string()));
    rec.insert("detail".to_string(), Value::String(detail));
    rec.insert("fixed".to_string(), Value::Bool(fixed));
    rec
}

pub fn run_doctor(fix: bool) -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();

    // 1. hsb binary on PATH
    if command_exists("hsb") {
        rows.push(make_check(
            "hsb_binary",
            "ok",
            "`hsb` found on PATH".to_string(),
            false,
        ));
    } else {
        let cur = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "hsb".to_string());
        rows.push(make_check(
            "hsb_binary",
            "warn",
            format!("`hsb` not in PATH (running from '{}')", cur),
            false,
        ));
    }

    // 2. OS desktop/app launcher presence
    let launcher_ok = if cfg!(target_os = "macos") {
        PathBuf::from("/Applications/Hashbrowny.app").exists()
    } else if cfg!(target_os = "windows") {
        dirs::data_local_dir()
            .map(|d| d.join("Microsoft/Windows/Start Menu/Programs/Hashbrowny.lnk").exists())
            .unwrap_or(false)
    } else {
        let user_desktop = dirs::home_dir()
            .map(|h| h.join(".local/share/applications/hashbrowny.desktop").exists())
            .unwrap_or(false);
        user_desktop || PathBuf::from("/usr/share/applications/hashbrowny.desktop").exists()
    };
    rows.push(make_check(
        "desktop_launcher",
        if launcher_ok { "ok" } else { "info" },
        if launcher_ok {
            "Desktop / app launcher registered".to_string()
        } else {
            "Desktop launcher not installed (run installers/<os>/install script if desired)"
                .to_string()
        },
        false,
    ));

    // 3. ~/.hsb & ~/.hsb/packages
    let home_dir = hsb_home_dir();
    let pkgs_dir = home_dir.join("packages");
    if pkgs_dir.is_dir() {
        rows.push(make_check(
            "hsb_home_dir",
            "ok",
            format!("'{}' ready", home_dir.display()),
            false,
        ));
    } else if fix {
        fs::create_dir_all(&pkgs_dir)?;
        rows.push(make_check(
            "hsb_home_dir",
            "fixed",
            format!("Created '{}'", pkgs_dir.display()),
            true,
        ));
    } else {
        rows.push(make_check(
            "hsb_home_dir",
            "warn",
            format!("Missing '{}'; run `hsb doctor --fix`", pkgs_dir.display()),
            false,
        ));
    }

    // 4. ~/.config/hsb & registry.db
    let cfg_dir = hsb_config_dir();
    let reg_file = cfg_dir.join("registry.db");
    if cfg_dir.is_dir() && reg_file.is_file() {
        rows.push(make_check(
            "config_registry",
            "ok",
            format!("'{}' ready", reg_file.display()),
            false,
        ));
    } else if fix {
        fs::create_dir_all(&cfg_dir)?;
        if !reg_file.is_file() {
            fs::write(&reg_file, "{}\n")?;
        }
        rows.push(make_check(
            "config_registry",
            "fixed",
            format!("Initialized '{}'", reg_file.display()),
            true,
        ));
    } else {
        rows.push(make_check(
            "config_registry",
            "warn",
            format!(
                "Missing '{}'; run `hsb doctor --fix`",
                reg_file.display()
            ),
            false,
        ));
    }

    // 5. vault.db integrity check
    let vault_file = cfg_dir.join("vault.db");
    if !vault_file.exists() {
        rows.push(make_check(
            "secret_vault",
            "ok",
            "No vault.db yet (created on first `save secret`)".to_string(),
            false,
        ));
    } else {
        match fs::read_to_string(&vault_file)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            Some(_) => rows.push(make_check(
                "secret_vault",
                "ok",
                format!("'{}' JSON structure valid", vault_file.display()),
                false,
            )),
            None => rows.push(make_check(
                "secret_vault",
                "warn",
                format!("'{}' is unreadable or malformed", vault_file.display()),
                false,
            )),
        }
    }

    // 6. Common host utilities
    for tool in ["git", "sqlite3", "ssh"] {
        let present = command_exists(tool);
        rows.push(make_check(
            &format!("tool_{}", tool),
            if present { "ok" } else { "info" },
            if present {
                format!("`{}` available", tool)
            } else {
                format!("`{}` not found on PATH", tool)
            },
            false,
        ));
    }
    let container_tool = command_exists("docker") || command_exists("podman");
    rows.push(make_check(
        "tool_container_runtime",
        if container_tool { "ok" } else { "info" },
        if container_tool {
            "docker/podman runtime available".to_string()
        } else {
            "Neither docker nor podman found on PATH".to_string()
        },
        false,
    ));

    Ok(rows)
}

pub fn diagnose_last_error(last_cmd: Option<&str>, last_err: Option<&str>) -> String {
    let cmd = last_cmd.unwrap_or("").trim();
    let err = last_err.unwrap_or("").trim();
    if cmd.is_empty() && err.is_empty() {
        return "No failed command recorded yet in this session.".to_string();
    }

    let lower_err = err.to_ascii_lowercase();
    let mut advice = Vec::new();
    advice.push(format!(
        "Last failure: {}{}",
        if cmd.is_empty() { "<unknown>" } else { cmd },
        if err.is_empty() {
            String::new()
        } else {
            format!(" — {}", err)
        }
    ));

    if lower_err.contains("permission denied") || lower_err.contains("operation not permitted") {
        advice.push(
            "Suggested fix: Check file permissions (`show details for \"<path>\"` or `change permissions of \"<path>\" to \"executable\"`) or retry with elevated privileges (`sudo`)."
                .to_string(),
        );
    }

    if lower_err.contains("address already in use") || lower_err.contains("eaddrinuse") {
        let port_hint = extract_port_hint(err).or_else(|| extract_port_hint(cmd));
        if let Some(p) = port_hint {
            advice.push(format!(
                "Suggested fix: Port {} is busy. Inspect `show open ports` or run `stop process on port {}`.",
                p, p
            ));
        } else {
            advice.push(
                "Suggested fix: Run `show open ports` and free the conflicting port with `stop process on port <N>`."
                    .to_string(),
            );
        }
    }

    if lower_err.contains("module") && lower_err.contains("not found") {
        if let Some(mod_name) = extract_quoted_segment(err) {
            advice.push(format!(
                "Suggested fix: Install the missing module with `install module \"{}\"` (or check `hsb install`).",
                mod_name
            ));
        } else {
            advice.push(
                "Suggested fix: Run `install module \"<package>\"` or `hsb install`.".to_string(),
            );
        }
    }

    if lower_err.contains("not found")
        || lower_err.contains("expected")
        || lower_err.contains("unknown")
        || lower_err.contains("did you mean")
        || !cmd.is_empty()
    {
        if let Some(sug) = suggest_command(cmd) {
            advice.push(format!(
                "Did you mean: {} ? (Run `how do i \"<goal>\"` to browse matching English commands.)",
                sug
            ));
        }
    }

    if advice.len() == 1 {
        advice.push(
            "Suggested fix: Run `run system doctor` to inspect environment health or `how do i \"<task>\"` for pure-English syntax."
                .to_string(),
        );
    }

    advice.join("\n")
}

fn extract_port_hint(s: &str) -> Option<u16> {
    for tok in s.split(|c: char| !c.is_ascii_digit()) {
        if tok.len() >= 2 && tok.len() <= 5 {
            if let Ok(p) = tok.parse::<u16>() {
                if p >= 80 {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn extract_quoted_segment(s: &str) -> Option<&str> {
    for q in ['\'', '"'] {
        if let Some(start) = s.find(q) {
            let rest = &s[start + 1..];
            if let Some(end) = rest.find(q) {
                return Some(&rest[..end]);
            }
        }
    }
    None
}
