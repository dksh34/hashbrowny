//! Universal Cross-OS Feature Matrix (`src/builders/universal_os.rs`)
//!
//! Brings signature capabilities from Linux, Windows, and macOS to every platform:
//! - Structured JSON/YAML/TOML dot-path querying and atomic mutation
//! - Unified hardware/OS telemetry (`system info`, `cpu`, `memory`, `disk`)
//! - Cross-platform symlinks & executable permissions
//! - Persistent `PATH` manager (shell RC on Unix, `HKCU\Environment` on Windows)
//! - Structured event & audit logging (`~/.config/hsb/events.jsonl` + Windows Event Log)
//! - Cross-OS secret vault/keychain (`security`, `secret-tool`, DPAPI, `0600` vault fallback)
//! - Universal safe trash (`~/.local/share/Trash`, `~/.Trash`, Recycle Bin, `HSB_TRASH_DIR`)
//! - Rich terminal QuickLook preview (`preview "<file>"`)

use crate::engine::value::{format_records_table, StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

// ============================================================================
// 1. Structured JSON / YAML / TOML Query & Mutation
// ============================================================================

#[derive(Debug, Clone)]
enum PathSegment {
    Key(String),
    Index(usize),
}

fn parse_query_segments(query: &str) -> Result<Vec<PathSegment>> {
    let trimmed = query.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut segs = Vec::new();
    for part in trimmed.split('.') {
        if let Some(bracket_pos) = part.find('[') {
            let key_part = &part[..bracket_pos];
            if !key_part.is_empty() {
                segs.push(PathSegment::Key(key_part.to_string()));
            }
            let mut rest = &part[bracket_pos..];
            while let Some(start) = rest.strip_prefix('[') {
                let end = start
                    .find(']')
                    .ok_or_else(|| anyhow!("Unclosed '[' in structured query '{}'", query))?;
                let idx_str = start[..end].trim();
                let idx = idx_str
                    .parse::<usize>()
                    .with_context(|| format!("Invalid array index '{}' in query", idx_str))?;
                segs.push(PathSegment::Index(idx));
                rest = &start[end + 1..];
            }
        } else if !part.is_empty() {
            segs.push(PathSegment::Key(part.to_string()));
        }
    }
    Ok(segs)
}

fn navigate_value<'a>(mut cur: &'a Value, segs: &[PathSegment]) -> Result<&'a Value> {
    for seg in segs {
        match seg {
            PathSegment::Key(k) => match cur {
                Value::Map(m) => {
                    cur = m
                        .get(k)
                        .ok_or_else(|| anyhow!("Key '{}' not found in structured document", k))?;
                }
                other => bail!(
                    "Cannot access key '{}' on non-object value '{}'",
                    k,
                    other
                ),
            },
            PathSegment::Index(idx) => match cur {
                Value::List(list) => {
                    cur = list.get(*idx).ok_or_else(|| {
                        anyhow!(
                            "Array index {} out of bounds (length {})",
                            idx,
                            list.len()
                        )
                    })?;
                }
                other => bail!(
                    "Cannot index [{}] on non-list value '{}'",
                    idx,
                    other
                ),
            },
        }
    }
    Ok(cur)
}

fn set_in_value(root: &mut Value, segs: &[PathSegment], new_val: Value) -> Result<()> {
    if segs.is_empty() {
        *root = new_val;
        return Ok(());
    }
    let Some((first, rest)) = segs.split_first() else {
        return Ok(());
    };
    match first {
        PathSegment::Key(k) => {
            if !matches!(root, Value::Map(_)) {
                *root = Value::Map(BTreeMap::new());
            }
            if let Value::Map(map) = root {
                if rest.is_empty() {
                    map.insert(k.clone(), new_val);
                } else {
                    let child = map
                        .entry(k.clone())
                        .or_insert_with(|| Value::Map(BTreeMap::new()));
                    set_in_value(child, rest, new_val)?;
                }
            }
        }
        PathSegment::Index(idx) => match root {
            Value::List(list) => {
                if *idx >= list.len() {
                    bail!(
                        "Array index {} out of bounds (length {})",
                        idx,
                        list.len()
                    );
                }
                if rest.is_empty() {
                    list[*idx] = new_val;
                } else {
                    set_in_value(&mut list[*idx], rest, new_val)?;
                }
            }
            other => bail!("Cannot set index [{}] on non-list '{}'", idx, other),
        },
    }
    Ok(())
}

pub fn load_structured_file(path: &Path) -> Result<Value> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read structured file '{}'", path.display()))?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "toml" => {
            let tv: toml::Value = toml::from_str(&raw)
                .with_context(|| format!("Invalid TOML in '{}'", path.display()))?;
            Ok(toml_to_value(&tv))
        }
        "yaml" | "yml" => parse_simple_yaml(&raw),
        "json" => {
            let jv: serde_json::Value = serde_json::from_str(&raw)
                .with_context(|| format!("Invalid JSON in '{}'", path.display()))?;
            Ok(Value::from_json(&jv))
        }
        _ => {
            if let Ok(jv) = serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(Value::from_json(&jv))
            } else if let Ok(tv) = toml::from_str::<toml::Value>(&raw) {
                Ok(toml_to_value(&tv))
            } else {
                parse_simple_yaml(&raw)
            }
        }
    }
}

