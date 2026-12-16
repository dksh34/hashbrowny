//! Universal Port & Network Manager (`src/builders/network.rs`)
//!
//! - `list_open_ports`: Pure-Rust `/proc/net/{tcp,tcp6,udp}` + `/proc/<pid>/fd` inode
//!   resolution on Linux; `netstat -ano` on Windows; `lsof -i -P -n` on macOS.
//! - `stop_process_on_port`: Terminates processes owning a given TCP/UDP port.
//! - `fetch_bytes` / `fetch_json` / `download_file`: Native HTTP/1.1 (`TcpStream`),
//!   `file://`, and HTTPS (`curl` / PowerShell `Invoke-WebRequest`) client.

use crate::engine::value::{StreamRecord, Value};
use crate::os::{OsSignal, ProcessManager};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub fn list_open_ports() -> Result<Vec<StreamRecord>> {
    #[cfg(target_os = "linux")]
    {
        list_open_ports_linux()
    }
    #[cfg(target_os = "windows")]
    {
        list_open_ports_windows()
    }
    #[cfg(target_os = "macos")]
    {
        list_open_ports_macos()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
}

#[cfg(target_os = "linux")]
fn list_open_ports_linux() -> Result<Vec<StreamRecord>> {
    let inode_map = build_socket_inode_pid_map();
    let mut records = Vec::new();
    let sources = [
        ("tcp", "/proc/net/tcp", true, false),
        ("tcp6", "/proc/net/tcp6", true, true),
        ("udp", "/proc/net/udp", false, false),
        ("udp6", "/proc/net/udp6", false, true),
    ];

    for (proto, proc_file, is_tcp, is_v6) in sources {
        let Ok(content) = fs::read_to_string(proc_file) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            let st = cols[3];
            // TCP listening = "0A"; UDP bound = "07"
            if (is_tcp && st != "0A") || (!is_tcp && st != "07") {
                continue;
            }
            let Some((addr_str, port)) = parse_proc_net_addr(cols[1], is_v6) else {
                continue;
            };
            let inode = cols[9];
            let (pid, proc_name) = inode_map
                .get(inode)
                .cloned()
                .unwrap_or((0, "unknown".to_string()));

            let mut rec = StreamRecord::new();
            rec.insert("protocol".to_string(), Value::String(proto.to_string()));
            rec.insert("address".to_string(), Value::String(addr_str));
            rec.insert("port".to_string(), Value::Int(port as i64));
            rec.insert("pid".to_string(), Value::Int(pid as i64));
            rec.insert("process".to_string(), Value::String(proc_name));
            records.push(rec);
        }
    }

    records.sort_by_key(|r| r.get("port").and_then(|v| v.as_int().ok()).unwrap_or(0));
    Ok(records)
}

#[cfg(target_os = "linux")]
fn parse_proc_net_addr(hex_addr_port: &str, is_v6: bool) -> Option<(String, u16)> {
    let (addr_hex, port_hex) = hex_addr_port.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    if !is_v6 && addr_hex.len() == 8 {
        let raw = u32::from_str_radix(addr_hex, 16).ok()?;
        let bytes = raw.to_ne_bytes();
        let formatted = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]).to_string();
        return Some((formatted, port));
    }
    if is_v6 && addr_hex.len() == 32 {
        let mut bytes = [0u8; 16];
        for i in 0..4 {
            let word = u32::from_str_radix(&addr_hex[i * 8..(i + 1) * 8], 16).ok()?;
            let wb = word.to_ne_bytes();
            bytes[i * 4..i * 4 + 4].copy_from_slice(&wb);
        }
        let ip = Ipv6Addr::from(bytes);
        return Some((ip.to_string(), port));
    }
    Some((addr_hex.to_string(), port))
}

#[cfg(target_os = "linux")]
fn build_socket_inode_pid_map() -> HashMap<String, (u32, String)> {
    let mut map = HashMap::new();
    let Ok(proc_entries) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in proc_entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let proc_dir = entry.path();
        let name = fs::read_to_string(proc_dir.join("comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        let Ok(fds) = fs::read_dir(proc_dir.join("fd")) else {
            continue;
        };
        for fd_entry in fds.flatten() {
            let Ok(link) = fs::read_link(fd_entry.path()) else {
                continue;
            };
            let s = link.to_string_lossy();
            if let Some(inode) = s.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']')) {
                map.insert(inode.to_string(), (pid, name.clone()));
            }
        }
    }
    map
}

#[cfg(target_os = "windows")]
fn list_open_ports_windows() -> Result<Vec<StreamRecord>> {
    let out = Command::new("netstat")
        .args(["-ano"])
        .output()
        .context("Failed to execute netstat -ano")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut records = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 4 && (cols[0] == "TCP" || cols[0] == "UDP") {
            let is_listening = (cols[0] == "TCP" && cols.get(3) == Some(&"LISTENING"))
                || cols[0] == "UDP";
            if !is_listening {
                continue;
            }
            if let Some((addr, port_str)) = cols[1].rsplit_once(':') {
                if let Ok(port) = port_str.parse::<i64>() {
                    let pid = cols.last().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                    let mut rec = StreamRecord::new();
                    rec.insert("protocol".to_string(), Value::String(cols[0].to_ascii_lowercase()));
                    rec.insert("address".to_string(), Value::String(addr.to_string()));
                    rec.insert("port".to_string(), Value::Int(port));
                    rec.insert("pid".to_string(), Value::Int(pid));
                    rec.insert("process".to_string(), Value::String(format!("pid:{}", pid)));
                    records.push(rec);
                }
            }
        }
    }
    Ok(records)
}

