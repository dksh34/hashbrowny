//! Universal Terminal Omni-Command Encyclopedia (`src/builders/omni_terminal.rs`)
//!
//! Cross-platform pure-English equivalents of everyday Linux, Windows, and macOS
//! hardware, kernel, network, filesystem, process, calendar, and desktop utilities,
//! returning structured `StreamRecord` tables where tabular.

use crate::builders::all_commands::show_kernel_version;
use crate::engine::value::{StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use rand::rngs::OsRng;
use rand::RngCore;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

// ============================================================================
// 1. Hardware, Kernel & Devices
// ============================================================================

pub fn show_block_devices() -> Result<Vec<StreamRecord>> {
    if cfg!(target_os = "linux") {
        if let Ok(out) = Command::new("lsblk")
            .args(["-J", "-o", "NAME,SIZE,TYPE,MOUNTPOINT"])
            .output()
        {
            if out.status.success() {
                if let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    if let Some(arr) = doc.get("blockdevices").and_then(|v| v.as_array()) {
                        let mut rows = Vec::new();
                        flatten_lsblk(arr, &mut rows);
                        return Ok(rows);
                    }
                }
            }
        }
        // Pure-Rust fallback from `/sys/block`
        if let Ok(entries) = fs::read_dir("/sys/block") {
            let mut rows = Vec::new();
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let sectors: u64 = fs::read_to_string(e.path().join("size"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .unwrap_or(0);
                let mut rec = StreamRecord::new();
                rec.insert("name".to_string(), Value::String(name));
                rec.insert("size_mb".to_string(), Value::Int(((sectors * 512) / (1024 * 1024)) as i64));
                rec.insert("type".to_string(), Value::String("disk".to_string()));
                rec.insert("mountpoint".to_string(), Value::String(String::new()));
                rows.push(rec);
            }
            return Ok(rows);
        }
    } else if cfg!(windows) {
        if let Ok(out) = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "Get-Disk | Select-Object FriendlyName,Size,PartitionStyle | ConvertTo-Json -Compress",
            ])
            .output()
        {
            if let Some(recs) =
                crate::engine::value::parse_records_from_json_str(&String::from_utf8_lossy(&out.stdout))
            {
                return Ok(recs);
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("diskutil").arg("list").output() {
            let txt = String::from_utf8_lossy(&out.stdout);
            let mut rows = Vec::new();
            for line in txt.lines().filter(|l| l.starts_with("/dev/")) {
                let mut rec = StreamRecord::new();
                rec.insert("name".to_string(), Value::String(line.trim().to_string()));
                rows.push(rec);
            }
            return Ok(rows);
        }
    }
    Ok(Vec::new())
}

fn flatten_lsblk(arr: &[serde_json::Value], out: &mut Vec<StreamRecord>) {
    for item in arr {
        let mut rec = StreamRecord::new();
        let str_field = |k: &str| {
            item.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        rec.insert("name".to_string(), Value::String(str_field("name")));
        rec.insert("size".to_string(), Value::String(str_field("size")));
        rec.insert("type".to_string(), Value::String(str_field("type")));
        rec.insert("mountpoint".to_string(), Value::String(str_field("mountpoint")));
        out.push(rec);
        if let Some(children) = item.get("children").and_then(|v| v.as_array()) {
            flatten_lsblk(children, out);
        }
    }
}

pub fn show_usb_devices() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if cfg!(target_os = "linux") {
        if let Ok(out) = Command::new("lsusb").output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let mut rec = StreamRecord::new();
                    rec.insert("device".to_string(), Value::String(line.trim().to_string()));
                    rows.push(rec);
                }
                return Ok(rows);
            }
        }
        if let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") {
            for e in entries.flatten() {
                let product = fs::read_to_string(e.path().join("product")).unwrap_or_default();
                let vendor = fs::read_to_string(e.path().join("idVendor")).unwrap_or_default();
                if !product.trim().is_empty() || !vendor.trim().is_empty() {
                    let mut rec = StreamRecord::new();
                    rec.insert(
                        "bus_id".to_string(),
                        Value::String(e.file_name().to_string_lossy().into_owned()),
                    );
                    rec.insert("vendor".to_string(), Value::String(vendor.trim().to_string()));
                    rec.insert(
                        "product".to_string(),
                        Value::String(product.trim().to_string()),
                    );
                    rows.push(rec);
                }
            }
        }
    } else if cfg!(windows) {
        if let Ok(out) = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", "Get-PnpDevice -Class USB | Select-Object Status,FriendlyName | ConvertTo-Json -Compress"])
            .output()
        {
            if let Some(recs) =
                crate::engine::value::parse_records_from_json_str(&String::from_utf8_lossy(&out.stdout))
            {
                return Ok(recs);
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("system_profiler").arg("SPUSBDataType").output() {
            for line in String::from_utf8_lossy(&out.stdout).lines().take(60) {
                if !line.trim().is_empty() {
                    let mut rec = StreamRecord::new();
                    rec.insert("device".to_string(), Value::String(line.trim().to_string()));
                    rows.push(rec);
                }
            }
        }
    }
    Ok(rows)
}

pub fn show_pci_devices() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if cfg!(target_os = "linux") {
        if let Ok(out) = Command::new("lspci").output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let (slot, desc) = line.split_once(' ').unwrap_or((line, ""));
                    let mut rec = StreamRecord::new();
                    rec.insert("slot".to_string(), Value::String(slot.to_string()));
                    rec.insert("description".to_string(), Value::String(desc.trim().to_string()));
                    rows.push(rec);
                }
                return Ok(rows);
            }
        }
        if let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") {
            for e in entries.flatten() {
                let vendor = fs::read_to_string(e.path().join("vendor")).unwrap_or_default();
                let device = fs::read_to_string(e.path().join("device")).unwrap_or_default();
                let mut rec = StreamRecord::new();
                rec.insert(
                    "slot".to_string(),
                    Value::String(e.file_name().to_string_lossy().into_owned()),
                );
                rec.insert("vendor".to_string(), Value::String(vendor.trim().to_string()));
                rec.insert("device".to_string(), Value::String(device.trim().to_string()));
                rows.push(rec);
            }
        }
    } else if cfg!(windows) {
        if let Ok(out) = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", "Get-PnpDevice -PresentOnly | Select-Object -First 40 Class,FriendlyName | ConvertTo-Json -Compress"])
            .output()
        {
            if let Some(recs) =
                crate::engine::value::parse_records_from_json_str(&String::from_utf8_lossy(&out.stdout))
            {
                return Ok(recs);
            }
        }
    }
    Ok(rows)
}