pub fn query_structured_file(path: &Path, query_path: &str) -> Result<Value> {
    let doc = load_structured_file(path)?;
    let segs = parse_query_segments(query_path)?;
    Ok(navigate_value(&doc, &segs)?.clone())
}

pub fn set_structured_file(path: &Path, query_path: &str, new_val: Value) -> Result<()> {
    let mut doc = if path.exists() {
        load_structured_file(path)?
    } else {
        Value::Map(BTreeMap::new())
    };
    let segs = parse_query_segments(query_path)?;
    set_in_value(&mut doc, &segs, new_val)?;

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("json")
        .to_ascii_lowercase();

    let serialized = match ext.as_str() {
        "toml" => {
            let tv = value_to_toml(&doc)?;
            toml::to_string_pretty(&tv)?
        }
        "yaml" | "yml" => value_to_yaml(&doc, 0),
        _ => format!("{}\n", serde_json::to_string_pretty(&doc.to_json())?),
    };

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, serialized)?;
    Ok(())
}

fn toml_to_value(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::Int(*i),
        toml::Value::Float(f) => Value::Float(*f),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(arr) => Value::List(arr.iter().map(toml_to_value).collect()),
        toml::Value::Table(tbl) => {
            let mut m = BTreeMap::new();
            for (k, val) in tbl {
                m.insert(k.clone(), toml_to_value(val));
            }
            Value::Map(m)
        }
    }
}

fn value_to_toml(v: &Value) -> Result<toml::Value> {
    Ok(match v {
        Value::Null => toml::Value::String(String::new()),
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Int(i) => toml::Value::Integer(*i),
        Value::Float(f) => toml::Value::Float(*f),
        Value::String(s) => toml::Value::String(s.clone()),
        Value::List(items) => {
            let mut arr = Vec::with_capacity(items.len());
            for item in items {
                arr.push(value_to_toml(item)?);
            }
            toml::Value::Array(arr)
        }
        Value::Map(map) => {
            let mut tbl = toml::map::Map::new();
            for (k, val) in map {
                tbl.insert(k.clone(), value_to_toml(val)?);
            }
            toml::Value::Table(tbl)
        }
    })
}

/// Pure-Rust subset YAML parser covering nested mappings, `- item` sequences, and scalars.
fn parse_simple_yaml(raw: &str) -> Result<Value> {
    let mut lines: Vec<(usize, &str)> = Vec::new();
    for line in raw.lines() {
        let stripped_comment = line.split('#').next().unwrap_or("");
        if stripped_comment.trim().is_empty() || stripped_comment.trim() == "---" {
            continue;
        }
        let indent = stripped_comment.len() - stripped_comment.trim_start().len();
        lines.push((indent, stripped_comment.trim()));
    }
    if lines.is_empty() {
        return Ok(Value::Map(BTreeMap::new()));
    }
    let (val, _) = parse_yaml_block(&lines, 0, lines[0].0);
    Ok(val)
}

fn parse_yaml_block(lines: &[(usize, &str)], start: usize, base_indent: usize) -> (Value, usize) {
    if start >= lines.len() {
        return (Value::Null, start);
    }
    if lines[start].1.starts_with("- ") {
        let mut items = Vec::new();
        let mut idx = start;
        while idx < lines.len() {
            let (ind, text) = lines[idx];
            if ind < base_indent || !text.starts_with("- ") {
                break;
            }
            if ind > base_indent {
                break;
            }
            let item_text = text.trim_start_matches("- ").trim();
            if let Some((k, v)) = split_yaml_kv(item_text) {
                let mut m = BTreeMap::new();
                m.insert(k.to_string(), parse_yaml_scalar(v));
                idx += 1;
                if idx < lines.len() && lines[idx].0 > ind {
                    let (sub, next_idx) = parse_yaml_block(lines, idx, lines[idx].0);
                    if let Value::Map(sub_map) = sub {
                        m.extend(sub_map);
                    }
                    idx = next_idx;
                }
                items.push(Value::Map(m));
            } else {
                items.push(parse_yaml_scalar(item_text));
                idx += 1;
            }
        }
        (Value::List(items), idx)
    } else {
        let mut map = BTreeMap::new();
        let mut idx = start;
        while idx < lines.len() {
            let (ind, text) = lines[idx];
            if ind < base_indent || text.starts_with("- ") {
                break;
            }
            if ind > base_indent {
                break;
            }
            if let Some((k, v_str)) = split_yaml_kv(text) {
                idx += 1;
                if v_str.is_empty() && idx < lines.len() && lines[idx].0 > ind {
                    let (nested, next_idx) = parse_yaml_block(lines, idx, lines[idx].0);
                    map.insert(k.to_string(), nested);
                    idx = next_idx;
                } else {
                    map.insert(k.to_string(), parse_yaml_scalar(v_str));
                }
            } else {
                idx += 1;
            }
        }
        (Value::Map(map), idx)
    }
}

