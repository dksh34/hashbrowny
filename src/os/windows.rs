//! Phase 2: Windows OS Backend (`src/os/windows.rs`)
//!
//! Provides native Windows implementations for:
//! - Win32 Job Objects (`CreateJobObjectW`, `SetInformationJobObject`, `AssignProcessToJobObject`, `TerminateJobObject`)
//! - Console signal handling (`SetConsoleCtrlHandler`, `GenerateConsoleCtrlEvent` for `CTRL_C_EVENT` / `CTRL_BREAK_EVENT`)
//! - Process enumeration with real Working Set memory (`CreateToolhelp32Snapshot` + `K32GetProcessMemoryInfo`)
//! - Native Windows Registry (`winreg`: `HKCU`, `HKLM`, `HKCR`, `HKU`)
//! - Windows Service Control Manager (`OpenSCManagerW` / `QueryServiceStatus` + `sc.exe`)
//! - `winget` package management

use crate::os::{
    OsFamily, OsPlatform, OsSignal, PackageManager, ProcessInfo, ProcessManager, ServiceManager,
    ServiceStatus, WaitOutcome,
};
#[cfg(windows)]
use anyhow::anyhow;
#[cfg(not(windows))]
use anyhow::bail;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Global Ctrl+C flag updated by Win32 `SetConsoleCtrlHandler`.
static WIN_CTRL_SIGNALED: AtomicBool = AtomicBool::new(false);

pub struct WindowsProcessManager {
    shell_pid: u32,
    /// Maps a primary child PID / job key to an open Win32 Job Object `HANDLE` (`isize`).
    jobs: Mutex<HashMap<u32, isize>>,
}

impl Default for WindowsProcessManager {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsProcessManager {
    pub fn new() -> Self {
        Self {
            shell_pid: std::process::id(),
            jobs: Mutex::new(HashMap::new()),
        }
    }

    /// Returns whether `SetConsoleCtrlHandler` captured a Ctrl+C / Ctrl+Break event
    /// and resets the flag.
    pub fn take_ctrl_signaled() -> bool {
        WIN_CTRL_SIGNALED.swap(false, Ordering::SeqCst)
    }

    /// Creates (if needed) a Win32 Job Object keyed by `job_key` with
    /// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and assigns `pid` to it.
    pub fn assign_pid_to_job(&self, job_key: u32, pid: u32) -> Result<()> {
        #[cfg(windows)]
        {
            use std::mem::{size_of, zeroed};
            use std::ptr;
            use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            };
            use windows_sys::Win32::System::Threading::{
                OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
            };

            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| anyhow!("Windows job table poisoned"))?;

