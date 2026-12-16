//! Legacy OS-Specific Command Shims (`src/builders/shims.rs`)
//!
//! Intercepts common OS-specific commands (`ipconfig`, `pbcopy`, `pbpaste`, `clip`,
//! `dir`, `open`, `mdfind`, `defaults`, `caffeinate`, `say`) when not natively
//! present on the host OS (or when `HSB_FORCE_SHIMS=1` is set) and routes them
//! seamlessly through Hashbrowny's cross-OS builders.

use crate::builders::{clipboard, desktop, registry_store};
use crate::engine::value::Value;
use crate::os::current_platform;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub fn is_known_shim(cmd: &str) -> bool {
    matches!(
        cmd.to_ascii_lowercase().as_str(),
        "ipconfig"
            | "pbcopy"
            | "pbpaste"
            | "clip"
            | "dir"
            | "open"
            | "mdfind"
            | "defaults"
            | "caffeinate"
            | "say"
    )
}

pub fn is_native_binary_in_path(cmd: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(cmd);
        if cand.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                if dir.join(format!("{}.{}", cmd, ext)).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn should_use_shim(cmd: &str) -> bool {
    if !is_known_shim(cmd) {
        return false;
    }
    if std::env::var("HSB_FORCE_SHIMS").as_deref() == Ok("1") {
        return true;
    }
    !is_native_binary_in_path(cmd)
}

pub fn execute_shim(
    cmd: &str,
    args: &[String],
    cwd: &Path,
    mut stdin: Box<dyn Read + Send>,
    mut stdout: Box<dyn Write + Send>,
    mut stderr: Box<dyn Write + Send>,
) -> i32 {
    match cmd.to_ascii_lowercase().as_str() {
        "pbcopy" | "clip" => {
            let text = if !args.is_empty() {
                args.join(" ")
            } else {
                let mut buf = String::new();
                if let Err(e) = stdin.read_to_string(&mut buf) {
                    let _ = writeln!(stderr, "hsb shim {}: read error: {}", cmd, e);
                    return 1;
                }
                buf
            };
            match clipboard::copy_to_clipboard(&text) {
                Ok(_) => 0,
                Err(e) => {
                    let _ = writeln!(stderr, "hsb shim {}: {}", cmd, e);
                    1
                }
            }
        }

        "pbpaste" => match clipboard::paste_from_clipboard() {
            Ok(text) => {
                let _ = write!(stdout, "{}", text);
                let _ = stdout.flush();
                0
            }
            Err(e) => {
                let _ = writeln!(stderr, "hsb shim pbpaste: {}", e);
                1
            }
        },

        "ipconfig" => {
            if let Ok(out) = Command::new("ip").args(["-brief", "addr"]).output() {
                if out.status.success() {
                    let _ = stdout.write_all(&out.stdout);
                    let _ = stdout.flush();
                    return 0;
                }
            }
            if let Ok(out) = Command::new("ifconfig").output() {
                if out.status.success() {
                    let _ = stdout.write_all(&out.stdout);
                    let _ = stdout.flush();
                    return 0;
                }
            }
            if let Ok(entries) = fs::read_dir("/sys/class/net") {
                for entry in entries.flatten() {
                    let iface = entry.file_name().to_string_lossy().into_owned();
                    let state = fs::read_to_string(entry.path().join("operstate"))
                        .unwrap_or_else(|_| "unknown".to_string());
                    let addr = fs::read_to_string(entry.path().join("address"))
                        .unwrap_or_else(|_| "00:00:00:00:00:00".to_string());
                    let _ = writeln!(
                        stdout,
                        "{:<14} state={:<8} mac={}",
                        iface,
                        state.trim(),
                        addr.trim()
                    );
                }
                let _ = stdout.flush();
                return 0;
            }
            let _ = writeln!(stderr, "hsb shim ipconfig: no network inspection source");
            1
        }

        "dir" => {
            let target = args.first().map(Path::new).unwrap_or(cwd);
            let resolved = if target.is_absolute() {
                target.to_path_buf()
            } else {
                cwd.join(target)
            };
            match fs::read_dir(&resolved) {
                Ok(entries) => {
                    let mut rows: Vec<String> = entries
                        .flatten()
                        .map(|e| {
                            let name = e.file_name().to_string_lossy().into_owned();
                            if e.path().is_dir() {
                                format!("<DIR>  {}", name)
                            } else {
                                format!("       {}", name)
                            }
                        })
                        .collect();
                    rows.sort();
                    for r in rows {
                        let _ = writeln!(stdout, "{}", r);
                    }
                    let _ = stdout.flush();
                    0
                }
                Err(e) => {
                    let _ = writeln!(stderr, "hsb shim dir: {}: {}", resolved.display(), e);
                    1
                }
            }
        }

        "open" => {
            if args.len() >= 2 && args[0] == "-a" {
                return match desktop::open_app(&args[1]) {
                    Ok(_) => 0,
                    Err(e) => {
                        let _ = writeln!(stderr, "hsb shim open -a: {}", e);
                        1
                    }
                };
            }
            let Some(target) = args.first() else {
                let _ = writeln!(stderr, "hsb shim open: expected target file or URL");
                return 1;
            };
            match desktop::open_url(target) {
                Ok(_) => 0,
                Err(e) => {
                    let _ = writeln!(stderr, "hsb shim open: {}", e);
                    1
                }
            }
        }

        "mdfind" => {
            let mut onlyin: Option<&Path> = None;
            let mut query_parts: Vec<&str> = Vec::new();
            let mut i = 0;
            while i < args.len() {
                if args[i] == "-onlyin" && i + 1 < args.len() {
                    onlyin = Some(Path::new(&args[i + 1]));
                    i += 2;
                } else if args[i] == "-name" {
                    i += 1;
                } else {
                    query_parts.push(&args[i]);
                    i += 1;
                }
            }
            let query = query_parts.join(" ");
            if query.is_empty() {
                let _ = writeln!(stderr, "hsb shim mdfind: expected search query");
                return 1;
            }
            match desktop::spotlight_search(&query, onlyin) {
                Ok(records) => {
                    for rec in records {
                        if let Some(p) = rec.get("path") {
                            let _ = writeln!(stdout, "{}", p);
                        }
                    }
                    let _ = stdout.flush();
                    0
                }
                Err(e) => {
                    let _ = writeln!(stderr, "hsb shim mdfind: {}", e);
                    1
                }
            }
        }

        "defaults" => execute_defaults_shim(args, &mut stdout, &mut stderr),

        "caffeinate" => {
            let mut seconds: Option<u64> = None;
            let mut cmd_parts: Vec<&str> = Vec::new();
            let mut i = 0;
            while i < args.len() {
                if args[i] == "-t" && i + 1 < args.len() {
                    seconds = args[i + 1].parse::<u64>().ok();
                    i += 2;
                } else if args[i].starts_with('-') {
                    i += 1;
                } else {
                    cmd_parts.push(&args[i]);
                    i += 1;
                }
            }
            if !cmd_parts.is_empty() {
                let cmd_str = cmd_parts.join(" ");
                match desktop::keep_awake_while_running(&cmd_str) {
                    Ok(code) => code,
                    Err(e) => {
                        let _ = writeln!(stderr, "hsb shim caffeinate: {}", e);
                        1
                    }
                }
            } else {
                let dur = Duration::from_secs(seconds.unwrap_or(1));
                match desktop::keep_awake_for(dur) {
                    Ok(_) => 0,
                    Err(e) => {
                        let _ = writeln!(stderr, "hsb shim caffeinate: {}", e);
                        1
                    }
                }
            }
        }

        "say" => {
            let text = if !args.is_empty() {
                args.join(" ")
            } else {
                let mut buf = String::new();
                let _ = stdin.read_to_string(&mut buf);
                buf
            };
            if std::env::var("HSB_FORCE_SHIMS").as_deref() != Ok("1") {
                if cfg!(windows) {
                    let esc = text.replace('\'', "''");
                    if let Ok(st) = Command::new("powershell.exe")
                        .args([
                            "-NoProfile",
                            "-Command",
                            &format!("Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak('{}')", esc),
                        ])
                        .status()
                    {
                        if st.success() {
                            return 0;
                        }
                    }
                } else {
                    for tts in ["spd-say", "espeak"] {
                        if let Ok(st) = Command::new(tts).arg(&text).status() {
                            if st.success() {
                                return 0;
                            }
                        }
                    }
                }
            }
            let _ = writeln!(stdout, "{}", text);
            let _ = stdout.flush();
            0
        }

        _ => 127,
    }
}

fn execute_defaults_shim(
    args: &[String],
    stdout: &mut Box<dyn Write + Send>,
    stderr: &mut Box<dyn Write + Send>,
) -> i32 {
    if args.len() < 3 {
        let _ = writeln!(
            stderr,
            "hsb shim defaults: expected `defaults <read|write|delete> <domain> <key> [value]`"
        );
        return 1;
    }
    let platform = current_platform();
    let op = args[0].to_ascii_lowercase();
    let full_key = format!("{}/{}", args[1], args[2]);

    match op.as_str() {
        "read" => match registry_store::read_config_key(platform.as_ref(), &full_key) {
            Ok(Some(v)) => {
                let _ = writeln!(stdout, "{}", v);
                let _ = stdout.flush();
                0
            }
            Ok(None) => {
                let _ = writeln!(stderr, "defaults: key '{}' not found", full_key);
                1
            }
            Err(e) => {
                let _ = writeln!(stderr, "defaults read error: {}", e);
                1
            }
        },
        "write" => {
            if args.len() < 4 {
                let _ = writeln!(stderr, "hsb shim defaults write: missing value");
                return 1;
            }
            let raw_val = if args[3].starts_with('-') && args.len() >= 5 {
                &args[4]
            } else {
                &args[3]
            };
            let val = if raw_val.eq_ignore_ascii_case("true") || raw_val.eq_ignore_ascii_case("YES")
            {
                Value::Bool(true)
            } else if raw_val.eq_ignore_ascii_case("false") || raw_val.eq_ignore_ascii_case("NO")
            {
                Value::Bool(false)
            } else if let Ok(i) = raw_val.parse::<i64>() {
                Value::Int(i)
            } else if let Ok(f) = raw_val.parse::<f64>() {
                Value::Float(f)
            } else {
                Value::String(raw_val.clone())
            };
            match registry_store::set_config_key(platform.as_ref(), &full_key, val) {
                Ok(_) => 0,
                Err(e) => {
                    let _ = writeln!(stderr, "defaults write error: {}", e);
                    1
                }
            }
        }
        "delete" => match registry_store::delete_config_key(platform.as_ref(), &full_key) {
            Ok(true) => 0,
            Ok(false) => {
                let _ = writeln!(stderr, "defaults: key '{}' not found", full_key);
                1
            }
            Err(e) => {
                let _ = writeln!(stderr, "defaults delete error: {}", e);
                1
            }
        },
        _ => {
            let _ = writeln!(stderr, "hsb shim defaults: unsupported action '{}'", op);
            1
        }
    }
}