fn split_yaml_kv(s: &str) -> Option<(&str, &str)> {
    let (k, v) = s.split_once(':')?;
    let clean_k = k.trim().trim_matches('"').trim_matches('\'');
    Some((clean_k, v.trim()))
}

fn parse_yaml_scalar(s: &str) -> Value {
    let t = s.trim();
    if t.is_empty() || t == "null" || t == "~" {
        return Value::Null;
    }
    if t == "true" {
        return Value::Bool(true);
    }
    if t == "false" {
        return Value::Bool(false);
    }
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        return Value::String(t[1..t.len() - 1].to_string());
    }
    if let Ok(i) = t.parse::<i64>() {
        return Value::Int(i);
    }
    if let Ok(f) = t.parse::<f64>() {
        return Value::Float(f);
    }
    Value::String(t.to_string())
}

fn value_to_yaml(val: &Value, indent: usize) -> String {
    let pad = " ".repeat(indent);
    match val {
        Value::Map(map) => {
            let mut out = String::new();
            for (k, v) in map {
                match v {
                    Value::Map(_) | Value::List(_) => {
                        out.push_str(&format!("{}{}:\n", pad, k));
                        out.push_str(&value_to_yaml(v, indent + 2));
                    }
                    _ => {
                        out.push_str(&format!("{}{}: {}\n", pad, k, yaml_scalar_str(v)));
                    }
                }
            }
            out
        }
        Value::List(items) => {
            let mut out = String::new();
            for item in items {
                match item {
                    Value::Map(_) | Value::List(_) => {
                        out.push_str(&format!("{}-\n{}", pad, value_to_yaml(item, indent + 2)));
                    }
                    _ => {
                        out.push_str(&format!("{}- {}\n", pad, yaml_scalar_str(item)));
                    }
                }
            }
            out
        }
        other => format!("{}{}\n", pad, yaml_scalar_str(other)),
    }
}

fn yaml_scalar_str(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::String(s) => serde_json::to_string(s).unwrap_or_else(|_| s.clone()),
        other => other.to_string(),
    }
}

// ============================================================================
// 2. Unified Live Hardware & OS Telemetry (`StreamRecord` objects)
// ============================================================================

pub fn get_system_info() -> Result<Vec<StreamRecord>> {
    let mut rec = StreamRecord::new();
    rec.insert("os".to_string(), Value::String(std::env::consts::OS.to_string()));
    rec.insert(
        "arch".to_string(),
        Value::String(std::env::consts::ARCH.to_string()),
    );
    rec.insert("hostname".to_string(), Value::String(read_hostname()));
    rec.insert(
        "cpu_cores".to_string(),
        Value::Int(std::thread::available_parallelism().map(|n| n.get() as i64).unwrap_or(1)),
    );
    rec.insert("uptime_seconds".to_string(), Value::Int(read_uptime_seconds()));
    Ok(vec![rec])
}

pub fn get_cpu_usage() -> Result<Vec<StreamRecord>> {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get() as i64)
        .unwrap_or(1);
    let mut rec = StreamRecord::new();
    rec.insert("cpu_cores".to_string(), Value::Int(cores));

    #[cfg(target_os = "linux")]
    {
        if let Ok(loadavg) = fs::read_to_string("/proc/loadavg") {
            let parts: Vec<&str> = loadavg.split_whitespace().collect();
            let l1 = parts.first().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            let l5 = parts.get(1).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            let l15 = parts.get(2).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            let est_pct = ((l1 / cores.max(1) as f64) * 100.0).min(100.0);
            rec.insert("load_1m".to_string(), Value::Float(l1));
            rec.insert("load_5m".to_string(), Value::Float(l5));
            rec.insert("load_15m".to_string(), Value::Float(l15));
            rec.insert("usage_percent".to_string(), Value::Float((est_pct * 100.0).round() / 100.0));
            return Ok(vec![rec]);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let out = Command::new("sysctl").args(["-n", "vm.loadavg"]).output();
        if let Ok(o) = out {
            let text = String::from_utf8_lossy(&o.stdout);
            let nums: Vec<f64> = text
                .split_whitespace()
                .filter_map(|s| s.parse::<f64>().ok())
                .collect();
            let l1 = nums.first().copied().unwrap_or(0.0);
            let l5 = nums.get(1).copied().unwrap_or(0.0);
            let l15 = nums.get(2).copied().unwrap_or(0.0);
            let est_pct = ((l1 / cores.max(1) as f64) * 100.0).min(100.0);
            rec.insert("load_1m".to_string(), Value::Float(l1));
            rec.insert("load_5m".to_string(), Value::Float(l5));
            rec.insert("load_15m".to_string(), Value::Float(l15));
            rec.insert("usage_percent".to_string(), Value::Float((est_pct * 100.0).round() / 100.0));
            return Ok(vec![rec]);
        }
    }

    rec.insert("load_1m".to_string(), Value::Float(0.0));
    rec.insert("usage_percent".to_string(), Value::Float(0.0));
    Ok(vec![rec])
}

