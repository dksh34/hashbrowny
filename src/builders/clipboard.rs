//! Universal Clipboard (`src/builders/clipboard.rs`)
//!
//! Routes clipboard read/write across:
//! - `HSB_CLIPBOARD_FILE` (hermetic file override for headless/CI testing)
//! - Windows: `clip.exe` / PowerShell `Get-Clipboard`
//! - macOS: `pbcopy` / `pbpaste`
//! - Linux: `wl-copy`/`wl-paste` (Wayland), `xclip` or `xsel` (X11), with `~/.cache/hsb/clipboard` fallback

use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn fallback_clipboard_file() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_CLIPBOARD_FILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    dirs::cache_dir()
        .unwrap_or_else(|| std::env::temp_dir())
        .join("hsb")
        .join("clipboard.txt")
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(bin);
        if cand.is_file() {
            return true;
        }
    }
    false
}

fn pipe_to_cmd(program: &str, args: &[&str], text: &str) -> Result<bool> {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return Ok(false),
    };
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let st = child.wait()?;
    Ok(st.success())
}

pub fn copy_to_clipboard(text: &str) -> Result<()> {
    if std::env::var_os("HSB_CLIPBOARD_FILE").is_some_and(|v| !v.is_empty()) {
        let p = fallback_clipboard_file();
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&p, text)?;
        return Ok(());
    }

    if cfg!(windows) {
        if pipe_to_cmd("clip.exe", &[], text)? {
            return Ok(());
        }
    } else if cfg!(target_os = "macos") {
        if pipe_to_cmd("pbcopy", &[], text)? {
            return Ok(());
        }
    } else {
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            && command_exists("wl-copy")
            && pipe_to_cmd("wl-copy", &[], text)?
        {
            return Ok(());
        }
        if std::env::var_os("DISPLAY").is_some() {
            if command_exists("xclip")
                && pipe_to_cmd("xclip", &["-selection", "clipboard"], text)?
            {
                return Ok(());
            }
            if command_exists("xsel")
                && pipe_to_cmd("xsel", &["--clipboard", "--input"], text)?
            {
                return Ok(());
            }
        }
    }

    // Headless / fallback clipboard file
    let p = fallback_clipboard_file();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&p, text).with_context(|| format!("Failed to write clipboard file '{}'", p.display()))
}

pub fn paste_from_clipboard() -> Result<String> {
    if std::env::var_os("HSB_CLIPBOARD_FILE").is_some_and(|v| !v.is_empty()) {
        let p = fallback_clipboard_file();
        return Ok(fs::read_to_string(&p).unwrap_or_default());
    }

    if cfg!(windows) {
        if let Ok(out) = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", "Get-Clipboard"])
            .output()
        {
            if out.status.success() {
                return Ok(String::from_utf8_lossy(&out.stdout)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string());
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("pbpaste").output() {
            if out.status.success() {
                return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
            }
        }
    } else {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && command_exists("wl-paste") {
            if let Ok(out) = Command::new("wl-paste").arg("--no-newline").output() {
                if out.status.success() {
                    return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
                }
            }
        }
        if std::env::var_os("DISPLAY").is_some() {
            if command_exists("xclip") {
                if let Ok(out) = Command::new("xclip")
                    .args(["-selection", "clipboard", "-o"])
                    .output()
                {
                    if out.status.success() {
                        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
                    }
                }
            }
            if command_exists("xsel") {
                if let Ok(out) = Command::new("xsel")
                    .args(["--clipboard", "--output"])
                    .output()
                {
                    if out.status.success() {
                        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
                    }
                }
            }
        }
    }

    let p = fallback_clipboard_file();
    Ok(fs::read_to_string(p).unwrap_or_default())
}
