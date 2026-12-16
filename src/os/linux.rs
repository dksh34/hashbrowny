//! Phase 1: Full Linux / POSIX OS Backend (`src/os/linux.rs`)
//!
//! Provides POSIX process group management, foreground TTY control (`tcsetpgrp`),
//! `WUNTRACED` job waiting for `Ctrl+Z`, Linux `/proc` inspection, native package
//! manager detection (`apt`, `dnf`, `pacman`, `zypper`, `apk`), and `systemd`
//! service management.

use crate::os::{
    OsFamily, OsPlatform, OsSignal, PackageManager, ProcessInfo, ProcessManager, ServiceManager,
    ServiceStatus, WaitOutcome,
};
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[cfg(unix)]
use nix::sys::signal::{self, SigHandler, Signal};
#[cfg(unix)]
use nix::sys::wait::{waitpid, WaitPidFlag, WaitStatus};
#[cfg(unix)]
use nix::unistd::{getpgrp, getpid, setpgid, tcsetpgrp, Pid};

pub struct PosixProcessManager {
    shell_pid: u32,
    shell_pgid: AtomicU32,
    #[cfg_attr(not(unix), allow(dead_code))]
    interactive_tty: AtomicBool,
}

impl Default for PosixProcessManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PosixProcessManager {
    pub fn new() -> Self {
        #[cfg(unix)]
        let (pid, pgid) = (getpid().as_raw() as u32, getpgrp().as_raw() as u32);
        #[cfg(not(unix))]
        let (pid, pgid) = (std::process::id(), std::process::id());

        Self {
            shell_pid: pid,
            shell_pgid: AtomicU32::new(pgid),
            interactive_tty: AtomicBool::new(false),
        }
    }

    #[cfg(unix)]
    fn to_nix_signal(sig: OsSignal) -> Signal {
        match sig {
            OsSignal::Interrupt => Signal::SIGINT,
            OsSignal::Terminate => Signal::SIGTERM,
            OsSignal::Kill => Signal::SIGKILL,
            OsSignal::Stop => Signal::SIGTSTP,
            OsSignal::Continue => Signal::SIGCONT,
        }
    }
}

impl ProcessManager for PosixProcessManager {
    fn shell_pid(&self) -> u32 {
        self.shell_pid
    }

    fn shell_pgid(&self) -> Option<u32> {
        Some(self.shell_pgid.load(Ordering::Relaxed))
    }