pub fn get_memory_usage() -> Result<Vec<StreamRecord>> {
    #[cfg(target_os = "linux")]
    {
        let raw = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let mut total_kb = 0i64;
        let mut avail_kb = 0i64;
        let mut free_kb = 0i64;
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kb = parse_kb(rest);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kb = parse_kb(rest);
            } else if let Some(rest) = line.strip_prefix("MemFree:") {
                free_kb = parse_kb(rest);
            }
        }
        let avail = if avail_kb > 0 { avail_kb } else { free_kb };
        let total_b = total_kb * 1024;
        let avail_b = avail * 1024;
        let used_b = (total_b - avail_b).max(0);
        return Ok(vec![memory_record(total_b, used_b, avail_b)]);
    }

    #[cfg(target_os = "macos")]
    {
        let total_b = Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<i64>().ok())
            .unwrap_or(0);
        let vm = Command::new("vm_stat").output().ok();
        let free_pages = vm
            .as_ref()
            .map(|o| {
                let txt = String::from_utf8_lossy(&o.stdout);
                let mut pages = 0i64;
                for line in txt.lines() {
                    if line.contains("Pages free:") || line.contains("Pages inactive:") {
                        if let Some(num) = line.split(':').nth(1) {
                            pages += num.trim().trim_end_matches('.').parse::<i64>().unwrap_or(0);
                        }
                    }
                }
                pages
            })
            .unwrap_or(0);
        let avail_b = (free_pages * 4096).min(total_b);
        let used_b = (total_b - avail_b).max(0);
        return Ok(vec![memory_record(total_b, used_b, avail_b)]);
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok != 0 {
            let total_b = status.ullTotalPhys as i64;
            let avail_b = status.ullAvailPhys as i64;
            let used_b = (total_b - avail_b).max(0);
            return Ok(vec![memory_record(total_b, used_b, avail_b)]);
        }
        Ok(vec![memory_record(0, 0, 0)])
    }
}

#[cfg(target_os = "linux")]
fn parse_kb(s: &str) -> i64 {
    s.split_whitespace()
        .next()
        .and_then(|n| n.parse::<i64>().ok())
        .unwrap_or(0)
}

fn memory_record(total_bytes: i64, used_bytes: i64, available_bytes: i64) -> StreamRecord {
    let pct = if total_bytes > 0 {
        ((used_bytes as f64 / total_bytes as f64) * 10000.0).round() / 100.0
    } else {
        0.0
    };
    let mut rec = StreamRecord::new();
    rec.insert("total_bytes".to_string(), Value::Int(total_bytes));
    rec.insert("used_bytes".to_string(), Value::Int(used_bytes));
    rec.insert("available_bytes".to_string(), Value::Int(available_bytes));
    rec.insert("usage_percent".to_string(), Value::Float(pct));
    rec
}

pub fn get_disk_usage() -> Result<Vec<StreamRecord>> {
    #[cfg(unix)]
    {
        let out = Command::new("df").args(["-Pk"]).output();
        if let Ok(o) = out {
            let txt = String::from_utf8_lossy(&o.stdout);
            let mut records = Vec::new();
            for line in txt.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 6 {
                    let fs_name = cols[0];
                    let total_kb = cols[1].parse::<i64>().unwrap_or(0);
                    let used_kb = cols[2].parse::<i64>().unwrap_or(0);
                    let avail_kb = cols[3].parse::<i64>().unwrap_or(0);
                    let pct_str = cols[4].trim_end_matches('%');
                    let pct = pct_str.parse::<f64>().unwrap_or(0.0);
                    let mount = cols[5..].join(" ");

                    let mut rec = StreamRecord::new();
                    rec.insert("mount".to_string(), Value::String(mount));
                    rec.insert("filesystem".to_string(), Value::String(fs_name.to_string()));
                    rec.insert("total_bytes".to_string(), Value::Int(total_kb * 1024));
                    rec.insert("used_bytes".to_string(), Value::Int(used_kb * 1024));
                    rec.insert("available_bytes".to_string(), Value::Int(avail_kb * 1024));
                    rec.insert("usage_percent".to_string(), Value::Float(pct));
                    records.push(rec);
                }
            }
            if !records.is_empty() {
                return Ok(records);
            }
        }
        Ok(Vec::new())
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};
        let mask = unsafe { GetLogicalDrives() };
        let mut records = Vec::new();
        for idx in 0..26u32 {
            if (mask & (1 << idx)) == 0 {
                continue;
            }
            let letter = (b'A' + idx as u8) as char;
            let root = format!("{}:\\", letter);
            let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
            let mut avail: u64 = 0;
            let mut total: u64 = 0;
            let mut free: u64 = 0;
            let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
            if ok != 0 {
                let used = total.saturating_sub(free);
                let pct = if total > 0 {
                    ((used as f64 / total as f64) * 10000.0).round() / 100.0
                } else {
                    0.0
                };
                let mut rec = StreamRecord::new();
                rec.insert("mount".to_string(), Value::String(root.clone()));
                rec.insert("filesystem".to_string(), Value::String(format!("{}:", letter)));
                rec.insert("total_bytes".to_string(), Value::Int(total as i64));
                rec.insert("used_bytes".to_string(), Value::Int(used as i64));
                rec.insert("available_bytes".to_string(), Value::Int(avail as i64));
                rec.insert("usage_percent".to_string(), Value::Float(pct));
                records.push(rec);
            }
        }
        Ok(records)
    }
}

