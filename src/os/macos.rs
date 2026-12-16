//! Phase 3: Full macOS OS Backend (`src/os/macos.rs`)
//!
//! Provides complete macOS parity:
//! - `MacOsProcessManager`: delegates POSIX process groups (`setpgid`), `tcsetpgrp`
//!   TTY handoff, and signals to `PosixProcessManager`, and implements macOS process
//!   enumeration (`ps -axo pid=,pgid=,rss=,state=,comm=`) with RSS `memory_bytes`.
//! - `HomebrewPackageManager`: wraps `brew` (`install`, `remove`, `search`, `update`,
//!   `upgrade`, `list`) with Apple Silicon (`/opt/homebrew/bin/brew`) + Intel
//!   (`/usr/local/bin/brew`) auto-detection and clear missing-Homebrew diagnostics.
//! - `LaunchdServiceManager`: wraps `launchctl` (`bootstrap`, `bootout`, `kickstart`,
//!   `print`, `list`) across user `~/Library/LaunchAgents` and system `/Library/LaunchDaemons`.
//! - `MacOsPlatform`: typed `defaults` (`read`, `write` with `-bool`/`-int`/`-float`/`-string`,
//!   `delete`) for macOS preferences (`com.apple.dock`, `NSGlobalDomain`, etc.).

use crate::os::linux::PosixProcessManager;
use crate::os::{
    OsFamily, OsPlatform, OsSignal, PackageManager, ProcessInfo, ProcessManager, ServiceManager,
    ServiceStatus, WaitOutcome,
};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct MacOsProcessManager {
    posix: PosixProcessManager,
}

impl Default for MacOsProcessManager {
    fn default() -> Self {
        Self::new()
    }
}

impl MacOsProcessManager {
    pub fn new() -> Self {
        Self {
            posix: PosixProcessManager::new(),
        }
    }
}

/// Parses `ps -axo pid=,pgid=,rss=,state=,comm=` output into [`ProcessInfo`] records.
/// Handles executable paths containing spaces (e.g., `/Applications/Google Chrome.app/...`).
pub fn parse_macos_ps_output(raw: &str) -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.splitn(5, char::is_whitespace);
        let Some(pid_s) = iter.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        // Skip empty whitespace runs between fixed-width `ps` columns cleanly
        let tokens: Vec<&str> = collect_head_columns(trimmed, 4);
        if tokens.len() < 5 {
            let _ = pid_s;
            continue;
        }
        let Ok(pid) = tokens[0].parse::<u32>() else {
            continue;
        };
        let pgid = tokens[1].parse::<u32>().ok();
        let rss_kb = tokens[2].parse::<u64>().unwrap_or(0);
        let state = tokens[3].to_string();
        let comm_full = tokens[4].trim();
        let name = Path::new(comm_full)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(comm_full)
            .to_string();

        out.push(ProcessInfo {
            pid,
            pgid,
            name,
            state,
            memory_bytes: rss_kb.saturating_mul(1024),
        });
    }
    out
}