    fn init_interactive_shell_tty(&self) -> Result<()> {
        #[cfg(unix)]
        {
            use std::io::IsTerminal;
            if !std::io::stdin().is_terminal() {
                return Ok(());
            }

            // Ignore interactive job-control stop signals in the shell process itself
            // so the shell is never accidentally background-stopped when reclaiming TTY.
            unsafe {
                let _ = signal::signal(Signal::SIGTTOU, SigHandler::SigIgn);
                let _ = signal::signal(Signal::SIGTTIN, SigHandler::SigIgn);
                let _ = signal::signal(Signal::SIGTSTP, SigHandler::SigIgn);
                let _ = signal::signal(Signal::SIGQUIT, SigHandler::SigIgn);
            }

            let pid = getpid();
            // Put shell in its own process group if possible.
            let _ = setpgid(pid, pid);
            let pgid = getpgrp();
            self.shell_pgid.store(pgid.as_raw() as u32, Ordering::Relaxed);

            let stdin = std::io::stdin();
            let _ = tcsetpgrp(&stdin, pgid);
            self.interactive_tty.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn give_terminal_to(&self, pgid: u32) -> Result<()> {
        #[cfg(unix)]
        {
            if self.interactive_tty.load(Ordering::Relaxed) && pgid > 0 {
                let stdin = std::io::stdin();
                let _ = tcsetpgrp(&stdin, Pid::from_raw(pgid as i32));
            }
        }
        #[cfg(not(unix))]
        let _ = pgid;
        Ok(())
    }

    fn reclaim_terminal(&self) -> Result<()> {
        #[cfg(unix)]
        {
            if self.interactive_tty.load(Ordering::Relaxed) {
                let pgid = self.shell_pgid.load(Ordering::Relaxed);
                if pgid > 0 {
                    let stdin = std::io::stdin();
                    let _ = tcsetpgrp(&stdin, Pid::from_raw(pgid as i32));
                }
            }
        }
        Ok(())
    }

    fn send_signal(&self, target_pid: u32, process_group: bool, sig: OsSignal) -> Result<()> {
        #[cfg(unix)]
        {
            let nix_sig = Self::to_nix_signal(sig);
            let raw = if process_group {
                -(target_pid as i32)
            } else {
                target_pid as i32
            };
            signal::kill(Pid::from_raw(raw), nix_sig)
                .with_context(|| format!("Failed to send {:?} to pid {}", sig, raw))?;
        }
        #[cfg(not(unix))]
        let _ = (target_pid, process_group, sig);
        Ok(())
    }

    fn wait_foreground(&self, pid: u32, pgid: Option<u32>) -> Result<WaitOutcome> {
        #[cfg(unix)]
        {
            let target = Pid::from_raw(pid as i32);
            loop {
                match waitpid(target, Some(WaitPidFlag::WUNTRACED)) {
                    Ok(WaitStatus::Exited(_, code)) => return Ok(WaitOutcome::Exited(code)),
                    Ok(WaitStatus::Signaled(_, sig, _)) => {
                        return Ok(WaitOutcome::Signaled(128 + (sig as i32)))
                    }
                    Ok(WaitStatus::Stopped(_, sig)) => {
                        return Ok(WaitOutcome::Stopped(128 + (sig as i32)))
                    }
                    Ok(WaitStatus::Continued(_)) | Ok(WaitStatus::StillAlive) => continue,
                    #[allow(unreachable_patterns)]
                    Ok(_) => continue,
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(nix::errno::Errno::ECHILD) => {
                        let _ = pgid;
                        return Ok(WaitOutcome::Exited(0));
                    }
                    Err(e) => return Err(anyhow!("waitpid failed for pid {}: {}", pid, e)),
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (pid, pgid);
            Ok(WaitOutcome::Exited(0))
        }
    }

    fn try_wait_pid(&self, pid: u32) -> Result<WaitOutcome> {
        #[cfg(unix)]
        {
            let target = Pid::from_raw(pid as i32);
            match waitpid(target, Some(WaitPidFlag::WNOHANG | WaitPidFlag::WUNTRACED)) {
                Ok(WaitStatus::Exited(_, code)) => Ok(WaitOutcome::Exited(code)),
                Ok(WaitStatus::Signaled(_, sig, _)) => {
                    Ok(WaitOutcome::Signaled(128 + (sig as i32)))
                }
                Ok(WaitStatus::Stopped(_, sig)) => Ok(WaitOutcome::Stopped(128 + (sig as i32))),
                Ok(WaitStatus::StillAlive) | Ok(WaitStatus::Continued(_)) => {
                    Ok(WaitOutcome::StillRunning)
                }
                #[allow(unreachable_patterns)]
                Ok(_) => Ok(WaitOutcome::StillRunning),
                Err(nix::errno::Errno::ECHILD) => Ok(WaitOutcome::Exited(0)),
                Err(e) => Err(anyhow!("try_wait_pid failed for {}: {}", pid, e)),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Ok(WaitOutcome::Exited(0))
        }
    }

    fn list_processes(&self) -> Result<Vec<ProcessInfo>> {
        let mut out = Vec::new();
        if Path::new("/proc").is_dir() {
            for entry in fs::read_dir("/proc")? {
                let entry = match entry {
                    Ok(e) => e,
                    Err(_) => continue,
                };
                let fname = entry.file_name();
                let fname_str = fname.to_string_lossy();
                if let Ok(pid) = fname_str.parse::<u32>() {
                    let stat_path = entry.path().join("stat");
                    if let Ok(stat) = fs::read_to_string(stat_path) {
                        if let (Some(l), Some(r)) = (stat.find('('), stat.rfind(')')) {
                            let name = stat[l + 1..r].to_string();
                            let rest: Vec<&str> = stat[r + 1..].split_whitespace().collect();
                            let state = rest.first().copied().unwrap_or("?").to_string();
                            let pgid = rest.get(2).and_then(|s| s.parse::<u32>().ok());
                            let memory_bytes = read_proc_vm_rss_bytes(&entry.path());
                            out.push(ProcessInfo {
                                pid,
                                pgid,
                                name,
                                state,
                                memory_bytes,
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

pub struct LinuxPackageManager {
    backend: &'static str,
}

impl Default for LinuxPackageManager {
    fn default() -> Self {
        Self::detect()
    }
}

impl LinuxPackageManager {
    pub fn detect() -> Self {
        let candidates = [
            ("/usr/bin/apt-get", "apt"),
            ("/usr/bin/dnf", "dnf"),
            ("/usr/bin/pacman", "pacman"),
            ("/usr/bin/zypper", "zypper"),
            ("/sbin/apk", "apk"),
        ];
        for (path, name) in candidates {
            if Path::new(path).exists() {
                return Self { backend: name };
            }
        }
        Self { backend: "apt" }
    }
}

impl PackageManager for LinuxPackageManager {
    fn backend_name(&self) -> &'static str {
        self.backend
    }

    fn install(&self, package: &str) -> Result<i32> {
        let status = match self.backend {
            "dnf" => Command::new("sudo").args(["dnf", "install", "-y", package]).status()?,
            "pacman" => Command::new("sudo")
                .args(["pacman", "-S", "--noconfirm", package])
                .status()?,
            "zypper" => Command::new("sudo")
                .args(["zypper", "install", "-y", package])
                .status()?,
            "apk" => Command::new("sudo").args(["apk", "add", package]).status()?,
            _ => Command::new("sudo")
                .args(["apt-get", "install", "-y", package])
                .status()?,
        };
        Ok(status.code().unwrap_or(1))
    }

    fn remove(&self, package: &str) -> Result<i32> {
        let status = match self.backend {
            "dnf" => Command::new("sudo").args(["dnf", "remove", "-y", package]).status()?,
            "pacman" => Command::new("sudo")
                .args(["pacman", "-R", "--noconfirm", package])
                .status()?,
            "zypper" => Command::new("sudo")
                .args(["zypper", "remove", "-y", package])
                .status()?,
            "apk" => Command::new("sudo").args(["apk", "del", package]).status()?,
            _ => Command::new("sudo")
                .args(["apt-get", "remove", "-y", package])
                .status()?,
        };
        Ok(status.code().unwrap_or(1))
    }

    fn search(&self, query: &str) -> Result<String> {
        let output = match self.backend {
            "dnf" => Command::new("dnf").args(["search", query]).output()?,
            "pacman" => Command::new("pacman").args(["-Ss", query]).output()?,
            "zypper" => Command::new("zypper").args(["search", query]).output()?,
            "apk" => Command::new("apk").args(["search", query]).output()?,
            _ => Command::new("apt-cache").args(["search", query]).output()?,
        };
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

pub struct SystemdServiceManager;

impl ServiceManager for SystemdServiceManager {
    fn backend_name(&self) -> &'static str {
        "systemd"
    }

    fn status(&self, service: &str) -> Result<ServiceStatus> {
        let out = Command::new("systemctl")
            .args(["is-active", service])
            .output()
            .context("Failed to execute systemctl")?;
        let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(ServiceStatus {
            name: service.to_string(),
            active: state == "active",
            state_description: if state.is_empty() {
                "unknown".to_string()
            } else {
                state
            },
        })
    }

    fn start(&self, service: &str) -> Result<i32> {
        let st = Command::new("sudo")
            .args(["systemctl", "start", service])
            .status()?;
        Ok(st.code().unwrap_or(1))
    }

    fn stop(&self, service: &str) -> Result<i32> {
        let st = Command::new("sudo")
            .args(["systemctl", "stop", service])
            .status()?;
        Ok(st.code().unwrap_or(1))
    }

    fn restart(&self, service: &str) -> Result<i32> {
        let st = Command::new("sudo")
            .args(["systemctl", "restart", service])
            .status()?;
        Ok(st.code().unwrap_or(1))
    }
}

pub struct LinuxPlatform {
    process_mgr: PosixProcessManager,
    package_mgr: LinuxPackageManager,
    service_mgr: SystemdServiceManager,
}

impl Default for LinuxPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxPlatform {
    pub fn new() -> Self {
        Self {
            process_mgr: PosixProcessManager::new(),
            package_mgr: LinuxPackageManager::detect(),
            service_mgr: SystemdServiceManager,
        }
    }
}

impl OsPlatform for LinuxPlatform {
    fn family(&self) -> OsFamily {
        OsFamily::Linux
    }

    fn name(&self) -> &'static str {
        "linux"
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
        // On Linux desktop/server, support gsettings or /proc/sys sysctl lookups cleanly.
        if domain == "sysctl" {
            let path = format!("/proc/sys/{}", key.replace('.', "/"));
            if Path::new(&path).exists() {
                return Ok(Some(fs::read_to_string(path)?.trim().to_string()));
            }
            return Ok(None);
        }
        let out = Command::new("gsettings").args(["get", domain, key]).output();
        match out {
            Ok(o) if o.status.success() => {
                Ok(Some(String::from_utf8_lossy(&o.stdout).trim().to_string()))
            }
            _ => Ok(None),
        }
    }

    fn write_system_setting(&self, domain: &str, key: &str, value: &str) -> Result<()> {
        let status = Command::new("gsettings")
            .args(["set", domain, key, value])
            .status()
            .context("Failed to run gsettings")?;
        if !status.success() {
            return Err(anyhow!("gsettings failed with status {}", status));
        }
        Ok(())
    }

    fn delete_system_setting(&self, domain: &str, key: &str) -> Result<bool> {
        let status = Command::new("gsettings")
            .args(["reset", domain, key])
            .status();
        Ok(matches!(status, Ok(s) if s.success()))
    }
}

fn read_proc_vm_rss_bytes(proc_dir: &Path) -> u64 {
    let status_path = proc_dir.join("status");
    let Ok(content) = fs::read_to_string(status_path) else {
        return 0;
    };
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            if let Some(kb_str) = rest.split_whitespace().next() {
                if let Ok(kb) = kb_str.parse::<u64>() {
                    return kb.saturating_mul(1024);
                }
            }
        }
    }
    0
}