pub fn show_kernel_logs() -> String {
    if cfg!(target_os = "linux") {
        if let Ok(out) = Command::new("dmesg").output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                let lines: Vec<&str> = txt.lines().collect();
                let start = lines.len().saturating_sub(40);
                return lines[start..].join("\n");
            }
        }
        return format!("{} (dmesg requires elevated permissions or readable ring buffer)", show_kernel_version());
    }
    if cfg!(windows) {
        if let Ok(out) = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", "Get-WinEvent -LogName System -MaxEvents 20 | Format-Table -AutoSize | Out-String"])
            .output()
        {
            return String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
    }
    if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("log")
            .args(["show", "--predicate", "process == \"kernel\"", "--last", "5m"])
            .output()
        {
            return String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
    }
    show_kernel_version()
}

pub fn show_loaded_modules() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if let Ok(raw) = fs::read_to_string("/proc/modules") {
        for line in raw.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                let mut rec = StreamRecord::new();
                rec.insert("module".to_string(), Value::String(parts[0].to_string()));
                rec.insert(
                    "size_bytes".to_string(),
                    Value::Int(parts[1].parse::<i64>().unwrap_or(0)),
                );
                rec.insert(
                    "instances".to_string(),
                    Value::Int(parts[2].parse::<i64>().unwrap_or(0)),
                );
                rows.push(rec);
            }
        }
        return Ok(rows);
    }
    if cfg!(windows) {
        if let Ok(out) = Command::new("driverquery").args(["/FO", "CSV"]).output() {
            for line in String::from_utf8_lossy(&out.stdout).lines().skip(1).take(60) {
                let cols: Vec<&str> = line.split(',').collect();
                if cols.len() >= 2 {
                    let mut rec = StreamRecord::new();
                    rec.insert(
                        "module".to_string(),
                        Value::String(cols[0].trim_matches('"').to_string()),
                    );
                    rec.insert(
                        "display_name".to_string(),
                        Value::String(cols[1].trim_matches('"').to_string()),
                    );
                    rows.push(rec);
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("kextstat").output() {
            for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 6 {
                    let mut rec = StreamRecord::new();
                    rec.insert("module".to_string(), Value::String(cols[5].to_string()));
                    rows.push(rec);
                }
            }
        }
    }
    Ok(rows)
}

pub fn show_battery_status() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with("BAT") {
                continue;
            }
            let cap = fs::read_to_string(e.path().join("capacity"))
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(100);
            let status = fs::read_to_string(e.path().join("status"))
                .unwrap_or_else(|_| "Unknown".to_string());
            let mut rec = StreamRecord::new();
            rec.insert("battery".to_string(), Value::String(name));
            rec.insert("percent".to_string(), Value::Int(cap));
            rec.insert("status".to_string(), Value::String(status.trim().to_string()));
            rows.push(rec);
        }
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    if cfg!(windows) {
        if let Ok(out) = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Battery | Select-Object Name,EstimatedChargeRemaining,BatteryStatus | ConvertTo-Json -Compress"])
            .output()
        {
            if let Some(recs) =
                crate::engine::value::parse_records_from_json_str(&String::from_utf8_lossy(&out.stdout))
            {
                if !recs.is_empty() {
                    return Ok(recs);
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("pmset").args(["-g", "batt"]).output() {
            let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let mut rec = StreamRecord::new();
            rec.insert("battery".to_string(), Value::String("InternalBattery".to_string()));
            rec.insert("status".to_string(), Value::String(txt));
            rows.push(rec);
            return Ok(rows);
        }
    }

    let mut rec = StreamRecord::new();
    rec.insert("battery".to_string(), Value::String("AC".to_string()));
    rec.insert("percent".to_string(), Value::Int(100));
    rec.insert("status".to_string(), Value::String("AC Power / No Battery Detected".to_string()));
    rows.push(rec);
    Ok(rows)
}

// ============================================================================
// 2. Network Tables & DNS
// ============================================================================

pub fn show_routing_table() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if let Ok(raw) = fs::read_to_string("/proc/net/route") {
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 8 {
                let mut rec = StreamRecord::new();
                rec.insert("interface".to_string(), Value::String(cols[0].to_string()));
                rec.insert("destination".to_string(), Value::String(decode_hex_ipv4_le(cols[1])));
                rec.insert("gateway".to_string(), Value::String(decode_hex_ipv4_le(cols[2])));
                rec.insert("netmask".to_string(), Value::String(decode_hex_ipv4_le(cols[7])));
                rec.insert(
                    "metric".to_string(),
                    Value::Int(cols[6].parse::<i64>().unwrap_or(0)),
                );
                rows.push(rec);
            }
        }
        return Ok(rows);
    }
    if cfg!(windows) {
        if let Ok(out) = Command::new("route").arg("print").output() {
            for line in String::from_utf8_lossy(&out.stdout).lines().take(50) {
                if !line.trim().is_empty() {
                    let mut rec = StreamRecord::new();
                    rec.insert("route".to_string(), Value::String(line.trim().to_string()));
                    rows.push(rec);
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("netstat").arg("-rn").output() {
            for line in String::from_utf8_lossy(&out.stdout).lines().skip(3) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 4 {
                    let mut rec = StreamRecord::new();
                    rec.insert("destination".to_string(), Value::String(cols[0].to_string()));
                    rec.insert("gateway".to_string(), Value::String(cols[1].to_string()));
                    rec.insert("interface".to_string(), Value::String(cols[3].to_string()));
                    rows.push(rec);
                }
            }
        }
    }
    Ok(rows)
}

fn decode_hex_ipv4_le(hex_str: &str) -> String {
    if hex_str.len() != 8 {
        return hex_str.to_string();
    }
    if let Ok(val) = u32::from_str_radix(hex_str, 16) {
        let bytes = val.to_le_bytes();
        format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3])
    } else {
        hex_str.to_string()
    }
}

