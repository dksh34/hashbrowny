//! Complete Pure-English Terminal Dictionary (`src/builders/all_commands.rs`)
//!
//! Native, cross-OS implementations of everyday Linux, Windows, and macOS terminal
//! utilities expressed cleanly as pure-English builders returning `StreamRecord` pipelines.

use crate::engine::value::{StreamRecord, Value};
use crate::grammar::registry::global_registry;
use anyhow::{anyhow, bail, Context, Result};
use glob::Pattern;
use std::collections::BTreeSet;
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, UNIX_EPOCH};
use walkdir::WalkDir;

// ============================================================================
// 1. Files, Metadata, Disk & Search
// ============================================================================

pub fn show_details(path: &Path) -> Result<Vec<StreamRecord>> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("Cannot inspect '{}'", path.display()))?;
    let ftype = if meta.file_type().is_symlink() {
        "symlink"
    } else if meta.is_dir() {
        "directory"
    } else {
        "file"
    };

    let modified_epoch = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    #[cfg(unix)]
    let (permissions, owner) = {
        use std::os::unix::fs::MetadataExt;
        (
            format!("{:04o}", meta.mode() & 0o7777),
            format!("uid:{}", meta.uid()),
        )
    };
    #[cfg(not(unix))]
    let (permissions, owner) = {
        let perm = if meta.permissions().readonly() {
            "read-only"
        } else {
            "read-write"
        };
        (perm.to_string(), show_current_user())
    };

    let mut rec = StreamRecord::new();
    rec.insert("path".to_string(), Value::String(path.display().to_string()));
    rec.insert("type".to_string(), Value::String(ftype.to_string()));
    rec.insert("size_bytes".to_string(), Value::Int(meta.len() as i64));
    rec.insert("human_size".to_string(), Value::String(human_bytes(meta.len())));
    rec.insert("permissions".to_string(), Value::String(permissions));
    rec.insert("owner".to_string(), Value::String(owner));
    rec.insert("modified_epoch".to_string(), Value::Int(modified_epoch));
    rec.insert("readonly".to_string(), Value::Bool(meta.permissions().readonly()));
    Ok(vec![rec])
}

pub fn compare_files(path1: &Path, path2: &Path) -> Result<Vec<StreamRecord>> {
    let left_raw = fs::read_to_string(path1)
        .with_context(|| format!("Failed to read '{}'", path1.display()))?;
    let right_raw = fs::read_to_string(path2)
        .with_context(|| format!("Failed to read '{}'", path2.display()))?;

    let left_lines: Vec<&str> = left_raw.lines().collect();
    let right_lines: Vec<&str> = right_raw.lines().collect();
    let max_len = left_lines.len().max(right_lines.len());
    let mut diffs = Vec::new();

    for idx in 0..max_len {
        let l = left_lines.get(idx).copied();
        let r = right_lines.get(idx).copied();
        if l == r {
            continue;
        }
        let status = match (l, r) {
            (Some(_), None) => "removed",
            (None, Some(_)) => "added",
            (Some(_), Some(_)) => "changed",
            (None, None) => continue,
        };
        let mut rec = StreamRecord::new();
        rec.insert("line".to_string(), Value::Int((idx + 1) as i64));
        rec.insert("status".to_string(), Value::String(status.to_string()));
        rec.insert("left".to_string(), Value::String(l.unwrap_or("").to_string()));
        rec.insert("right".to_string(), Value::String(r.unwrap_or("").to_string()));
        diffs.push(rec);
    }
    Ok(diffs)
}