fn read_hostname() -> String {
    if let Ok(h) = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")) {
        if !h.is_empty() {
            return h;
        }
    }
    #[cfg(unix)]
    if let Ok(h) = fs::read_to_string("/etc/hostname") {
        let t = h.trim().to_string();
        if !t.is_empty() {
            return t;
        }
    }
    "localhost".to_string()
}

fn read_uptime_seconds() -> i64 {
    #[cfg(target_os = "linux")]
    if let Ok(txt) = fs::read_to_string("/proc/uptime") {
        if let Some(secs) = txt.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
            return secs as i64;
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetTickCount64;
        return (unsafe { GetTickCount64() } / 1000) as i64;
    }
    #[allow(unreachable_code)]
    0
}

// ============================================================================
// 3. Cross-Platform Symlinks & Executable Permissions
// ============================================================================

pub fn create_symlink(src: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dest).with_context(|| {
            format!(
                "Failed to symlink '{}' -> '{}'",
                src.display(),
                dest.display()
            )
        })?;
        Ok(())
    }
    #[cfg(windows)]
    {
        if src.is_dir() {
            std::os::windows::fs::symlink_dir(src, dest)
        } else {
            std::os::windows::fs::symlink_file(src, dest)
        }
        .with_context(|| {
            format!(
                "Failed to symlink '{}' -> '{}'",
                src.display(),
                dest.display()
            )
        })?;
        Ok(())
    }
}

pub fn make_executable(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("File '{}' does not exist", path.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path)?;
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o755);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

// ============================================================================
// 4. Persistent `PATH` Manager
// ============================================================================

pub fn list_path_entries() -> Vec<StreamRecord> {
    let raw = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&raw)
        .enumerate()
        .map(|(i, p)| {
            let mut rec = StreamRecord::new();
            rec.insert("index".to_string(), Value::Int(i as i64));
            rec.insert("path".to_string(), Value::String(p.to_string_lossy().into_owned()));
            rec.insert("exists".to_string(), Value::Bool(p.exists()));
            rec
        })
        .collect()
}

fn resolve_rc_file() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_RC_FILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let zshrc = home.join(".zshrc");
    if zshrc.exists() {
        return zshrc;
    }
    let bashrc = home.join(".bashrc");
    if bashrc.exists() {
        return bashrc;
    }
    home.join(".profile")
}

pub fn add_to_user_path(dir: &Path) -> Result<String> {
    let dir_str = dir.to_string_lossy().into_owned();

    // Update current process PATH immediately as well
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut paths: Vec<PathBuf> = std::env::split_paths(&current).collect();
    if !paths.iter().any(|p| p == dir) {
        paths.insert(0, dir.to_path_buf());
        if let Ok(joined) = std::env::join_paths(paths) {
            std::env::set_var("PATH", joined);
        }
    }

    if cfg!(windows) && std::env::var_os("HSB_RC_FILE").is_none() {
        #[cfg(windows)]
        {
            use winreg::enums::HKEY_CURRENT_USER;
            use winreg::RegKey;
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let (env_key, _) = hkcu.create_subkey("Environment")?;
            let existing: String = env_key.get_value("Path").unwrap_or_default();
            let mut entries: Vec<String> = existing
                .split(';')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            if !entries.iter().any(|e| e.eq_ignore_ascii_case(&dir_str)) {
                entries.push(dir_str.clone());
                env_key.set_value("Path", &entries.join(";"))?;
            }
            return Ok("HKCU\\Environment\\Path".to_string());
        }
    }

    let rc = resolve_rc_file();
    if let Some(parent) = rc.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let existing = fs::read_to_string(&rc).unwrap_or_default();
    let export_line = format!("export PATH=\"{}:$PATH\"", dir_str);
    if !existing.lines().any(|l| l.trim() == export_line) {
        let mut f = OpenOptions::new().create(true).append(true).open(&rc)?;
        writeln!(f, "{}", export_line)?;
    }
    Ok(rc.display().to_string())
}

