//! Universal Legacy CLI Auto-Bridge (`src/builders/omni_bridge.rs`)
//!
//! Seamlessly intercepts legacy OS-specific commands (`lsblk`, `lsof`, `dmesg`, `lsusb`,
//! `lspci`, `arp`, `netstat`, `route`, `printenv`, `which`, `touch`, `realpath`, `cal`,
//! `screencapture`, `driverquery`, `systeminfo`, `ver`, `clear`, `cls`) across all platforms,
//! runs the matching cross-OS English builder, and emits a non-intrusive pure-English hint
//! to stderr so pipelines stay clean.

use crate::builders::{omni_terminal, universal_os};
use crate::engine::value::format_records_table;
use std::io::{Read, Write};
use std::path::Path;

pub fn is_bridged_command(cmd: &str) -> bool {
    matches!(
        cmd.to_ascii_lowercase().as_str(),
        "lsblk"
            | "lsof"
            | "dmesg"
            | "lsusb"
            | "lspci"
            | "arp"
            | "netstat"
            | "route"
            | "printenv"
            | "which"
            | "touch"
            | "realpath"
            | "cal"
            | "screencapture"
            | "driverquery"
            | "systeminfo"
            | "ver"
            | "clear"
            | "cls"
    )
}

pub fn should_use_omni_bridge(cmd: &str) -> bool {
    if std::env::var("HSB_OMNI_BRIDGE").as_deref() == Ok("0") {
        return false;
    }
    is_bridged_command(cmd)
}

pub fn pure_english_hint(cmd: &str) -> &'static str {
    match cmd.to_ascii_lowercase().as_str() {
        "lsblk" => "show block devices",
        "lsof" => "show open files",
        "dmesg" => "show kernel logs",
        "lsusb" => "show usb devices",
        "lspci" => "show pci devices",
        "arp" => "show arp table",
        "netstat" => "show active connections",
        "route" => "show routing table",
        "printenv" => "show environment variables",
        "which" => "find command \"<name>\"",
        "touch" => "create empty file \"<path>\"",
        "realpath" => "resolve full path of \"<path>\"",
        "cal" => "show calendar",
        "screencapture" => "take screenshot saving to \"<path>\"",
        "driverquery" => "show loaded modules",
        "systeminfo" => "get system info",
        "ver" => "show kernel version",
        "clear" | "cls" => "clear screen",
        _ => "",
    }
}

pub fn execute_omni_bridge(
    cmd: &str,
    args: &[String],
    cwd: &Path,
    _stdin: Box<dyn Read + Send>,
    mut stdout: Box<dyn Write + Send>,
    mut stderr: Box<dyn Write + Send>,
) -> i32 {
    let lower = cmd.to_ascii_lowercase();
    let hint = pure_english_hint(&lower);
    if !hint.is_empty() {
        let _ = writeln!(stderr, "[hsb tip] Pure English equivalent: {}", hint);
        let _ = stderr.flush();
    }

    let resolve_arg = |raw: &str| {
        let p = Path::new(raw);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        }
    };

    let code = match lower.as_str() {
        "lsblk" => emit_records(omni_terminal::show_block_devices(), &mut stdout, &mut stderr),
        "lsof" => emit_records(omni_terminal::show_open_files(None), &mut stdout, &mut stderr),
        "dmesg" => {
            let _ = writeln!(stdout, "{}", omni_terminal::show_kernel_logs());
            0
        }
        "lsusb" => emit_records(omni_terminal::show_usb_devices(), &mut stdout, &mut stderr),
        "lspci" => emit_records(omni_terminal::show_pci_devices(), &mut stdout, &mut stderr),
        "arp" => emit_records(omni_terminal::show_arp_table(), &mut stdout, &mut stderr),
        "netstat" => {
            emit_records(omni_terminal::show_active_connections(), &mut stdout, &mut stderr)
        }
        "route" => emit_records(omni_terminal::show_routing_table(), &mut stdout, &mut stderr),
        "printenv" => {
            if let Some(var) = args.first() {
                match std::env::var(var) {
                    Ok(v) => {
                        let _ = writeln!(stdout, "{}", v);
                        0
                    }
                    Err(_) => 1,
                }
            } else {
                let recs = omni_terminal::show_environment_variables();
                let _ = write!(stdout, "{}", format_records_table(&recs));
                0
            }
        }
        "which" => {
            let Some(name) = args.first() else {
                let _ = writeln!(stderr, "which: missing command name");
                return 1;
            };
            match omni_terminal::find_command(name) {
                Ok(p) => {
                    let _ = writeln!(stdout, "{}", p);
                    0
                }
                Err(e) => {
                    let _ = writeln!(stderr, "{}", e);
                    1
                }
            }
        }
        "touch" => {
            let Some(raw) = args.first() else {
                let _ = writeln!(stderr, "touch: missing file operand");
                return 1;
            };
            match omni_terminal::create_empty_file(&resolve_arg(raw)) {
                Ok(_) => 0,
                Err(e) => {
                    let _ = writeln!(stderr, "touch: {}", e);
                    1
                }
            }
        }
        "realpath" => {
            let Some(raw) = args.first() else {
                let _ = writeln!(stderr, "realpath: missing operand");
                return 1;
            };
            match omni_terminal::resolve_full_path(&resolve_arg(raw)) {
                Ok(p) => {
                    let _ = writeln!(stdout, "{}", p.display());
                    0
                }
                Err(e) => {
                    let _ = writeln!(stderr, "realpath: {}", e);
                    1
                }
            }
        }
        "cal" => {
            let _ = write!(stdout, "{}", omni_terminal::show_calendar());
            0
        }
        "screencapture" => {
            let raw = args.last().map(|s| s.as_str()).unwrap_or("screenshot.png");
            match omni_terminal::take_screenshot(&resolve_arg(raw)) {
                Ok(msg) => {
                    let _ = writeln!(stdout, "{}", msg);
                    0
                }
                Err(e) => {
                    let _ = writeln!(stderr, "screencapture: {}", e);
                    1
                }
            }
        }
        "driverquery" => {
            emit_records(omni_terminal::show_loaded_modules(), &mut stdout, &mut stderr)
        }
        "systeminfo" => emit_records(universal_os::get_system_info(), &mut stdout, &mut stderr),
        "ver" => {
            let _ = writeln!(stdout, "{}", crate::builders::all_commands::show_kernel_version());
            0
        }
        "clear" | "cls" => {
            let _ = write!(stdout, "\x1b[2J\x1b[H");
            0
        }
        _ => 1,
    };

    let _ = stdout.flush();
    code
}

fn emit_records(
    res: anyhow::Result<Vec<crate::engine::value::StreamRecord>>,
    stdout: &mut Box<dyn Write + Send>,
    stderr: &mut Box<dyn Write + Send>,
) -> i32 {
    match res {
        Ok(recs) => {
            let _ = write!(stdout, "{}", format_records_table(&recs));
            0
        }
        Err(e) => {
            let _ = writeln!(stderr, "hsb bridge error: {}", e);
            1
        }
    }
}
