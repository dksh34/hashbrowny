//! Complete Pure-English Power-User Suite (`src/builders/power_suite.rs`)
//!
//! Benchmarks, multi-threaded HTTP load tests, pure-Rust Base64/Hex/URL encoding,
//! UUID v4 generation, UTC timestamps, durations/storage/temperature conversions,
//! LAN/WAN IP inspection, Wake-on-LAN magic packets, directory bookmarks, and quick notes.

use crate::engine::value::{StreamRecord, Value};
use crate::engine::Engine;
use anyhow::{anyhow, bail, Context, Result};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn benchmark_command(
    engine: &mut Engine,
    cmd: &str,
    repeat: usize,
) -> Result<Vec<StreamRecord>> {
    let runs = repeat.clamp(1, 500);
    let mut times_ms = Vec::with_capacity(runs);
    let mut success_count = 0usize;

    for _ in 0..runs {
        if engine.is_cancelled() {
            break;
        }
        let mut sub = engine.clone_for_subshell();
        sub.output_override = Some(Arc::new(Mutex::new(Box::new(std::io::sink()))));
        let start = Instant::now();
        let ok = match sub.eval_source(cmd) {
            Ok(code) => code == 0,
            Err(_) => false,
        };
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        times_ms.push(elapsed_ms);
        if ok {
            success_count += 1;
        }
    }

    if times_ms.is_empty() {
        bail!("Benchmark cancelled before any run completed");
    }

    let min_ms = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let max_ms = times_ms.iter().copied().fold(0.0f64, f64::max);
    let avg_ms = times_ms.iter().sum::<f64>() / (times_ms.len() as f64);

    let mut rec = StreamRecord::new();
    rec.insert("runs".to_string(), Value::Int(times_ms.len() as i64));
    rec.insert("min_ms".to_string(), Value::Float(round2(min_ms)));
    rec.insert("avg_ms".to_string(), Value::Float(round2(avg_ms)));
    rec.insert("max_ms".to_string(), Value::Float(round2(max_ms)));
    rec.insert(
        "success_count".to_string(),
        Value::Int(success_count as i64),
    );
    Ok(vec![rec])
}

pub fn load_test_url(url: &str, requests: usize, concurrency: usize) -> Result<Vec<StreamRecord>> {
    let total = requests.clamp(1, 10_000);
    let workers = concurrency.clamp(1, 64).min(total);

    let next_idx = Arc::new(AtomicUsize::new(0));
    let succeeded = Arc::new(AtomicUsize::new(0));
    let failed = Arc::new(AtomicUsize::new(0));
    let latencies_ms = Arc::new(Mutex::new(Vec::<f64>::with_capacity(total)));

    let start_all = Instant::now();
    let mut handles = Vec::with_capacity(workers);

    for _ in 0..workers {
        let u = url.to_string();
        let next_idx = next_idx.clone();
        let succeeded = succeeded.clone();
        let failed = failed.clone();
        let latencies = latencies_ms.clone();

        handles.push(thread::spawn(move || loop {
            let i = next_idx.fetch_add(1, Ordering::Relaxed);
            if i >= total {
                break;
            }
            let t0 = Instant::now();
            let ok = issue_http_get(&u).is_ok();
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            if ok {
                succeeded.fetch_add(1, Ordering::Relaxed);
            } else {
                failed.fetch_add(1, Ordering::Relaxed);
            }
            if let Ok(mut guard) = latencies.lock() {
                guard.push(ms);
            }
        }));
    }

    for h in handles {
        let _ = h.join();
    }

    let elapsed_secs = start_all.elapsed().as_secs_f64().max(0.0001);
    let avg_ms = latencies_ms
        .lock()
        .map(|v| {
            if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f64>() / (v.len() as f64)
            }
        })
        .unwrap_or(0.0);

    let rps = (total as f64) / elapsed_secs;
    let mut rec = StreamRecord::new();
    rec.insert("total_requests".to_string(), Value::Int(total as i64));
    rec.insert(
        "succeeded".to_string(),
        Value::Int(succeeded.load(Ordering::Relaxed) as i64),
    );
    rec.insert(
        "failed".to_string(),
        Value::Int(failed.load(Ordering::Relaxed) as i64),
    );
    rec.insert("avg_ms".to_string(), Value::Float(round2(avg_ms)));
    rec.insert("requests_per_sec".to_string(), Value::Float(round2(rps)));
    Ok(vec![rec])
}