fn collect_head_columns(line: &str, head_count: usize) -> Vec<&str> {
    let mut cols = Vec::with_capacity(head_count + 1);
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && cols.len() < head_count {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        cols.push(&line[start..i]);
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() {
        cols.push(&line[i..]);
    }
    cols
}

impl ProcessManager for MacOsProcessManager {
    fn shell_pid(&self) -> u32 {
        self.posix.shell_pid()
    }

    fn shell_pgid(&self) -> Option<u32> {
        self.posix.shell_pgid()
    }

    fn init_interactive_shell_tty(&self) -> Result<()> {
        self.posix.init_interactive_shell_tty()
    }

    fn give_terminal_to(&self, pgid: u32) -> Result<()> {
        self.posix.give_terminal_to(pgid)
    }

    fn reclaim_terminal(&self) -> Result<()> {
        self.posix.reclaim_terminal()
    }

    fn send_signal(&self, target_pid: u32, process_group: bool, signal: OsSignal) -> Result<()> {
        self.posix.send_signal(target_pid, process_group, signal)
    }

    fn wait_foreground(&self, pid: u32, pgid: Option<u32>) -> Result<WaitOutcome> {
        self.posix.wait_foreground(pid, pgid)
    }

    fn try_wait_pid(&self, pid: u32) -> Result<WaitOutcome> {
        self.posix.try_wait_pid(pid)
    }

    fn list_processes(&self) -> Result<Vec<ProcessInfo>> {
        let ps_bin = std::env::var("HSB_PS_BIN")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "ps".to_string());
        let out = Command::new(&ps_bin)
            .args(["-axo", "pid=,pgid=,rss=,state=,comm="])
            .output()
            .with_context(|| format!("Failed to execute '{}' for macOS process list", ps_bin))?;
        if !out.status.success() {
            bail!(
                "'{}' failed with status {}",
                ps_bin,
                out.status.code().unwrap_or(1)
            );
        }
        Ok(parse_macos_ps_output(&String::from_utf8_lossy(&out.stdout)))
    }
}

pub struct HomebrewPackageManager;

impl HomebrewPackageManager {
    pub fn resolve_brew_binary() -> Result<PathBuf> {
        if let Some(custom) = std::env::var_os("HSB_BREW_BIN").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(custom);
            if p.is_file() {
                return Ok(p);
            }
            bail!("Configured HSB_BREW_BIN '{}' does not exist", p.display());
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let cand = dir.join("brew");
                if cand.is_file() {
                    return Ok(cand);
                }
            }
        }
        for fallback in ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"] {
            let p = Path::new(fallback);
            if p.is_file() {
                return Ok(p.to_path_buf());
            }
        }
        bail!(
            "Homebrew (`brew`) is not installed. Install it from https://brew.sh or set HSB_BREW_BIN."
        )
    }

    pub fn update(&self) -> Result<i32> {
        let brew = Self::resolve_brew_binary()?;
        let st = Command::new(&brew)
            .arg("update")
            .status()
            .context("Failed to execute brew update")?;
        Ok(st.code().unwrap_or(1))
    }

    pub fn upgrade(&self, package: Option<&str>) -> Result<i32> {
        let brew = Self::resolve_brew_binary()?;
        let mut cmd = Command::new(&brew);
        cmd.arg("upgrade");
        if let Some(pkg) = package {
            cmd.arg(pkg);
        }
        let st = cmd.status().context("Failed to execute brew upgrade")?;
        Ok(st.code().unwrap_or(1))
    }

    pub fn list(&self) -> Result<Vec<String>> {
        let brew = Self::resolve_brew_binary()?;
        let out = Command::new(&brew)
            .args(["list", "--versions"])
            .output()
            .context("Failed to execute brew list --versions")?;
        if !out.status.success() {
            bail!(
                "brew list failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect())
    }
}

impl PackageManager for HomebrewPackageManager {
    fn backend_name(&self) -> &'static str {
        "brew"
    }

    fn install(&self, package: &str) -> Result<i32> {
        let brew = Self::resolve_brew_binary()?;
        let st = Command::new(&brew)
            .args(["install", package])
            .status()
            .context("Failed to execute brew install")?;
        Ok(st.code().unwrap_or(1))
    }

    fn remove(&self, package: &str) -> Result<i32> {
        let brew = Self::resolve_brew_binary()?;
        let st = Command::new(&brew)
            .args(["uninstall", package])
            .status()
            .context("Failed to execute brew uninstall")?;
        Ok(st.code().unwrap_or(1))
    }

    fn search(&self, query: &str) -> Result<String> {
        let brew = Self::resolve_brew_binary()?;
        let out = Command::new(&brew)
            .args(["search", query])
            .output()
            .context("Failed to execute brew search")?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

pub struct LaunchdServiceManager;

impl LaunchdServiceManager {
    fn launchctl_bin() -> String {
        std::env::var("HSB_LAUNCHCTL_BIN")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "launchctl".to_string())
    }

    fn current_uid() -> u32 {
        #[cfg(unix)]
        {
            unsafe { libc::geteuid() }
        }
        #[cfg(not(unix))]
        {
            501
        }
    }

    /// Resolves `(domain, optional_plist_path)` across `~/Library/LaunchAgents`,
    /// `/Library/LaunchAgents`, `/Library/LaunchDaemons`, and `/System/Library/LaunchDaemons`.
    fn resolve_target(service: &str) -> (String, Option<PathBuf>) {
        let plist_name = if service.ends_with(".plist") {
            service.to_string()
        } else {
            format!("{}.plist", service)
        };
        let gui_domain = format!("gui/{}", Self::current_uid());

        if let Some(home) = dirs::home_dir() {
            let user_agent = home.join("Library/LaunchAgents").join(&plist_name);
            if user_agent.is_file() {
                return (gui_domain, Some(user_agent));
            }
        }
        let local_agent = PathBuf::from("/Library/LaunchAgents").join(&plist_name);
        if local_agent.is_file() {
            return (gui_domain, Some(local_agent));
        }
        for sys_dir in ["/Library/LaunchDaemons", "/System/Library/LaunchDaemons"] {
            let p = Path::new(sys_dir).join(&plist_name);
            if p.is_file() {
                return ("system".to_string(), Some(p));
            }
        }

        (gui_domain, None)
    }

    pub fn list(&self) -> Result<Vec<ServiceStatus>> {
        let out = Command::new(Self::launchctl_bin())
            .arg("list")
            .output()
            .context("Failed to execute launchctl list")?;
        if !out.status.success() {
            bail!(
                "launchctl list failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let mut rows = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 3 {
                let active = cols[0] != "-";
                let label = cols[2..].join(" ");
                rows.push(ServiceStatus {
                    name: label,
                    active,
                    state_description: if active {
                        format!("active (pid {})", cols[0])
                    } else {
                        format!("stopped (last status {})", cols[1])
                    },
                });
            }
        }
        Ok(rows)
    }
}

/// Parses `launchctl list` tabular output (`PID\tStatus\tLabel`) for a given service label.
pub fn parse_launchctl_list(raw: &str, service: &str) -> ServiceStatus {
    let target = service.trim_end_matches(".plist");
    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 3 {
            let label = cols[2..].join(" ");
            if label == target || label.ends_with(&format!(".{}", target)) {
                let active = cols[0] != "-";
                return ServiceStatus {
                    name: label,
                    active,
                    state_description: if active {
                        format!("active (pid {})", cols[0])
                    } else {
                        format!("inactive (status {})", cols[1])
                    },
                };
            }
        }
    }
    ServiceStatus {
        name: service.to_string(),
        active: false,
        state_description: "not-loaded".to_string(),
    }
}