pub fn show_arp_table() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if let Ok(raw) = fs::read_to_string("/proc/net/arp") {
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 6 {
                let mut rec = StreamRecord::new();
                rec.insert("ip".to_string(), Value::String(cols[0].to_string()));
                rec.insert("mac".to_string(), Value::String(cols[3].to_string()));
                rec.insert("interface".to_string(), Value::String(cols[5].to_string()));
                rows.push(rec);
            }
        }
        return Ok(rows);
    }
    if let Ok(out) = Command::new("arp").arg("-a").output() {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let t = line.trim();
            if !t.is_empty() {
                let mut rec = StreamRecord::new();
                rec.insert("entry".to_string(), Value::String(t.to_string()));
                rows.push(rec);
            }
        }
    }
    Ok(rows)
}

pub fn show_active_connections() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    if let Ok(raw) = fs::read_to_string("/proc/net/tcp") {
        parse_proc_net_table(&raw, "tcp", &mut rows);
        if let Ok(udp_raw) = fs::read_to_string("/proc/net/udp") {
            parse_proc_net_table(&udp_raw, "udp", &mut rows);
        }
        return Ok(rows);
    }
    let cmd = if cfg!(windows) { ("netstat", &["-ano"][..]) } else { ("netstat", &["-an"][..]) };
    if let Ok(out) = Command::new(cmd.0).args(cmd.1).output() {
        for line in String::from_utf8_lossy(&out.stdout).lines().skip(2).take(100) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 4 {
                let mut rec = StreamRecord::new();
                rec.insert("protocol".to_string(), Value::String(cols[0].to_string()));
                rec.insert("local_addr".to_string(), Value::String(cols[1].to_string()));
                rec.insert("remote_addr".to_string(), Value::String(cols[2].to_string()));
                rec.insert("state".to_string(), Value::String(cols[3].to_string()));
                rows.push(rec);
            }
        }
    }
    Ok(rows)
}