            let job_handle: HANDLE = if let Some(&existing) = guard.get(&job_key) {
                existing as HANDLE
            } else {
                let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
                if job.is_null() {
                    return Err(anyhow!(
                        "CreateJobObjectW failed: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = unsafe {
                    SetInformationJobObject(
                        job,
                        JobObjectExtendedLimitInformation,
                        &info as *const _ as *const _,
                        size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    )
                };
                if ok == 0 {
                    unsafe {
                        CloseHandle(job);
                    }
                    return Err(anyhow!(
                        "SetInformationJobObject failed: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                guard.insert(job_key, job as isize);
                job
            };

            let proc_handle =
                unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
            if !proc_handle.is_null() {
                unsafe {
                    let _ = AssignProcessToJobObject(job_handle, proc_handle);
                    CloseHandle(proc_handle);
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (job_key, pid, &self.jobs);
        }
        Ok(())
    }

    /// Closes and releases a tracked Job Object handle once the job completes.
    pub fn release_job(&self, job_key: u32) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
            if let Ok(mut guard) = self.jobs.lock() {
                if let Some(handle) = guard.remove(&job_key) {
                    unsafe {
                        CloseHandle(handle as HANDLE);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (job_key, &self.jobs);
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    if ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT {
        WIN_CTRL_SIGNALED.store(true, Ordering::SeqCst);
        // Return TRUE (1) so the interactive `hsb` shell stays alive on Ctrl+C
        1
    } else {
        0
    }
}

impl ProcessManager for WindowsProcessManager {
    fn shell_pid(&self) -> u32 {
        self.shell_pid
    }

    fn shell_pgid(&self) -> Option<u32> {
        Some(self.shell_pid)
    }

    fn init_interactive_shell_tty(&self) -> Result<()> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
            let ok = unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), 1) };
            if ok == 0 {
                return Err(anyhow!(
                    "SetConsoleCtrlHandler failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(())
    }

    fn give_terminal_to(&self, _pgid: u32) -> Result<()> {
        // Windows console shares the console session; no POSIX tcsetpgrp handoff needed.
        Ok(())
    }

    fn reclaim_terminal(&self) -> Result<()> {
        Ok(())
    }

    fn send_signal(&self, target_pid: u32, process_group: bool, signal: OsSignal) -> Result<()> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
            use windows_sys::Win32::System::Console::{
                GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT, CTRL_C_EVENT,
            };
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            use windows_sys::Win32::System::Threading::{
                OpenProcess, TerminateProcess, PROCESS_TERMINATE,
            };

            match signal {
                OsSignal::Interrupt => {
                    let ok = unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, target_pid) };
                    if ok == 0 {
                        return Err(anyhow!(
                            "GenerateConsoleCtrlEvent(CTRL_C_EVENT) failed for {}: {}",
                            target_pid,
                            std::io::Error::last_os_error()
                        ));
                    }
                }
                OsSignal::Stop => {
                    let ok = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, target_pid) };
                    if ok == 0 {
                        return Err(anyhow!(
                            "GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT) failed for {}: {}",
                            target_pid,
                            std::io::Error::last_os_error()
                        ));
                    }
                }
                OsSignal::Terminate | OsSignal::Kill => {
                    if process_group {
                        if let Ok(guard) = self.jobs.lock() {
                            if let Some(&job_raw) = guard.get(&target_pid) {
                                let ok = unsafe { TerminateJobObject(job_raw as HANDLE, 1) };
                                if ok != 0 {
                                    return Ok(());
                                }
                            }
                        }
                    }
                    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, target_pid) };
                    if handle.is_null() {
                        return Err(anyhow!(
                            "OpenProcess({}) failed: {}",
                            target_pid,
                            std::io::Error::last_os_error()
                        ));
                    }
                    let ok = unsafe { TerminateProcess(handle, 1) };
                    unsafe {
                        CloseHandle(handle);
                    }
                    if ok == 0 {
                        return Err(anyhow!(
                            "TerminateProcess({}) failed: {}",
                            target_pid,
                            std::io::Error::last_os_error()
                        ));
                    }
                }
                OsSignal::Continue => {}
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (target_pid, process_group, signal);
            bail!("Windows JobObject / GenerateConsoleCtrlEvent backend is only active on Windows")
        }
    }

    fn wait_foreground(&self, pid: u32, pgid: Option<u32>) -> Result<WaitOutcome> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::{
                GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            };

            let handle = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if handle.is_null() {
                if let Some(jkey) = pgid {
                    self.release_job(jkey);
                }
                return Ok(WaitOutcome::Exited(0));
            }

