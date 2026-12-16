//! Phase 2 Extension Point: Windows Backend (`src/os/windows.rs`)
//!
//! Ready for Phase 2 plug-in of:
//! - Structured PowerShell-compatible object pipelines (`supports_structured_object_pipeline() -> true`)
//! - Windows Registry (`HKCU` / `HKLM`) via `read_system_setting` / `write_system_setting`
//! - Windows Service Control Manager (`sc.exe` / Win32 Services API)
//! - `winget` package management and `.msi` installer packaging

use crate::os::{
    OsFamily, OsPlatform, OsSignal, PackageManager, ProcessInfo, ProcessManager, ServiceManager,
    ServiceStatus, WaitOutcome,
};
use anyhow::{bail, Result};

pub struct WindowsProcessManager;

impl ProcessManager for WindowsProcessManager {
    fn shell_pid(&self) -> u32 {
        std::process::id()
    }

    fn shell_pgid(&self) -> Option<u32> {
        None
    }

    fn init_interactive_shell_tty(&self) -> Result<()> {
        Ok(())
    }

    fn give_terminal_to(&self, _pgid: u32) -> Result<()> {
        Ok(())
    }

    fn reclaim_terminal(&self) -> Result<()> {
        Ok(())
    }

    fn send_signal(&self, _target_pid: u32, _process_group: bool, _signal: OsSignal) -> Result<()> {
        bail!("Windows JobObject / GenerateConsoleCtrlEvent support planned for Phase 2")
    }

    fn wait_foreground(&self, _pid: u32, _pgid: Option<u32>) -> Result<WaitOutcome> {
        Ok(WaitOutcome::Exited(0))
    }

    fn try_wait_pid(&self, _pid: u32) -> Result<WaitOutcome> {
        Ok(WaitOutcome::Exited(0))
    }

    fn list_processes(&self) -> Result<Vec<ProcessInfo>> {
        Ok(Vec::new())
    }
}

pub struct WingetPackageManager;

impl PackageManager for WingetPackageManager {
    fn backend_name(&self) -> &'static str {
        "winget"
    }

    fn install(&self, _package: &str) -> Result<i32> {
        bail!("Phase 2: winget install backend not active on this host")
    }

    fn remove(&self, _package: &str) -> Result<i32> {
        bail!("Phase 2: winget uninstall backend not active on this host")
    }

    fn search(&self, _query: &str) -> Result<String> {
        bail!("Phase 2: winget search backend not active on this host")
    }
}

pub struct WindowsServiceManager;

impl ServiceManager for WindowsServiceManager {
    fn backend_name(&self) -> &'static str {
        "windows-scm"
    }

    fn status(&self, service: &str) -> Result<ServiceStatus> {
        Ok(ServiceStatus {
            name: service.to_string(),
            active: false,
            state_description: "phase2-stub".to_string(),
        })
    }

    fn start(&self, _service: &str) -> Result<i32> {
        bail!("Phase 2: Windows Service Control Manager not active on this host")
    }

    fn stop(&self, _service: &str) -> Result<i32> {
        bail!("Phase 2: Windows Service Control Manager not active on this host")
    }

    fn restart(&self, _service: &str) -> Result<i32> {
        bail!("Phase 2: Windows Service Control Manager not active on this host")
    }
}

pub struct WindowsPlatform {
    process_mgr: WindowsProcessManager,
    package_mgr: WingetPackageManager,
    service_mgr: WindowsServiceManager,
}

impl Default for WindowsPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsPlatform {
    pub fn new() -> Self {
        Self {
            process_mgr: WindowsProcessManager,
            package_mgr: WingetPackageManager,
            service_mgr: WindowsServiceManager,
        }
    }
}

impl OsPlatform for WindowsPlatform {
    fn family(&self) -> OsFamily {
        OsFamily::Windows
    }

    fn name(&self) -> &'static str {
        "windows"
    }

    fn supports_structured_object_pipeline(&self) -> bool {
        true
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

    fn read_system_setting(&self, _domain: &str, _key: &str) -> Result<Option<String>> {
        bail!("Phase 2: Windows Registry reader not active on this host")
    }

    fn write_system_setting(&self, _domain: &str, _key: &str, _value: &str) -> Result<()> {
        bail!("Phase 2: Windows Registry writer not active on this host")
    }
}