impl ServiceManager for LaunchdServiceManager {
    fn backend_name(&self) -> &'static str {
        "launchd"
    }

    fn status(&self, service: &str) -> Result<ServiceStatus> {
        let bin = Self::launchctl_bin();
        let (domain, _) = Self::resolve_target(service);
        let label = service.trim_end_matches(".plist");
        let target = format!("{}/{}", domain, label);

        if let Ok(out) = Command::new(&bin).args(["print", &target]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let running = text.contains("state = running") || text.contains("pid = ");
                return Ok(ServiceStatus {
                    name: label.to_string(),
                    active: running,
                    state_description: if running {
                        "active".to_string()
                    } else {
                        "loaded (inactive)".to_string()
                    },
                });
            }
        }

        let list_out = Command::new(&bin)
            .arg("list")
            .output()
            .context("Failed to execute launchctl list")?;
        Ok(parse_launchctl_list(
            &String::from_utf8_lossy(&list_out.stdout),
            service,
        ))
    }

    fn start(&self, service: &str) -> Result<i32> {
        let bin = Self::launchctl_bin();
        let (domain, plist_opt) = Self::resolve_target(service);
        let st = if let Some(plist) = plist_opt {
            Command::new(&bin)
                .args(["bootstrap", &domain])
                .arg(plist)
                .status()
                .context("Failed to execute launchctl bootstrap")?
        } else {
            let label = service.trim_end_matches(".plist");
            Command::new(&bin)
                .args(["kickstart", "-k", &format!("{}/{}", domain, label)])
                .status()
                .context("Failed to execute launchctl kickstart")?
        };
        Ok(st.code().unwrap_or(1))
    }

    fn stop(&self, service: &str) -> Result<i32> {
        let bin = Self::launchctl_bin();
        let (domain, plist_opt) = Self::resolve_target(service);
        let mut cmd = Command::new(&bin);
        cmd.args(["bootout", &domain]);
        if let Some(plist) = plist_opt {
            cmd.arg(plist);
        } else {
            let label = service.trim_end_matches(".plist");
            cmd.arg(format!("{}/{}", domain, label));
        }
        let st = cmd.status().context("Failed to execute launchctl bootout")?;
        Ok(st.code().unwrap_or(1))
    }

    fn restart(&self, service: &str) -> Result<i32> {
        let bin = Self::launchctl_bin();
        let (domain, _) = Self::resolve_target(service);
        let label = service.trim_end_matches(".plist");
        let st = Command::new(&bin)
            .args(["kickstart", "-k", &format!("{}/{}", domain, label)])
            .status()
            .context("Failed to execute launchctl kickstart")?;
        Ok(st.code().unwrap_or(1))
    }
}