pub fn remove_from_user_path(dir: &Path) -> Result<String> {
    let dir_str = dir.to_string_lossy().into_owned();
    let current = std::env::var_os("PATH").unwrap_or_default();
    let filtered: Vec<PathBuf> = std::env::split_paths(&current)
        .filter(|p| p != dir)
        .collect();
    if let Ok(joined) = std::env::join_paths(filtered) {
        std::env::set_var("PATH", joined);
    }

    if cfg!(windows) && std::env::var_os("HSB_RC_FILE").is_none() {
        #[cfg(windows)]
        {
            use winreg::enums::HKEY_CURRENT_USER;
            use winreg::RegKey;
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            if let Ok(env_key) = hkcu.open_subkey_with_flags("Environment", winreg::enums::KEY_ALL_ACCESS) {
                let existing: String = env_key.get_value("Path").unwrap_or_default();
                let entries: Vec<String> = existing
                    .split(';')
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&dir_str))
                    .map(String::from)
                    .collect();
                env_key.set_value("Path", &entries.join(";"))?;
            }
            return Ok("HKCU\\Environment\\Path".to_string());
        }
    }

    let rc = resolve_rc_file();
    if rc.is_file() {
        let existing = fs::read_to_string(&rc)?;
        let export_line = format!("export PATH=\"{}:$PATH\"", dir_str);
        let kept: Vec<&str> = existing
            .lines()
            .filter(|l| l.trim() != export_line && !l.contains(&dir_str))
            .collect();
        let mut content = kept.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        fs::write(&rc, content)?;
    }
    Ok(rc.display().to_string())
}

// ============================================================================
// 5. Structured Event & Audit Log
// ============================================================================

pub fn events_log_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_EVENTS_LOG").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    dirs::config_dir()
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        })
        .join("hsb")
        .join("events.jsonl")
}

pub fn log_event(message: &str, level: &str) -> Result<StreamRecord> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let norm_level = match level.to_ascii_lowercase().as_str() {
        "warn" | "warning" => "warn",
        "error" | "err" => "error",
        _ => "info",
    };

    let mut rec = StreamRecord::new();
    rec.insert("timestamp".to_string(), Value::Int(ts));
    rec.insert("level".to_string(), Value::String(norm_level.to_string()));
    rec.insert("message".to_string(), Value::String(message.to_string()));
    rec.insert("host".to_string(), Value::String(read_hostname()));
    rec.insert("pid".to_string(), Value::Int(std::process::id() as i64));

    let path = events_log_path();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json_obj: serde_json::Map<String, serde_json::Value> = rec
        .iter()
        .map(|(k, v)| (k.clone(), v.to_json()))
        .collect();
    let line = serde_json::to_string(&serde_json::Value::Object(json_obj))?;
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{}", line)?;

    Ok(rec)
}

pub fn get_event_logs() -> Result<Vec<StreamRecord>> {
    let path = events_log_path();
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path)?;
    let mut records = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(t) {
            let mut rec = StreamRecord::new();
            for (k, v) in obj {
                rec.insert(k, Value::from_json(&v));
            }
            records.push(rec);
        }
    }
    Ok(records)
}

// ============================================================================
// 6. Cross-OS Secure Secret Vault / Keychain
// ============================================================================

pub fn vault_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_VAULT_PATH").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    dirs::config_dir()
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        })
        .join("hsb")
        .join("vault.db")
}

fn aead_vault_cipher() -> ChaCha20Poly1305 {
    let mut hasher = Sha256::new();
    if let Ok(k) = std::env::var("HSB_VAULT_KEY") {
        hasher.update(k.as_bytes());
    } else {
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "hsb-user".to_string());
        hasher.update(read_hostname().as_bytes());
        hasher.update(b":");
        hasher.update(user.as_bytes());
        hasher.update(b":hashbrowny-vault-aead-v3");
    }
    let digest = hasher.finalize();
    ChaCha20Poly1305::new_from_slice(&digest).expect("32-byte Sha256 digest matches ChaCha20Poly1305")
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

fn hex_decode(hex: &str) -> Result<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        bail!("Invalid hex length in encrypted vault payload");
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let b = u8::from_str_radix(&hex[i..i + 2], 16)
            .map_err(|_| anyhow!("Invalid hex byte in encrypted vault payload"))?;
        bytes.push(b);
    }
    Ok(bytes)
}

fn encrypt_vault_aead(plaintext: &str) -> Result<String> {
    let cipher = aead_vault_cipher();
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|_| anyhow!("Vault AEAD encryption failure"))?;
    Ok(format!(
        "aead:{}:{}",
        hex_encode(&nonce_bytes),
        hex_encode(&ciphertext)
    ))
}