fn parse_proc_net_table(raw: &str, proto: &str, out: &mut Vec<StreamRecord>) {
    for line in raw.lines().skip(1).take(120) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 4 {
            let mut rec = StreamRecord::new();
            rec.insert("protocol".to_string(), Value::String(proto.to_string()));
            rec.insert(
                "local_addr".to_string(),
                Value::String(decode_proc_socket(cols[1])),
            );
            rec.insert(
                "remote_addr".to_string(),
                Value::String(decode_proc_socket(cols[2])),
            );
            let st = match cols[3] {
                "01" => "ESTABLISHED",
                "0A" => "LISTEN",
                "06" => "TIME_WAIT",
                "07" => "CLOSE",
                other => other,
            };
            rec.insert("state".to_string(), Value::String(st.to_string()));
            out.push(rec);
        }
    }
}

fn decode_proc_socket(hex_sock: &str) -> String {
    if let Some((ip_hex, port_hex)) = hex_sock.split_once(':') {
        let ip = decode_hex_ipv4_le(ip_hex);
        let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
        format!("{}:{}", ip, port)
    } else {
        hex_sock.to_string()
    }
}

pub fn flush_dns_cache() -> Result<String> {
    if cfg!(windows) {
        let out = Command::new("ipconfig").arg("/flushdns").output()?;
        if out.status.success() {
            return Ok("Flushed Windows DNS resolver cache".to_string());
        }
    } else if cfg!(target_os = "macos") {
        let _ = Command::new("dscacheutil").arg("-flushcache").output();
        let _ = Command::new("killall").args(["-HUP", "mDNSResponder"]).output();
        return Ok("Flushed macOS DNS resolver cache".to_string());
    } else if let Ok(out) = Command::new("resolvectl").arg("flush-caches").output() {
        if out.status.success() {
            return Ok("Flushed systemd-resolved DNS cache".to_string());
        }
    }
    Ok("Requested OS DNS cache flush".to_string())
}

