//! Phase 3 Extension Point: macOS Backend (`src/os/macos.rs`)
//!
//! Ready for Phase 3 plug-in of:
//! - Homebrew (`brew`) package management
//! - `launchd` (`launchctl`) daemon/agent service management
//! - `defaults` plist system preferences (`read_system_setting` / `write_system_setting`)
//! - `.app` bundle + Terminal launcher integration
//! Reuses `PosixProcessManager` for full UNIX job control & TTY handoff.

use crate::os::linux::PosixProcessManager;
use crate::os::{
    OsFamily, OsPlatform, PackageManager, ProcessManager, ServiceManager, ServiceStatus,
};
use anyhow::{bail, Result};

pub struct HomebrewPackageManager;

impl PackageManager for HomebrewPackageManager {
    fn backend_name(&self) -> &'static str {
        "brew"
    }

    fn install(&self, _package: &str) -> Result<i32> {
        bail!("Phase 3: Homebrew install backend planned for macOS target")
    }

    fn remove(&self, _package: &str) -> Result<i32> {
        bail!("Phase 3: Homebrew uninstall backend planned for macOS target")
    }

    fn search(&self, _query: &str) -> Result<String> {
        bail!("Phase 3: Homebrew search backend planned for macOS target")
    }
}

pub struct LaunchdServiceManager;

impl ServiceManager for LaunchdServiceManager {
    fn backend_name(&self) -> &'static str {
        "launchd"
    }

    fn status(&self, service: &str) -> Result<ServiceStatus> {
        Ok(ServiceStatus {
            name: service.to_string(),
            active: false,
            state_description: "phase3-stub".to_string(),
        })
    }

    fn start(&self, _service: &str) -> Result<i32> {
        bail!("Phase 3: launchctl start planned for macOS target")
    }

    fn stop(&self, _service: &str) -> Result<i32> {
        bail!("Phase 3: launchctl stop planned for macOS target")
    }

    fn restart(&self, _service: &str) -> Result<i32> {
        bail!("Phase 3: launchctl restart planned for macOS target")
    }
}

pub struct MacOsPlatform {
    process_mgr: PosixProcessManager,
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
            process_mgr: PosixProcessManager::new(),
            package_mgr: HomebrewPackageManager,
            service_mgr: LaunchdServiceManager,
        }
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

    fn read_system_setting(&self, _domain: &str, _key: &str) -> Result<Option<String>> {
        bail!("Phase 3: macOS `defaults read` planned for macOS target")
    }

    fn write_system_setting(&self, _domain: &str, _key: &str, _value: &str) -> Result<()> {
        bail!("Phase 3: macOS `defaults write` planned for macOS target")
    }

    fn delete_system_setting(&self, _domain: &str, _key: &str) -> Result<bool> {
        bail!("Phase 3: macOS `defaults delete` planned for macOS target")
    }
}