pub struct MacOsPlatform {
    process_mgr: MacOsProcessManager,
    package_mgr: HomebrewPackageManager,
    service_mgr: LaunchdServiceManager,
}

impl Default for MacOsPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl MacOsPlatform {
    pub fn new() -> Self {
        Self {
            process_mgr: MacOsProcessManager::new(),
            package_mgr: HomebrewPackageManager,
            service_mgr: LaunchdServiceManager,
        }
    }

    fn defaults_bin() -> String {
        std::env::var("HSB_DEFAULTS_BIN")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "defaults".to_string())
    }
}

impl OsPlatform for MacOsPlatform {
    fn family(&self) -> OsFamily {
        OsFamily::MacOs
    }

    fn name(&self) -> &'static str {
        "macos"
    }

    fn process_manager(&self) -> &dyn ProcessManager {
        &self.process_mgr
    }

    fn package_manager(&self) -> &dyn PackageManager {
        &self.package_mgr
    }

    fn service_manager(&self) -> &dyn ServiceManager {
        &self.service_mgr
    }

    fn read_system_setting(&self, domain: &str, key: &str) -> Result<Option<String>> {
        let out = Command::new(Self::defaults_bin())
            .args(["read", domain, key])
            .output()
            .context("Failed to execute macOS `defaults read`")?;
        if out.status.success() {
            Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string()))
        } else {
            Ok(None)
        }
    }

    fn write_system_setting(&self, domain: &str, key: &str, value: &str) -> Result<()> {
        let trimmed = value.trim();
        let (type_flag, normalized_val): (&str, String) =
            if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false") {
                ("-bool", trimmed.to_ascii_lowercase())
            } else if trimmed.parse::<i64>().is_ok() {
                ("-int", trimmed.to_string())
            } else if trimmed.parse::<f64>().is_ok() {
                ("-float", trimmed.to_string())
            } else {
                ("-string", value.to_string())
            };

        let st = Command::new(Self::defaults_bin())
            .args(["write", domain, key, type_flag, &normalized_val])
            .status()
            .context("Failed to execute macOS `defaults write`")?;
        if !st.success() {
            bail!(
                "defaults write {} {} failed with status {}",
                domain,
                key,
                st.code().unwrap_or(1)
            );
        }
        Ok(())
    }

    fn delete_system_setting(&self, domain: &str, key: &str) -> Result<bool> {
        let st = Command::new(Self::defaults_bin())
            .args(["delete", domain, key])
            .status()
            .context("Failed to execute macOS `defaults delete`")?;
        Ok(st.success())
    }
}