pub fn change_permissions(path: &Path, mode_words: &str) -> Result<String> {
    if !path.exists() {
        bail!("Path '{}' does not exist", path.display());
    }
    let trimmed = mode_words.trim().to_ascii_lowercase();
    let octal_mode = match trimmed.as_str() {
        "executable" | "runnable" | "read write execute" | "read, write, and execute" => 0o755u32,
        "private executable" => 0o700,
        "read and write" | "read write" | "readwrite" => 0o644,
        "private" | "owner only" | "secret" => 0o600,
        "read only" | "readonly" => 0o444,
        "full" | "all" | "public" | "everyone" => 0o777,
        other => u32::from_str_radix(other.trim_start_matches("0o"), 8).map_err(|_| {
            anyhow!(
                "Unrecognized permission mode '{}'. Try 'executable', 'read and write', 'read only', 'private', or octal like '755'.",
                mode_words
            )
        })?,
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(octal_mode))?;
    }
    #[cfg(not(unix))]
    {
        let mut perms = fs::metadata(path)?.permissions();
        let write_bit = (octal_mode & 0o200) == 0;
        perms.set_readonly(write_bit);
        fs::set_permissions(path, perms)?;
    }
    Ok(format!("{:04o}", octal_mode))
}

pub fn change_owner(path: &Path, user: &str) -> Result<String> {
    if !path.exists() {
        bail!("Path '{}' does not exist", path.display());
    }
    #[cfg(unix)]
    {
        let out = Command::new("chown")
            .arg(user)
            .arg(path)
            .output()
            .context("Failed to execute chown")?;
        if !out.status.success() {
            bail!(
                "chown failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(format!("Changed owner of '{}' to '{}'", path.display(), user))
    }
    #[cfg(windows)]
    {
        let out = Command::new("icacls")
            .arg(path)
            .args(["/setowner", user])
            .output()
            .context("Failed to execute icacls")?;
        if !out.status.success() {
            bail!(
                "icacls /setowner failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(format!("Changed owner of '{}' to '{}'", path.display(), user))
    }
}

pub fn find_files_named(pattern: &str, dir: &Path) -> Result<Vec<StreamRecord>> {
    if !dir.exists() {
        bail!("Directory '{}' does not exist", dir.display());
    }
    let pat = Pattern::new(pattern).ok();
    let lower_sub = pattern.to_ascii_lowercase();
    let mut records = Vec::new();

    for entry in WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let matched = match &pat {
            Some(p) if pattern.contains('*') || pattern.contains('?') || pattern.contains('[') => {
                p.matches(&name)
            }
            _ => name.to_ascii_lowercase().contains(&lower_sub),
        };
        if !matched {
            continue;
        }
        let meta = entry.metadata().ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let mut rec = StreamRecord::new();
        rec.insert("name".to_string(), Value::String(name));
        rec.insert("path".to_string(), Value::String(entry.path().display().to_string()));
        rec.insert("is_dir".to_string(), Value::Bool(entry.file_type().is_dir()));
        rec.insert("size_bytes".to_string(), Value::Int(size as i64));
        rec.insert("modified_epoch".to_string(), Value::Int(modified));
        records.push(rec);
    }
    Ok(records)
}

pub fn show_folder_size(dir: &Path) -> Result<Vec<StreamRecord>> {
    if !dir.exists() {
        bail!("Path '{}' does not exist", dir.display());
    }
    let mut total_bytes = 0u64;
    let mut file_count = 0i64;
    let mut dir_count = 0i64;
    for entry in WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        if entry.file_type().is_dir() {
            dir_count += 1;
        } else if let Ok(meta) = entry.metadata() {
            total_bytes += meta.len();
            file_count += 1;
        }
    }
    let mut rec = StreamRecord::new();
    rec.insert("path".to_string(), Value::String(dir.display().to_string()));
    rec.insert("size_bytes".to_string(), Value::Int(total_bytes as i64));
    rec.insert("human_size".to_string(), Value::String(human_bytes(total_bytes)));
    rec.insert("files".to_string(), Value::Int(file_count));
    rec.insert("directories".to_string(), Value::Int(dir_count));
    Ok(vec![rec])
}

// ============================================================================
// 2. Networking, DNS & Diagnostics
// ============================================================================

pub fn check_connection(host: &str, count: u32) -> Result<Vec<StreamRecord>> {
    let n = count.clamp(1, 20).to_string();
    let args = if cfg!(windows) {
        vec!["-n".to_string(), n.clone(), host.to_string()]
    } else {
        vec!["-c".to_string(), n.clone(), host.to_string()]
    };
    let out = Command::new("ping")
        .args(&args)
        .output()
        .context("Failed to execute ping")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let reachable = out.status.success();

    let mut sent = count as i64;
    let mut received = if reachable { count as i64 } else { 0 };
    let mut avg_ms = 0.0f64;

    for line in stdout.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("transmitted") && lower.contains("received") {
            let nums: Vec<i64> = line
                .split_whitespace()
                .filter_map(|w| w.trim_end_matches(',').parse::<i64>().ok())
                .collect();
            if nums.len() >= 2 {
                sent = nums[0];
                received = nums[1];
            }
        }
        if lower.contains("rtt ") || lower.contains("round-trip") {
            if let Some(eq) = line.split('=').nth(1) {
                let stats: Vec<f64> = eq
                    .split('/')
                    .filter_map(|p| p.trim().split_whitespace().next()?.parse::<f64>().ok())
                    .collect();
                if stats.len() >= 2 {
                    avg_ms = stats[1];
                }
            }
        }
    }

    let loss_pct = if sent > 0 {
        (((sent - received).max(0) as f64 / sent as f64) * 100.0).round()
    } else {
        100.0
    };

    let mut rec = StreamRecord::new();
    rec.insert("host".to_string(), Value::String(host.to_string()));
    rec.insert("reachable".to_string(), Value::Bool(reachable));
    rec.insert("packets_sent".to_string(), Value::Int(sent));
    rec.insert("packets_received".to_string(), Value::Int(received));
    rec.insert("packet_loss_percent".to_string(), Value::Float(loss_pct));
    rec.insert("avg_ms".to_string(), Value::Float(avg_ms));
    Ok(vec![rec])
}

pub fn trace_route(host: &str) -> Result<String> {
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[("tracert", &["-h", "15", "-d"])]
    } else {
        &[
            ("traceroute", &["-m", "15"]),
            ("tracepath", &["-n"]),
        ]
    };

    for (bin, base_args) in candidates {
        if let Ok(out) = Command::new(bin).args(*base_args).arg(host).output() {
            let txt = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return Ok(txt.trim().to_string());
        }
    }
    bail!("Neither traceroute/tracepath nor tracert was found on PATH")
}

