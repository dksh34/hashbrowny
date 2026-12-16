//! Legacy OS-Specific Command Shims (`src/builders/shims.rs`)
//!
//! Intercepts common OS-specific commands (`ipconfig`, `pbcopy`, `pbpaste`, `clip`,
//! `dir`, `open`) when not natively present on the host OS (or when `HSB_FORCE_SHIMS=1`
//! is set) and routes them seamlessly through Hashbrowny's cross-OS builders.

use crate::builders::clipboard;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

pub fn is_known_shim(cmd: &str) -> bool {
    matches!(
        cmd.to_ascii_lowercase().as_str(),
        "ipconfig" | "pbcopy" | "pbpaste" | "clip" | "dir" | "open"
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
            // Pure-Rust fallback reading /sys/class/net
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
            let Some(target) = args.first() else {
                let _ = writeln!(stderr, "hsb shim open: expected target file or URL");
                return 1;
            };
            let res = if cfg!(windows) {
                Command::new("cmd").args(["/C", "start", "", target]).status()
            } else if cfg!(target_os = "macos") {
                Command::new("open").arg(target).status()
            } else {
                Command::new("xdg-open").arg(target).status()
            };
            match res {
                Ok(st) => st.code().unwrap_or(1),
                Err(e) => {
                    let _ = writeln!(stderr, "hsb shim open: {}", e);
                    1
                }
            }
        }

        _ => 127,
    }
}
