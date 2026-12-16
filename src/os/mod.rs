//! Extensible Cross-Platform OS Abstraction Layer (`src/os/`)
//!
//! Defines clean trait boundaries so Phase 1 (Linux/POSIX), Phase 2 (Windows:
//! PowerShell object pipelines, Registry, Windows Services, winget), and
//! Phase 3 (macOS: Homebrew, launchctl, defaults, .app bundles) share a unified
//! execution engine without platform-specific leakage.

pub mod linux;
pub mod macos;
pub mod windows;

use crate::engine::value::Value;
use anyhow::Result;
use std::collections::BTreeMap;

/// High-level OS family identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsFamily {
    Linux,
    Windows,
    MacOs,
    OtherPosix,
}

/// Process information snapshot returned by [`ProcessManager`].
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub pgid: Option<u32>,
    pub name: String,
    pub state: String,
    pub memory_bytes: u64,
}

/// Wait outcome for foreground or polled child processes / process groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    Exited(i32),
    Signaled(i32),
    Stopped(i32),
    StillRunning,
}

/// Service runtime status returned by [`ServiceManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    pub name: String,
    pub active: bool,
    pub state_description: String,
}

/// Structured object representation for Phase 2+ object pipelines
/// (PowerShell object streams, `get processes`, `show open ports`, JSON APIs)
/// while remaining 100% compatible with POSIX byte/line streams.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamObject {
    Bytes(Vec<u8>),
    TextLine(String),
    Record(BTreeMap<String, Value>),
}

/// Abstracts process group creation, signal delivery, and foreground TTY handoff.
pub trait ProcessManager: Send + Sync {
    /// Returns the shell's own process ID.
    fn shell_pid(&self) -> u32;

    /// Returns the shell's own process group ID (if POSIX job control is active).
    fn shell_pgid(&self) -> Option<u32>;

    /// Initializes interactive shell TTY job control (ignoring job-control stop
    /// signals on the shell itself and claiming the controlling terminal).
    fn init_interactive_shell_tty(&self) -> Result<()>;

    /// Hands the controlling terminal foreground process group to `pgid`.
    /// Crucial for interactive full-screen programs such as `nvim`, `htop`, or `less`.
    fn give_terminal_to(&self, pgid: u32) -> Result<()>;

    /// Reclaims the controlling terminal back to the `hsb` shell after a foreground
    /// job exits or stops (`Ctrl+Z`).
    fn reclaim_terminal(&self) -> Result<()>;

    /// Sends an OS signal (or Windows equivalent termination/ctrl event) to a process or group.
    fn send_signal(&self, target_pid: u32, process_group: bool, signal: OsSignal) -> Result<()>;

    /// Waits for a foreground process or process group, returning when it exits or stops (`Ctrl+Z`).
    fn wait_foreground(&self, pid: u32, pgid: Option<u32>) -> Result<WaitOutcome>;

    /// Non-blocking poll of a background process to reap completed jobs.
    fn try_wait_pid(&self, pid: u32) -> Result<WaitOutcome>;

    /// Lists running OS processes (used by structured English process queries).
    fn list_processes(&self) -> Result<Vec<ProcessInfo>>;

    /// Registers a spawned child PID into a platform job/process group (used by Windows Job Objects).
    fn register_child_in_job(&self, _job_key: u32, _pid: u32) -> Result<()> {
        Ok(())
    }
}

/// Cross-platform logical signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsSignal {
    Interrupt, // SIGINT / Ctrl+C
    Terminate, // SIGTERM
    Kill,      // SIGKILL
    Stop,      // SIGTSTP / Ctrl+Z
    Continue,  // SIGCONT
}

/// Abstracts native system package managers:
/// - Phase 1 (Linux): `apt`, `dnf`, `pacman`, `apk`, `zypper`
/// - Phase 2 (Windows): `winget`, `choco`
/// - Phase 3 (macOS): `brew`
pub trait PackageManager: Send + Sync {
    /// Name of the detected native package backend (e.g. `"apt"`, `"dnf"`, `"winget"`, `"brew"`).
    fn backend_name(&self) -> &'static str;

    /// Installs a package by name.
    fn install(&self, package: &str) -> Result<i32>;

    /// Removes a package by name.
    fn remove(&self, package: &str) -> Result<i32>;

    /// Searches packages matching `query`.
    fn search(&self, query: &str) -> Result<String>;
}

/// Abstracts native OS service/daemon managers:
/// - Phase 1 (Linux): `systemd` (`systemctl`)
/// - Phase 2 (Windows): Windows Service Control Manager (`sc.exe` / Win32 Services API)
/// - Phase 3 (macOS): `launchd` (`launchctl`)
pub trait ServiceManager: Send + Sync {
    /// Name of the service manager backend (e.g. `"systemd"`, `"scm"`, `"launchd"`).
    fn backend_name(&self) -> &'static str;

    /// Queries the status of a system/user service.
    fn status(&self, service: &str) -> Result<ServiceStatus>;

    /// Starts a service.
    fn start(&self, service: &str) -> Result<i32>;

    /// Stops a service.
    fn stop(&self, service: &str) -> Result<i32>;

    /// Restarts a service.
    fn restart(&self, service: &str) -> Result<i32>;
}

/// Root OS abstraction bundle injected into the Hashbrowny execution engine.
pub trait OsPlatform: Send + Sync {
    fn family(&self) -> OsFamily;
    fn name(&self) -> &'static str;
    fn supports_posix_byte_streams(&self) -> bool {
        true
    }
    fn supports_structured_object_pipeline(&self) -> bool {
        true
    }
    fn process_manager(&self) -> &dyn ProcessManager;
    fn package_manager(&self) -> &dyn PackageManager;
    fn service_manager(&self) -> &dyn ServiceManager;

    /// Hook for Windows Registry / macOS `defaults` / Linux settings key-value configuration.
    fn read_system_setting(&self, domain: &str, key: &str) -> Result<Option<String>>;
    fn write_system_setting(&self, domain: &str, key: &str, value: &str) -> Result<()>;
    fn delete_system_setting(&self, _domain: &str, _key: &str) -> Result<bool> {
        Ok(false)
    }
}

/// Constructs the active host OS platform implementation.
pub fn current_platform() -> Box<dyn OsPlatform> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxPlatform::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacOsPlatform::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsPlatform::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Box::new(linux::LinuxPlatform::new())
    }
}