            unsafe {
                WaitForSingleObject(handle, INFINITE);
            }
            let mut exit_code: u32 = 0;
            unsafe {
                let _ = GetExitCodeProcess(handle, &mut exit_code);
                CloseHandle(handle);
            }
            if let Some(jkey) = pgid {
                self.release_job(jkey);
            }
            Ok(WaitOutcome::Exited(exit_code as i32))
        }
        #[cfg(not(windows))]
        {
            let _ = (pid, pgid);
            Ok(WaitOutcome::Exited(0))
        }
    }

    fn try_wait_pid(&self, pid: u32) -> Result<WaitOutcome> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
            use windows_sys::Win32::System::Threading::{
                GetExitCodeProcess, OpenProcess, WaitForSingleObject,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            };

            let handle = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if handle.is_null() {
                self.release_job(pid);
                return Ok(WaitOutcome::Exited(0));
            }
            let wait_res = unsafe { WaitForSingleObject(handle, 0) };
            if wait_res == WAIT_OBJECT_0 {
                let mut exit_code: u32 = 0;
                unsafe {
                    let _ = GetExitCodeProcess(handle, &mut exit_code);
                    CloseHandle(handle);
                }
                self.release_job(pid);
                Ok(WaitOutcome::Exited(exit_code as i32))
            } else {
                unsafe {
                    CloseHandle(handle);
                }
                Ok(WaitOutcome::StillRunning)
            }
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            Ok(WaitOutcome::Exited(0))
        }
    }

    fn list_processes(&self) -> Result<Vec<ProcessInfo>> {
        #[cfg(windows)]
        {
            use std::mem::{size_of, zeroed};
            use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
            use windows_sys::Win32::System::Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            };
            use windows_sys::Win32::System::ProcessStatus::{
                K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
            };
            use windows_sys::Win32::System::Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
            };

            let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return Err(anyhow!(
                    "CreateToolhelp32Snapshot failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

            let mut out = Vec::new();
            if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
                loop {
                    let nul = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..nul]);

                    let mut memory_bytes = 0u64;
                    let ph = unsafe {
                        OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                            0,
                            entry.th32ProcessID,
                        )
                    };
                    if !ph.is_null() {
                        let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
                        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                        if unsafe { K32GetProcessMemoryInfo(ph, &mut pmc, pmc.cb) } != 0 {
                            memory_bytes = pmc.WorkingSetSize as u64;
                        }
                        unsafe {
                            CloseHandle(ph);
                        }
                    }

                    out.push(ProcessInfo {
                        pid: entry.th32ProcessID,
                        pgid: Some(entry.th32ParentProcessID),
                        name,
                        state: "Running".to_string(),
                        memory_bytes,
                    });

                    if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                        break;
                    }
                }
            }
            unsafe {
                CloseHandle(snap);
            }
            Ok(out)
        }
        #[cfg(not(windows))]
        {
            Ok(Vec::new())
        }
    }

    fn register_child_in_job(&self, job_key: u32, pid: u32) -> Result<()> {
        self.assign_pid_to_job(job_key, pid)
    }
}

pub struct WingetPackageManager;