#[cfg(target_os = "macos")]
fn list_open_ports_macos() -> Result<Vec<StreamRecord>> {
    let out = Command::new("lsof")
        .args(["-i", "-P", "-n"])
        .output()
        .context("Failed to execute lsof")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut records = Vec::new();
    for line in text.lines().skip(1) {
        if !line.contains("(LISTEN)") && !line.contains("UDP") {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 9 {
            let proc_name = cols[0];
            let pid = cols[1].parse::<i64>().unwrap_or(0);
            let proto = cols[7].to_ascii_lowercase();
            if let Some((addr, port_str)) = cols[8].rsplit_once(':') {
                if let Ok(port) = port_str.parse::<i64>() {
                    let mut rec = StreamRecord::new();
                    rec.insert("protocol".to_string(), Value::String(proto));
                    rec.insert("address".to_string(), Value::String(addr.to_string()));
                    rec.insert("port".to_string(), Value::Int(port));
                    rec.insert("pid".to_string(), Value::Int(pid));
                    rec.insert("process".to_string(), Value::String(proc_name.to_string()));
                    records.push(rec);
                }
            }
        }
    }
    Ok(records)
}

// Keep unused imports clean on non-Linux targets
#[cfg(not(target_os = "linux"))]
fn _keep_net_types() {
    let _ = (Ipv4Addr::LOCALHOST, Ipv6Addr::LOCALHOST, HashMap::<String, u32>::new());
}

pub fn stop_process_on_port(port: u16, pm: &dyn ProcessManager) -> Result<Vec<u32>> {
    let ports = list_open_ports()?;
    let mut killed = Vec::new();
    for rec in ports {
        let p = rec.get("port").and_then(|v| v.as_int().ok()).unwrap_or(0);
        let pid = rec.get("pid").and_then(|v| v.as_int().ok()).unwrap_or(0) as u32;
        if p == port as i64 && pid > 0 && !killed.contains(&pid) {
            pm.send_signal(pid, false, OsSignal::Terminate)?;
            killed.push(pid);
        }
    }
    if killed.is_empty() {
        bail!("No active process found listening on port {}", port);
    }
    Ok(killed)
}

pub fn fetch_bytes(url: &str) -> Result<Vec<u8>> {
    if let Some(local_path) = url.strip_prefix("file://") {
        return fs::read(local_path)
            .with_context(|| format!("Failed to read file URL '{}'", url));
    }

    if let Some(rest) = url.strip_prefix("http://") {
        return fetch_http_plain(rest);
    }

    if url.starts_with("https://") {
        if cfg!(windows) {
            let out = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!("(Invoke-WebRequest -UseBasicParsing -Uri '{}').Content", url),
                ])
                .output()
                .context("Failed to fetch HTTPS URL via PowerShell")?;
            if !out.status.success() {
                bail!("HTTPS fetch failed: {}", String::from_utf8_lossy(&out.stderr));
            }
            return Ok(out.stdout);
        }
        let out = Command::new("curl")
            .args(["-fsSL", url])
            .output()
            .context("Failed to execute curl for HTTPS fetch")?;
        if !out.status.success() {
            bail!(
                "curl failed for '{}': {}",
                url,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        return Ok(out.stdout);
    }

    bail!("Unsupported URL scheme in '{}'", url)
}

fn fetch_http_plain(host_and_path: &str) -> Result<Vec<u8>> {
    let (host_port, path) = match host_and_path.split_once('/') {
        Some((hp, p)) => (hp, format!("/{}", p)),
        None => (host_and_path, "/".to_string()),
    };
    let connect_addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:80", host_port)
    };

    let mut stream = TcpStream::connect(&connect_addr)
        .with_context(|| format!("Failed to connect to '{}'", connect_addr))?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: hashbrowny-hsb/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        path, host_port
    );
    stream.write_all(req.as_bytes())?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;

    let split_pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("Malformed HTTP response from '{}'", connect_addr))?;

    let headers = String::from_utf8_lossy(&raw[..split_pos]);
    let status_line = headers.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(200);
    if status_code >= 400 {
        bail!("HTTP error {} from '{}'", status_code, connect_addr);
    }

    let body = &raw[split_pos + 4..];
    if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        return decode_chunked_body(body);
    }
    Ok(body.to_vec())
}

fn decode_chunked_body(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = std::str::from_utf8(&data[..pos])?.trim();
        let size_hex = size_line.split(';').next().unwrap_or("0").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16).unwrap_or(0);
        data = &data[pos + 2..];
        if chunk_len == 0 || data.len() < chunk_len {
            break;
        }
        out.extend_from_slice(&data[..chunk_len]);
        data = if data.len() >= chunk_len + 2 {
            &data[chunk_len + 2..]
        } else {
            &[]
        };
    }
    Ok(out)
}

pub fn fetch_json(url: &str) -> Result<Value> {
    let bytes = fetch_bytes(url)?;
    let parsed: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("Response from '{}' is not valid JSON", url))?;
    Ok(Value::from_json(&parsed))
}

pub fn download_file(url: &str, dest: &Path) -> Result<u64> {
    let bytes = fetch_bytes(url)?;
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(dest, &bytes)
        .with_context(|| format!("Failed to save download to '{}'", dest.display()))?;
    Ok(bytes.len() as u64)
}