fn issue_http_get(url: &str) -> Result<()> {
    if let Some(rest) = url.strip_prefix("http://") {
        let (host_port, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let connect_target = if host_port.contains(':') {
            host_port.to_string()
        } else {
            format!("{}:80", host_port)
        };
        let sa = connect_target
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow!("Cannot resolve '{}'", host_port))?;
        let mut stream = TcpStream::connect_timeout(&sa, Duration::from_secs(5))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            path, host_port
        );
        stream.write_all(req.as_bytes())?;
        let mut resp = [0u8; 64];
        let n = stream.read(&mut resp)?;
        let head = String::from_utf8_lossy(&resp[..n]);
        if head.starts_with("HTTP/1.")
            && (head.contains(" 200") || head.contains(" 201") || head.contains(" 204") || head.contains(" 30"))
        {
            return Ok(());
        }
        bail!("HTTP error response: {}", head.lines().next().unwrap_or(""));
    }

    // Fallback to curl for HTTPS or custom schemes
    let out = Command::new("curl")
        .args(["-fsSL", "-o", "/dev/null", url])
        .output()
        .context("Failed to execute curl for HTTPS load test")?;
    if out.status.success() {
        Ok(())
    } else {
        bail!("HTTPS request failed")
    }
}

pub fn encode_text(text: &str, format: &str) -> Result<String> {
    match format.trim().to_ascii_lowercase().as_str() {
        "base64" | "b64" => Ok(base64_encode(text.as_bytes())),
        "hex" => Ok(text.as_bytes().iter().map(|b| format!("{:02x}", b)).collect()),
        "url" => Ok(url_encode(text)),
        other => bail!("Unsupported encode format '{}' (use base64, hex, or url)", other),
    }
}