pub fn show_wifi_password(ssid: &str) -> Result<String> {
    if cfg!(windows) {
        let out = Command::new("netsh")
            .args(["wlan", "show", "profile", &format!("name={}", ssid), "key=clear"])
            .output()?;
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    if cfg!(target_os = "macos") {
        let out = Command::new("security")
            .args(["find-generic-password", "-wa", ssid])
            .output()?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
        bail!("Failed to read keychain password for SSID '{}'", ssid);
    }
    let out = Command::new("nmcli")
        .args(["-s", "-g", "802-11-wireless-security.psk", "connection", "show", ssid])
        .output()
        .context("Failed to execute nmcli")?;
    if !out.status.success() {
        bail!(
            "Failed to query Wi-Fi password for '{}': {}",
            ssid,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

// ============================================================================
// 3. Files, Processes & Environment
// ============================================================================

pub fn create_empty_file(path: &Path) -> Result<PathBuf> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    OpenOptions::new().create(true).write(true).open(path)?;
    Ok(path.to_path_buf())
}

pub fn create_temp_file() -> Result<PathBuf> {
    let suffix = OsRng.next_u64();
    let p = std::env::temp_dir().join(format!("hsb-tmp-{:016x}", suffix));
    OpenOptions::new().create_new(true).write(true).open(&p)?;
    Ok(p)
}

pub fn create_temp_folder() -> Result<PathBuf> {
    let suffix = OsRng.next_u64();
    let p = std::env::temp_dir().join(format!("hsb-dir-{:016x}", suffix));
    fs::create_dir_all(&p)?;
    Ok(p)
}

pub fn resolve_full_path(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).with_context(|| format!("Cannot resolve path '{}'", path.display()))
}

pub fn show_file_type(path: &Path) -> Result<Vec<StreamRecord>> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("Cannot inspect '{}'", path.display()))?;
    let (kind, mime) = if meta.file_type().is_symlink() {
        ("symbolic link", "inode/symlink")
    } else if meta.is_dir() {
        ("directory", "inode/directory")
    } else {
        let mut f = fs::File::open(path)?;
        let mut header = [0u8; 512];
        let n = f.read(&mut header)?;
        let slice = &header[..n];
        classify_magic_bytes(slice, path)
    };

    let mut rec = StreamRecord::new();
    rec.insert("path".to_string(), Value::String(path.display().to_string()));
    rec.insert("type".to_string(), Value::String(kind.to_string()));
    rec.insert("mime".to_string(), Value::String(mime.to_string()));
    rec.insert("size_bytes".to_string(), Value::Int(meta.len() as i64));
    Ok(vec![rec])
}