fn decrypt_vault_aead(encoded: &str) -> Result<String> {
    let rest = encoded
        .strip_prefix("aead:")
        .ok_or_else(|| anyhow!("Not an AEAD vault record"))?;
    let (nonce_hex, ct_hex) = rest
        .split_once(':')
        .ok_or_else(|| anyhow!("Malformed AEAD vault entry"))?;
    let nonce_bytes = hex_decode(nonce_hex)?;
    if nonce_bytes.len() != 12 {
        bail!("Invalid AEAD nonce length");
    }
    let ct_bytes = hex_decode(ct_hex)?;
    let cipher = aead_vault_cipher();
    let pt = cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), ct_bytes.as_slice())
        .map_err(|_| anyhow!("Vault AEAD authentication failed (wrong key or tampered vault)"))?;
    String::from_utf8(pt).map_err(|_| anyhow!("Vault plaintext is not valid UTF-8"))
}

fn xor_hex_decode(hex: &str) -> Result<String> {
    let raw = hex_decode(hex)?;
    let key = b"Hashbrowny-Vault-v2";
    let mut bytes = Vec::with_capacity(raw.len());
    for (i, b) in raw.iter().enumerate() {
        bytes.push(b ^ key[i % key.len()]);
    }
    String::from_utf8(bytes).map_err(|_| anyhow!("Invalid UTF-8 in legacy vault"))
}

/// Computes SHA-256 hex digest of a file via buffered streaming reads.
pub fn hash_file_sha256(path: &Path) -> Result<String> {
    let f = File::open(path)
        .with_context(|| format!("Failed to open '{}' for hashing", path.display()))?;
    let mut reader = BufReader::new(f);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// Computes lowercase hex SHA-256 digest of a UTF-8 string.
pub fn hash_text_sha256(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex_encode(&hasher.finalize())
}

/// Generates a cryptographically random URL-safe secret token using `OsRng`.
pub fn generate_secret(length: usize) -> String {
    const ALPHABET: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";
    let len = length.clamp(1, 4096);
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .into_iter()
        .map(|b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

fn should_use_file_vault() -> bool {
    std::env::var_os("HSB_VAULT_PATH").is_some_and(|v| !v.is_empty())
}

pub fn save_secret(key: &str, value: &str) -> Result<()> {
    if !should_use_file_vault() {
        #[cfg(target_os = "macos")]
        {
            let status = Command::new("security")
                .args(["add-generic-password", "-U", "-s", "hashbrowny", "-a", key, "-w", value])
                .status();
            if status.is_ok_and(|s| s.success()) {
                return Ok(());
            }
        }
        #[cfg(target_os = "linux")]
        {
            if command_exists("secret-tool") {
                if let Ok(mut child) = Command::new("secret-tool")
                    .args(["store", "--label=Hashbrowny Secret", "service", "hashbrowny", "account", key])
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                {
                    if let Some(mut sin) = child.stdin.take() {
                        let _ = sin.write_all(value.as_bytes());
                    }
                    if child.wait().is_ok_and(|s| s.success()) {
                        return Ok(());
                    }
                }
            }
        }
    }

    let path = vault_path();
    let mut map = load_vault_map(&path)?;
    map.insert(key.to_string(), encrypt_vault_aead(value)?);
    save_vault_map(&path, &map)
}

pub fn read_secret(key: &str) -> Result<String> {
    if !should_use_file_vault() {
        #[cfg(target_os = "macos")]
        {
            let out = Command::new("security")
                .args(["find-generic-password", "-s", "hashbrowny", "-a", key, "-w"])
                .output();
            if let Ok(o) = out {
                if o.status.success() {
                    return Ok(String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string());
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            if command_exists("secret-tool") {
                if let Ok(o) = Command::new("secret-tool")
                    .args(["lookup", "service", "hashbrowny", "account", key])
                    .output()
                {
                    if o.status.success() {
                        return Ok(String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string());
                    }
                }
            }
        }
    }

    let path = vault_path();
    let mut map = load_vault_map(&path)?;
    let enc = map
        .get(key)
        .ok_or_else(|| anyhow!("Secret '{}' not found in vault", key))?
        .clone();
    if enc.starts_with("aead:") {
        decrypt_vault_aead(&enc)
    } else {
        // Seamless v2 -> v3 migration onto authenticated ChaCha20-Poly1305
        let plaintext = xor_hex_decode(&enc)?;
        if let Ok(re_enc) = encrypt_vault_aead(&plaintext) {
            map.insert(key.to_string(), re_enc);
            let _ = save_vault_map(&path, &map);
        }
        Ok(plaintext)
    }
}

pub fn delete_secret(key: &str) -> Result<bool> {
    if !should_use_file_vault() {
        #[cfg(target_os = "macos")]
        {
            let status = Command::new("security")
                .args(["delete-generic-password", "-s", "hashbrowny", "-a", key])
                .status();
            if status.is_ok_and(|s| s.success()) {
                return Ok(true);
            }
        }
        #[cfg(target_os = "linux")]
        {
            if command_exists("secret-tool") {
                if let Ok(s) = Command::new("secret-tool")
                    .args(["clear", "service", "hashbrowny", "account", key])
                    .status()
                {
                    if s.success() {
                        return Ok(true);
                    }
                }
            }
        }
    }

    let path = vault_path();
    let mut map = load_vault_map(&path)?;
    let existed = map.remove(key).is_some();
    if existed {
        save_vault_map(&path, &map)?;
    }
    Ok(existed)
}

fn load_vault_map(path: &Path) -> Result<BTreeMap<String, String>> {
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    serde_json::from_str(&raw).context("Failed to parse vault.db")
}

/// Returns the sorted list of secret key names stored in the encrypted local vault.
pub fn list_secret_keys() -> Result<Vec<String>> {
    let path = vault_path();
    let map = load_vault_map(&path)?;
    Ok(map.keys().cloned().collect())
}

fn save_vault_map(path: &Path, map: &BTreeMap<String, String>) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, serde_json::to_string_pretty(map)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|d| d.join(bin).is_file())
}

// ============================================================================
// 7. Universal Safe Trash
// ============================================================================

pub fn resolve_trash_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_TRASH_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    if cfg!(target_os = "macos") {
        home.join(".Trash")
    } else if cfg!(target_os = "linux") {
        home.join(".local/share/Trash/files")
    } else {
        dirs::config_dir()
            .unwrap_or_else(|| home.join(".config"))
            .join("hsb")
            .join("Trash")
    }
}

pub fn trash_path(src: &Path) -> Result<PathBuf> {
    if !src.exists() {
        bail!("Cannot trash '{}': path does not exist", src.display());
    }

    if cfg!(windows) && std::env::var_os("HSB_TRASH_DIR").is_none() {
        let script = format!(
            "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{}', 'OnlyErrorDialogs', 'SendToRecycleBin')",
            src.display().to_string().replace('\'', "''")
        );
        if Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(resolve_trash_dir());
        }
    }

    let trash_dir = resolve_trash_dir();
    fs::create_dir_all(&trash_dir)?;
    let name = src
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("trashed_item");
    let mut dest = trash_dir.join(name);
    if dest.exists() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        dest = trash_dir.join(format!("{}_{}", name, ts));
    }
    if fs::rename(src, &dest).is_err() {
        if src.is_dir() {
            copy_dir_recursive(src, &dest)?;
            fs::remove_dir_all(src)?;
        } else {
            fs::copy(src, &dest)?;
            fs::remove_file(src)?;
        }
    }
    Ok(dest)
}