pub fn decode_text(text: &str, format: &str) -> Result<String> {
    match format.trim().to_ascii_lowercase().as_str() {
        "base64" | "b64" => {
            let bytes = base64_decode(text.trim())?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        "hex" => {
            let clean = text.trim();
            if !clean.len().is_multiple_of(2) {
                bail!("Invalid hex length");
            }
            let mut out = Vec::with_capacity(clean.len() / 2);
            for idx in (0..clean.len()).step_by(2) {
                let byte = u8::from_str_radix(&clean[idx..idx + 2], 16)
                    .with_context(|| format!("Invalid hex byte at offset {}", idx))?;
                out.push(byte);
            }
            Ok(String::from_utf8_lossy(&out).into_owned())
        }
        "url" => Ok(url_decode(text)),
        other => bail!("Unsupported decode format '{}' (use base64, hex, or url)", other),
    }
}

const B64_ALPHA: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHA[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_ALPHA[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHA[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHA[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        bail!("Invalid base64 input length");
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        let v2 = if chunk[2] == b'=' { 0 } else { b64_val(chunk[2])? };
        let v3 = if chunk[3] == b'=' { 0 } else { b64_val(chunk[3])? };
        let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((triple >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u32> {
    match b {
        b'A'..=b'Z' => Ok((b - b'A') as u32),
        b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
        b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => bail!("Invalid base64 character '{}'", b as char),
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn generate_uuid_v4() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13],
        b[14], b[15]
    )
}

pub fn show_current_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z (epoch {})",
        year, month, day, hour, min, sec, secs
    )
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

pub fn sleep_for(amount: f64, unit: &str, cancel: &AtomicBool) -> Result<()> {
    let lower = unit.trim().to_ascii_lowercase();
    let total_ms = if lower.starts_with("ms") || lower.starts_with("milli") {
        amount.max(0.0)
    } else if lower == "m" || lower.starts_with("min") {
        amount.max(0.0) * 60_000.0
    } else {
        amount.max(0.0) * 1000.0
    };
    let dur = Duration::from_millis(total_ms.round() as u64);
    let start = Instant::now();
    while start.elapsed() < dur {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let step = dur
            .saturating_sub(start.elapsed())
            .min(Duration::from_millis(25));
        thread::sleep(step);
    }
    Ok(())
}

pub fn convert_units(amount: f64, from_unit: &str, to_unit: &str) -> Result<String> {
    let f = from_unit.trim().to_ascii_lowercase();
    let t = to_unit.trim().to_ascii_lowercase();

    if let (Some(fb), Some(tb)) = (byte_factor(&f), byte_factor(&t)) {
        let out = amount * fb / tb;
        return Ok(format!("{} {}", format_clean_float(out), to_unit));
    }
    if let (Some(fd), Some(td)) = (duration_factor_ms(&f), duration_factor_ms(&t)) {
        let out = amount * fd / td;
        return Ok(format!("{} {}", format_clean_float(out), to_unit));
    }
    if is_temp_unit(&f) && is_temp_unit(&t) {
        let celsius = match f.as_str() {
            "c" | "celsius" => amount,
            "f" | "fahrenheit" => (amount - 32.0) * 5.0 / 9.0,
            "k" | "kelvin" => amount - 273.15,
            _ => unreachable!(),
        };
        let out = match t.as_str() {
            "c" | "celsius" => celsius,
            "f" | "fahrenheit" => celsius * 9.0 / 5.0 + 32.0,
            "k" | "kelvin" => celsius + 273.15,
            _ => unreachable!(),
        };
        return Ok(format!("{} {}", format_clean_float(out), to_unit));
    }

    bail!(
        "Cannot convert from '{}' to '{}'. Supported units: bytes (b/kb/mb/gb/tb), time (ms/s/m/h/d), temperature (c/f/k).",
        from_unit,
        to_unit
    )
}

fn byte_factor(u: &str) -> Option<f64> {
    match u {
        "b" | "byte" | "bytes" => Some(1.0),
        "kb" | "kib" => Some(1024.0),
        "mb" | "mib" => Some(1024.0 * 1024.0),
        "gb" | "gib" => Some(1024.0 * 1024.0 * 1024.0),
        "tb" | "tib" => Some(1024.0 * 1024.0 * 1024.0 * 1024.0),
        _ => None,
    }
}

fn duration_factor_ms(u: &str) -> Option<f64> {
    match u {
        "ms" | "millisecond" | "milliseconds" => Some(1.0),
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1000.0),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60_000.0),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3_600_000.0),
        "d" | "day" | "days" => Some(86_400_000.0),
        _ => None,
    }
}

fn is_temp_unit(u: &str) -> bool {
    matches!(u, "c" | "celsius" | "f" | "fahrenheit" | "k" | "kelvin")
}

fn format_clean_float(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{:.4}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub fn show_local_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn show_public_ip() -> Result<String> {
    if let Ok(override_ip) = std::env::var("HSB_PUBLIC_IP_OVERRIDE") {
        let trimmed = override_ip.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Ok(mut stream) = TcpStream::connect("api.ipify.org:80") {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(b"GET / HTTP/1.1\r\nHost: api.ipify.org\r\nConnection: close\r\n\r\n")?;
        let mut raw = String::new();
        stream.read_to_string(&mut raw)?;
        if let Some((_, body)) = raw.split_once("\r\n\r\n") {
            let ip = body.trim().to_string();
            if !ip.is_empty() {
                return Ok(ip);
            }
        }
    }
    let out = Command::new("curl")
        .args(["-fsSL", "https://api.ipify.org"])
        .output()
        .context("Failed to fetch public IP")?;
    if !out.status.success() {
        bail!("Public IP lookup failed");
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn wake_device(mac: &str) -> Result<String> {
    let hex_only: String = mac
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '.' | ' '))
        .collect();
    if hex_only.len() != 12 {
        bail!("Invalid MAC address '{}': expected 6 hex octets", mac);
    }
    let mut mac_bytes = [0u8; 6];
    for (i, byte) in mac_bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex_only[i * 2..i * 2 + 2], 16)
            .with_context(|| format!("Invalid MAC hex byte in '{}'", mac))?;
    }

    let mut packet = [0xFFu8; 102];
    for chunk in packet[6..].chunks_exact_mut(6) {
        chunk.copy_from_slice(&mac_bytes);
    }

    let target = std::env::var("HSB_WOL_TARGET")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "255.255.255.255:9".to_string());
    let addr: SocketAddr = target
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| anyhow!("Invalid Wake-on-LAN target '{}'", target))?;

    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_broadcast(true)?;
    sock.send_to(&packet, addr)?;
    Ok(format!("Sent Wake-on-LAN magic packet to {} ({})", mac, addr))
}