pub fn lookup_domain(domain: &str) -> Result<Vec<StreamRecord>> {
    let addr_spec = if domain.contains(':') {
        domain.to_string()
    } else {
        format!("{}:0", domain)
    };
    let addrs = addr_spec
        .to_socket_addrs()
        .with_context(|| format!("DNS lookup failed for '{}'", domain))?;

    let mut seen = BTreeSet::new();
    let mut records = Vec::new();
    for sa in addrs {
        let ip = sa.ip().to_string();
        if !seen.insert(ip.clone()) {
            continue;
        }
        let family = if sa.is_ipv4() { "IPv4" } else { "IPv6" };
        let mut rec = StreamRecord::new();
        rec.insert("domain".to_string(), Value::String(domain.to_string()));
        rec.insert("ip".to_string(), Value::String(ip));
        rec.insert("family".to_string(), Value::String(family.to_string()));
        records.push(rec);
    }
    Ok(records)
}

pub fn show_network_interfaces() -> Result<Vec<StreamRecord>> {
    #[cfg(unix)]
    {
        if let Ok(out) = Command::new("ip").args(["-o", "addr"]).output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                let mut records = Vec::new();
                for line in txt.lines() {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() >= 4 {
                        let iface = cols[1].trim_end_matches(':');
                        let family = if cols[2] == "inet" { "IPv4" } else { "IPv6" };
                        let ip = cols[3].split('/').next().unwrap_or(cols[3]);
                        let mut rec = StreamRecord::new();
                        rec.insert("interface".to_string(), Value::String(iface.to_string()));
                        rec.insert("ip".to_string(), Value::String(ip.to_string()));
                        rec.insert("family".to_string(), Value::String(family.to_string()));
                        rec.insert("status".to_string(), Value::String("up".to_string()));
                        records.push(rec);
                    }
                }
                if !records.is_empty() {
                    return Ok(records);
                }
            }
        }
        if let Ok(out) = Command::new("ifconfig").output() {
            let txt = String::from_utf8_lossy(&out.stdout);
            let mut records = Vec::new();
            let mut cur_iface = String::from("lo0");
            for line in txt.lines() {
                if !line.starts_with(char::is_whitespace) && line.contains(':') {
                    cur_iface = line.split(':').next().unwrap_or("unknown").trim().to_string();
                } else if let Some(rest) = line.trim().strip_prefix("inet ") {
                    let ip = rest.split_whitespace().next().unwrap_or("").to_string();
                    let mut rec = StreamRecord::new();
                    rec.insert("interface".to_string(), Value::String(cur_iface.clone()));
                    rec.insert("ip".to_string(), Value::String(ip));
                    rec.insert("family".to_string(), Value::String("IPv4".to_string()));
                    rec.insert("status".to_string(), Value::String("up".to_string()));
                    records.push(rec);
                }
            }
            return Ok(records);
        }
    }

    #[cfg(windows)]
    {
        if let Ok(out) = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "Get-NetIPAddress | Select-Object InterfaceAlias,IPAddress,AddressFamily | ConvertTo-Json -Compress",
            ])
            .output()
        {
            let txt = String::from_utf8_lossy(&out.stdout);
            if let Some(recs) = crate::engine::value::parse_records_from_json_str(&txt) {
                return Ok(recs);
            }
        }
    }

    Ok(Vec::new())
}