impl PackageManager for WingetPackageManager {
    fn backend_name(&self) -> &'static str {
        "winget"
    }

    fn install(&self, package: &str) -> Result<i32> {
        let status = Command::new("winget")
            .args([
                "install",
                "--id",
                package,
                "-e",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ])
            .status()
            .context("Failed to launch winget install")?;
        Ok(status.code().unwrap_or(1))
    }

    fn remove(&self, package: &str) -> Result<i32> {
        let status = Command::new("winget")
            .args(["uninstall", "--id", package, "-e"])
            .status()
            .context("Failed to launch winget uninstall")?;
        Ok(status.code().unwrap_or(1))
    }

    fn search(&self, query: &str) -> Result<String> {
        let output = Command::new("winget")
            .args(["search", query])
            .output()
            .context("Failed to launch winget search")?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

pub struct WindowsServiceManager;

impl ServiceManager for WindowsServiceManager {
    fn backend_name(&self) -> &'static str {
        "windows-scm"
    }

    fn status(&self, service: &str) -> Result<ServiceStatus> {
        #[cfg(windows)]
        {
            use std::mem::zeroed;
            use std::ptr;
            use windows_sys::Win32::System::Services::{
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
                SC_MANAGER_CONNECT, SERVICE_PAUSE_PENDING, SERVICE_PAUSED,
                SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
                SERVICE_STOPPED, SERVICE_STOP_PENDING,
            };

            let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
            if scm.is_null() {
                return Err(anyhow!(
                    "OpenSCManagerW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let wide: Vec<u16> = service.encode_utf16().chain(std::iter::once(0)).collect();
            let svc = unsafe { OpenServiceW(scm, wide.as_ptr(), SERVICE_QUERY_STATUS) };
            if svc.is_null() {
                unsafe {
                    CloseServiceHandle(scm);
                }
                return Ok(ServiceStatus {
                    name: service.to_string(),
                    active: false,
                    state_description: "not-found".to_string(),
                });
            }

            let mut st: SERVICE_STATUS = unsafe { zeroed() };
            let ok = unsafe { QueryServiceStatus(svc, &mut st) };
            unsafe {
                CloseServiceHandle(svc);
                CloseServiceHandle(scm);
            }
            if ok == 0 {
                return Err(anyhow!(
                    "QueryServiceStatus failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let state_desc = match st.dwCurrentState {
                SERVICE_RUNNING => "active",
                SERVICE_STOPPED => "stopped",
                SERVICE_START_PENDING => "starting",
                SERVICE_STOP_PENDING => "stopping",
                SERVICE_PAUSED => "paused",
                SERVICE_PAUSE_PENDING => "pausing",
                _ => "unknown",
            };
            Ok(ServiceStatus {
                name: service.to_string(),
                active: st.dwCurrentState == SERVICE_RUNNING,
                state_description: state_desc.to_string(),
            })
        }
        #[cfg(not(windows))]
        {
            Ok(ServiceStatus {
                name: service.to_string(),
                active: false,
                state_description: "windows-scm-inactive-on-host".to_string(),
            })
        }
    }

    fn start(&self, service: &str) -> Result<i32> {
        let st = Command::new("sc.exe")
            .args(["start", service])
            .status()
            .context("Failed to execute sc.exe start")?;
        Ok(st.code().unwrap_or(1))
    }

    fn stop(&self, service: &str) -> Result<i32> {
        let st = Command::new("sc.exe")
            .args(["stop", service])
            .status()
            .context("Failed to execute sc.exe stop")?;
        Ok(st.code().unwrap_or(1))
    }

    fn restart(&self, service: &str) -> Result<i32> {
        let _ = self.stop(service);
        self.start(service)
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
            process_mgr: WindowsProcessManager::new(),
            package_mgr: WingetPackageManager,
            service_mgr: WindowsServiceManager,
        }
    }
}

#[cfg(windows)]
fn resolve_winreg_hive_and_subkey(domain: &str) -> (winreg::HKEY, String) {
    use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS};
    let normalized = domain.replace('/', "\\");
    let (hive_part, rest) = match normalized.split_once('\\') {
        Some((h, r)) => (h, r),
        None => (normalized.as_str(), ""),
    };
    match hive_part.to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => (HKEY_CURRENT_USER, rest.to_string()),
        "HKLM" | "HKEY_LOCAL_MACHINE" => (HKEY_LOCAL_MACHINE, rest.to_string()),
        "HKCR" | "HKEY_CLASSES_ROOT" => (HKEY_CLASSES_ROOT, rest.to_string()),
        "HKU" | "HKEY_USERS" => (HKEY_USERS, rest.to_string()),
        _ => {
            let trimmed = normalized.trim_start_matches('\\');
            if trimmed.is_empty() {
                (HKEY_CURRENT_USER, "Software\\Hashbrowny".to_string())
            } else {
                (
                    HKEY_CURRENT_USER,
                    format!("Software\\Hashbrowny\\{}", trimmed),
                )
            }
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

    fn supports_posix_byte_streams(&self) -> bool {
        true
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

    fn read_system_setting(&self, domain: &str, key: &str) -> Result<Option<String>> {
        #[cfg(windows)]
        {
            use winreg::RegKey;
            let (hive, subkey) = resolve_winreg_hive_and_subkey(domain);
            let root = RegKey::predef(hive);
            match root.open_subkey(&subkey) {
                Ok(rk) => match rk.get_value::<String, _>(key) {
                    Ok(v) => Ok(Some(v)),
                    Err(_) => match rk.get_value::<u32, _>(key) {
                        Ok(n) => Ok(Some(n.to_string())),
                        Err(_) => Ok(None),
                    },
                },
                Err(_) => Ok(None),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (domain, key);
            bail!("Windows Registry backend is only active on Windows hosts")
        }
    }

    fn write_system_setting(&self, domain: &str, key: &str, value: &str) -> Result<()> {
        #[cfg(windows)]
        {
            use winreg::RegKey;
            let (hive, subkey) = resolve_winreg_hive_and_subkey(domain);
            let root = RegKey::predef(hive);
            let (rk, _) = root
                .create_subkey(&subkey)
                .with_context(|| format!("Failed to open/create registry subkey '{}'", subkey))?;
            rk.set_value(key, &value)
                .with_context(|| format!("Failed to set registry value '{}\\{}'", subkey, key))?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (domain, key, value);
            bail!("Windows Registry backend is only active on Windows hosts")
        }
    }

    fn delete_system_setting(&self, domain: &str, key: &str) -> Result<bool> {
        #[cfg(windows)]
        {
            use winreg::enums::KEY_SET_VALUE;
            use winreg::RegKey;
            let (hive, subkey) = resolve_winreg_hive_and_subkey(domain);
            let root = RegKey::predef(hive);
            match root.open_subkey_with_flags(&subkey, KEY_SET_VALUE) {
                Ok(rk) => Ok(rk.delete_value(key).is_ok()),
                Err(_) => Ok(false),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (domain, key);
            bail!("Windows Registry backend is only active on Windows hosts")
        }
    }
}