pub fn empty_trash() -> Result<usize> {
    let trash_dir = resolve_trash_dir();
    if !trash_dir.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in fs::read_dir(&trash_dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
        removed += 1;
    }
    Ok(removed)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

// ============================================================================
// 8. Rich Terminal QuickLook Preview
// ============================================================================

pub fn preview_file(path: &Path, native_ql: bool) -> Result<String> {
    if !path.exists() {
        bail!("Cannot preview '{}': file does not exist", path.display());
    }
    if native_ql && cfg!(target_os = "macos") {
        let _ = Command::new("qlmanage")
            .arg("-p")
            .arg(path)
            .spawn();
    }

    let meta = fs::metadata(path)?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("txt")
        .to_ascii_lowercase();

    let mut out = format!(
        "\x1b[1;36m=== Preview: {} ({} bytes, .{}) ===\x1b[0m\n",
        path.display(),
        meta.len(),
        ext
    );

    if meta.is_dir() {
        out.push_str("(directory)\n");
        for entry in fs::read_dir(path)?.take(40) {
            if let Ok(e) = entry {
                out.push_str(&format!("  {}\n", e.file_name().to_string_lossy()));
            }
        }
        return Ok(out);
    }

    let raw = fs::read_to_string(path).unwrap_or_else(|_| "<binary file>".to_string());
    if ext == "json" {
        if let Ok(jv) = serde_json::from_str::<serde_json::Value>(&raw) {
            out.push_str(&serde_json::to_string_pretty(&jv)?);
            out.push('\n');
            return Ok(out);
        }
    }
    if ext == "csv" {
        let mut lines = raw.lines();
        if let Some(header_line) = lines.next() {
            let headers: Vec<String> = header_line.split(',').map(|s| s.trim().to_string()).collect();
            let mut recs = Vec::new();
            for row in lines.take(30) {
                let mut rec = StreamRecord::new();
                for (idx, col) in row.split(',').enumerate() {
                    if let Some(h) = headers.get(idx) {
                        rec.insert(h.clone(), Value::String(col.trim().to_string()));
                    }
                }
                recs.push(rec);
            }
            out.push_str(&format_records_table(&recs));
            return Ok(out);
        }
    }

    for (idx, line) in raw.lines().take(60).enumerate() {
        out.push_str(&format!("\x1b[2m{:>4} |\x1b[0m {}\n", idx + 1, line));
    }
    Ok(out)
}