fn bookmarks_file_path() -> PathBuf {
    if let Ok(p) = std::env::var("HSB_BOOKMARKS_PATH") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("hsb")
        .join("bookmarks.json")
}

pub fn bookmark_folder(dir: &Path, alias: &str) -> Result<PathBuf> {
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !canon.is_dir() {
        bail!("Bookmark directory '{}' does not exist", dir.display());
    }
    let path = bookmarks_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut map: BTreeMap<String, String> = if path.is_file() {
        serde_json::from_str(&fs::read_to_string(&path)?).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    map.insert(alias.to_string(), canon.display().to_string());
    fs::write(&path, serde_json::to_string_pretty(&map)?)?;
    Ok(canon)
}

pub fn resolve_bookmark(alias: &str) -> Result<PathBuf> {
    let path = bookmarks_file_path();
    if !path.is_file() {
        bail!("Bookmark '{}' not found (no bookmarks saved yet)", alias);
    }
    let map: BTreeMap<String, String> = serde_json::from_str(&fs::read_to_string(&path)?)?;
    let dest = map
        .get(alias)
        .ok_or_else(|| anyhow!("Bookmark '{}' does not exist", alias))?;
    Ok(PathBuf::from(dest))
}

pub fn list_bookmarks() -> Result<Vec<StreamRecord>> {
    let path = bookmarks_file_path();
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let map: BTreeMap<String, String> = serde_json::from_str(&fs::read_to_string(&path)?)?;
    Ok(map
        .into_iter()
        .map(|(alias, dir)| {
            let mut rec = StreamRecord::new();
            rec.insert("alias".to_string(), Value::String(alias));
            rec.insert("path".to_string(), Value::String(dir));
            rec
        })
        .collect())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NoteEntry {
    timestamp: u64,
    tag: String,
    text: String,
}

fn notes_file_path() -> PathBuf {
    if let Ok(p) = std::env::var("HSB_NOTES_PATH") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("hsb")
        .join("notes.jsonl")
}

pub fn save_note(text: &str, tag: Option<&str>) -> Result<()> {
    let path = notes_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entry = NoteEntry {
        timestamp: ts,
        tag: tag.unwrap_or("general").to_string(),
        text: text.to_string(),
    };
    let line = serde_json::to_string(&entry)?;
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{}", line)?;
    Ok(())
}

pub fn list_notes(tag: Option<&str>) -> Result<Vec<StreamRecord>> {
    let path = notes_file_path();
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path)?;
    let mut rows = Vec::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        if let Ok(n) = serde_json::from_str::<NoteEntry>(line) {
            if let Some(filter_tag) = tag {
                if !n.tag.eq_ignore_ascii_case(filter_tag) {
                    continue;
                }
            }
            let mut rec = StreamRecord::new();
            rec.insert("timestamp".to_string(), Value::Int(n.timestamp as i64));
            rec.insert("tag".to_string(), Value::String(n.tag));
            rec.insert("text".to_string(), Value::String(n.text));
            rows.push(rec);
        }
    }
    Ok(rows)
}

pub fn search_notes(query: &str) -> Result<Vec<StreamRecord>> {
    let q = query.trim().to_ascii_lowercase();
    let all = list_notes(None)?;
    Ok(all
        .into_iter()
        .filter(|r| {
            let text = r.get("text").map(|v| v.to_string().to_ascii_lowercase()).unwrap_or_default();
            let tag = r.get("tag").map(|v| v.to_string().to_ascii_lowercase()).unwrap_or_default();
            text.contains(&q) || tag.contains(&q)
        })
        .collect())
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