pub fn test_port(host: &str, port: u16) -> Result<Vec<StreamRecord>> {
    let addr = format!("{}:{}", host, port);
    let start = Instant::now();
    let mut reachable = false;
    let mut error = String::new();

    match addr.to_socket_addrs() {
        Ok(mut iter) => {
            if let Some(sa) = iter.next() {
                match TcpStream::connect_timeout(&sa, Duration::from_secs(3)) {
                    Ok(_) => reachable = true,
                    Err(e) => error = e.to_string(),
                }
            } else {
                error = "No resolved socket address".to_string();
            }
        }
        Err(e) => error = e.to_string(),
    }

    let elapsed_ms = (start.elapsed().as_secs_f64() * 100000.0).round() / 100.0;
    let mut rec = StreamRecord::new();
    rec.insert("host".to_string(), Value::String(host.to_string()));
    rec.insert("port".to_string(), Value::Int(port as i64));
    rec.insert("reachable".to_string(), Value::Bool(reachable));
    rec.insert("latency_ms".to_string(), Value::Float(elapsed_ms));
    rec.insert("error".to_string(), Value::String(error));
    Ok(vec![rec])
}

// ============================================================================
// 3. Identity, System & Power
// ============================================================================

pub fn show_current_user() -> String {
    if let Ok(u) = std::env::var("USER").or_else(|_| std::env::var("USERNAME")) {
        if !u.is_empty() {
            return u;
        }
    }
    Command::new("whoami")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn show_system_uptime() -> Result<Vec<StreamRecord>> {
    let sys = crate::builders::universal_os::get_system_info()?;
    let secs = sys
        .first()
        .and_then(|r| r.get("uptime_seconds"))
        .and_then(|v| v.as_int().ok())
        .unwrap_or(0);
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;

    let mut rec = StreamRecord::new();
    rec.insert("uptime_seconds".to_string(), Value::Int(secs));
    rec.insert(
        "human_uptime".to_string(),
        Value::String(format!("{}d {}h {}m", days, hours, mins)),
    );
    Ok(vec![rec])
}

pub fn show_kernel_version() -> String {
    #[cfg(unix)]
    if let Ok(out) = Command::new("uname").arg("-a").output() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

pub fn set_hostname(name: &str) -> Result<String> {
    #[cfg(unix)]
    {
        let out = Command::new("hostnamectl")
            .args(["set-hostname", name])
            .output()
            .or_else(|_| Command::new("hostname").arg(name).output())
            .context("Failed to change hostname")?;
        if !out.status.success() {
            bail!(
                "Failed to set hostname: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(format!("Hostname updated to '{}'", name))
    }
    #[cfg(windows)]
    {
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                &format!("Rename-Computer -NewName '{}' -Force", name.replace('\'', "''")),
            ])
            .output()
            .context("Failed to rename computer")?;
        if !out.status.success() {
            bail!(
                "Rename-Computer failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(format!("Hostname scheduled to change to '{}'", name))
    }
}

// ============================================================================
// 4. Built-in Pure-English Discovery (`how do i "<query>"`)
// ============================================================================

pub fn how_do_i(query: &str) -> String {
    let expanded = expand_discovery_terms(query);
    let mut scored: Vec<(i32, &crate::grammar::registry::CommandSpec)> = global_registry()
        .iter()
        .filter_map(|spec| {
            let hay = format!(
                "{} {} {} {:?}",
                spec.verb, spec.syntax, spec.description, spec.category
            )
            .to_ascii_lowercase();
            let mut score = 0i32;
            for term in &expanded {
                if spec.verb.to_ascii_lowercase().contains(term) {
                    score += 30;
                }
                if hay.contains(term) {
                    score += 12;
                }
            }
            if score > 0 {
                Some((score, spec))
            } else {
                None
            }
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.verb.cmp(b.1.verb)));
    scored.truncate(8);

    if scored.is_empty() {
        return format!(
            "No exact command match for '{}'. Try `hsb --studio` (Ctrl+P) to browse all commands.",
            query
        );
    }

    let mut out = format!("Hashbrowny Pure-English commands matching \"{}\":\n", query);
    for (_, spec) in scored {
        out.push_str(&format!(
            "  - {:<36} {}\n",
            spec.syntax, spec.description
        ));
    }
    out.trim_end().to_string()
}

fn expand_discovery_terms(query: &str) -> Vec<String> {
    let mut terms: BTreeSet<String> = BTreeSet::new();
    for raw in query.split_whitespace() {
        let w = raw.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase();
        if w.is_empty() {
            continue;
        }
        terms.insert(w.clone());
        let synonyms: &[&str] = match w.as_str() {
            "ping" => &["connection", "reachable", "host"],
            "diff" => &["compare", "files"],
            "chmod" | "perm" | "perms" => &["permissions"],
            "chown" => &["owner"],
            "stat" => &["details"],
            "du" => &["folder", "size"],
            "uniq" => &["duplicate", "unique"],
            "tac" => &["reverse"],
            "nl" => &["number"],
            "tr" => &["uppercase", "lowercase"],
            "cut" | "awk" => &["split", "column"],
            "paste" => &["join"],
            "dig" | "nslookup" | "dns" => &["lookup", "domain"],
            "ifconfig" | "ip" => &["network", "interfaces"],
            "whoami" => &["user"],
            "uname" => &["kernel"],
            "csv" | "excel" => &["spreadsheet"],
            "sql" | "db" | "sqlite" => &["database", "rows", "table"],
            "git" => &["repository", "branch", "commit", "changes"],
            "docker" | "podman" => &["container", "images"],
            "ssh" | "scp" => &["remote", "server", "servers"],
            "zip" | "tar" | "unzip" => &["compress", "extract"],
            "hash" | "checksum" => &["sha256", "hash"],
            "vault" | "keychain" | "password" => &["secret"],
            _ => &[],
        };
        for s in synonyms {
            terms.insert((*s).to_string());
        }
    }
    terms.into_iter().collect()
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.2} {}", val, UNITS[idx])
    }
}