fn classify_magic_bytes(bytes: &[u8], path: &Path) -> (&'static str, &'static str) {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("PNG image data", "image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("JPEG image data", "image/jpeg")
    } else if bytes.starts_with(b"%PDF-") {
        ("PDF document", "application/pdf")
    } else if bytes.starts_with(b"PK\x03\x04") {
        ("ZIP archive", "application/zip")
    } else if bytes.starts_with(&[0x1F, 0x8B]) {
        ("gzip compressed data", "application/gzip")
    } else if bytes.starts_with(b"\x7FELF") {
        ("ELF executable/object", "application/x-elf")
    } else if bytes.starts_with(b"\x00asm") {
        ("WebAssembly binary module", "application/wasm")
    } else if bytes.starts_with(b"MZ") {
        ("PE/DOS executable", "application/vnd.microsoft.portable-executable")
    } else if bytes.contains(&0) {
        ("binary data", "application/octet-stream")
    } else {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "json" => ("JSON text", "application/json"),
            "svg" => ("SVG scalable vector graphic", "image/svg+xml"),
            "html" | "htm" => ("HTML document", "text/html"),
            "rs" => ("Rust source text", "text/x-rust"),
            "hsb" => ("Hashbrowny script", "text/x-hashbrowny"),
            "sh" => ("Shell script text", "text/x-shellscript"),
            _ => ("UTF-8 / ASCII text", "text/plain"),
        }
    }
}

pub fn show_open_files(pid: Option<u32>) -> Result<Vec<StreamRecord>> {
    let target_pid = pid.unwrap_or_else(std::process::id);
    let fd_dir = PathBuf::from(format!("/proc/{}/fd", target_pid));
    if fd_dir.is_dir() {
        let mut rows = Vec::new();
        for e in fs::read_dir(&fd_dir)?.flatten() {
            let fd = e.file_name().to_string_lossy().into_owned();
            let target = fs::read_link(e.path())
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let mut rec = StreamRecord::new();
            rec.insert("pid".to_string(), Value::Int(target_pid as i64));
            rec.insert("fd".to_string(), Value::String(fd));
            rec.insert("target".to_string(), Value::String(target));
            rows.push(rec);
        }
        return Ok(rows);
    }

    if let Ok(out) = Command::new("lsof").args(["-p", &target_pid.to_string()]).output() {
        let mut rows = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines().skip(1).take(100) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 9 {
                let mut rec = StreamRecord::new();
                rec.insert("command".to_string(), Value::String(cols[0].to_string()));
                rec.insert("pid".to_string(), Value::String(cols[1].to_string()));
                rec.insert("fd".to_string(), Value::String(cols[3].to_string()));
                rec.insert("target".to_string(), Value::String(cols[8..].join(" ")));
                rows.push(rec);
            }
        }
        return Ok(rows);
    }
    Ok(Vec::new())
}

pub fn show_environment_variables() -> Vec<StreamRecord> {
    let mut pairs: Vec<(String, String)> = std::env::vars().collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
        .into_iter()
        .map(|(k, v)| {
            let mut rec = StreamRecord::new();
            rec.insert("name".to_string(), Value::String(k));
            rec.insert("value".to_string(), Value::String(v));
            rec
        })
        .collect()
}

pub fn find_command(name: &str) -> Result<String> {
    let path_var = std::env::var_os("PATH").ok_or_else(|| anyhow!("PATH is not set"))?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Ok(cand.display().to_string());
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let wc = dir.join(format!("{}.{}", name, ext));
                if wc.is_file() {
                    return Ok(wc.display().to_string());
                }
            }
        }
    }
    bail!("Command '{}' not found in PATH", name)
}

pub fn show_installed_apps() -> Result<Vec<StreamRecord>> {
    let mut rows = Vec::new();
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[("winget", &["list"])]
    } else if cfg!(target_os = "macos") {
        &[("brew", &["list", "--versions"])]
    } else {
        &[
            ("dpkg-query", &["-W", "-f=${Package}\t${Version}\n"]),
            ("rpm", &["-qa", "--qf", "%{NAME}\t%{VERSION}\n"]),
            ("pacman", &["-Q"]),
        ]
    };
    for (bin, args) in candidates {
        if let Ok(out) = Command::new(bin).args(*args).output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines().take(200) {
                    let mut parts = line.split_whitespace();
                    let name = parts.next().unwrap_or("");
                    let ver = parts.next().unwrap_or("");
                    if !name.is_empty() {
                        let mut rec = StreamRecord::new();
                        rec.insert("app".to_string(), Value::String(name.to_string()));
                        rec.insert("version".to_string(), Value::String(ver.to_string()));
                        rec.insert("source".to_string(), Value::String((*bin).to_string()));
                        rows.push(rec);
                    }
                }
                return Ok(rows);
            }
        }
    }
    Ok(rows)
}

pub fn show_calendar() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (year, month, today) = civil_from_days(days);
    render_month_calendar(year, month, Some(today))
}

pub fn show_date_time() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    let hh = rem / 3_600;
    let mm = (rem % 3_600) / 60;
    let ss = rem % 60;
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC", y, m, d, hh, mm, ss)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn render_month_calendar(year: i64, month: u32, highlight_day: Option<u32>) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December",
    ];
    let dim = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    };
    let first_days = days_from_civil(year, month, 1);
    // 1970-01-01 was Thursday (4 -> 0=Sun..6=Sat)
    let first_wd = ((first_days + 4).rem_euclid(7)) as usize;

    let mut out = format!("     {} {}\nSu Mo Tu We Th Fr Sa\n", MONTHS[(month - 1) as usize], year);
    for _ in 0..first_wd {
        out.push_str("   ");
    }
    let mut wd = first_wd;
    for day in 1..=dim {
        if Some(day) == highlight_day {
            out.push_str(&format!("[{:>1}]", day).chars().take(3).collect::<String>());
        } else {
            out.push_str(&format!("{:>2} ", day));
        }
        wd += 1;
        if wd == 7 {
            out.push('\n');
            wd = 0;
        }
    }
    if wd != 0 {
        out.push('\n');
    }
    out
}

// ============================================================================
// 4. System Actions
// ============================================================================

pub fn take_screenshot(path: &Path) -> Result<String> {
    if std::env::var("HSB_DRY_SYSTEM_ACTION").as_deref() == Ok("1") {
        return Ok(format!("[dry] Captured screenshot to '{}'", path.display()));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if cfg!(target_os = "macos") {
        let out = Command::new("screencapture").arg(path).output()?;
        if out.status.success() {
            return Ok(format!("Saved screenshot to '{}'", path.display()));
        }
    } else if cfg!(windows) {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
             $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
             $bmp=New-Object System.Drawing.Bitmap $b.Width,$b.Height; \
             $g=[System.Drawing.Graphics]::FromImage($bmp); \
             $g.CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); \
             $bmp.Save('{}')",
            path.display().to_string().replace('\'', "''")
        );
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &ps])
            .output()?;
        if out.status.success() {
            return Ok(format!("Saved screenshot to '{}'", path.display()));
        }
    } else {
        for (bin, args) in [
            ("grim", vec![path.display().to_string()]),
            ("gnome-screenshot", vec!["-f".to_string(), path.display().to_string()]),
            ("scrot", vec![path.display().to_string()]),
            ("import", vec!["-window".to_string(), "root".to_string(), path.display().to_string()]),
        ] {
            if let Ok(out) = Command::new(bin).args(&args).output() {
                if out.status.success() {
                    return Ok(format!("Saved screenshot to '{}'", path.display()));
                }
            }
        }
    }
    bail!("No supported screenshot tool found on this display session")
}

pub fn lock_screen() -> Result<String> {
    if std::env::var("HSB_DRY_SYSTEM_ACTION").as_deref() == Ok("1") {
        return Ok("[dry] Locked screen".to_string());
    }
    if cfg!(target_os = "macos") {
        let _ = Command::new("pmset").arg("displaysleepnow").output()?;
        return Ok("Locked macOS screen".to_string());
    }
    if cfg!(windows) {
        let _ = Command::new("rundll32.exe")
            .args(["user32.dll,LockWorkStation"])
            .output()?;
        return Ok("Locked Windows workstation".to_string());
    }
    let out = Command::new("loginctl").arg("lock-session").output()?;
    if !out.status.success() {
        bail!(
            "Failed to lock screen: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok("Locked session screen".to_string())
}
