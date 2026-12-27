use anyhow::{Context as _, Result, bail};
#[cfg(feature = "client")]
use platform_lib::{
    Error as WindowsServiceError,
    service::ServiceAccess,
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    },
};

#[cfg(feature = "client")]
pub(super) fn require_stopped_service() -> Result<()> {
    use platform_lib::service::ServiceState;
    use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    match manager.open_service(crate::WINDOWS_SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
        Ok(service) => {
            let status = service.query_status()?;
            if status.current_state != ServiceState::Stopped || status.process_id.is_some_and(|pid| pid != 0) {
                bail!(
                    "service is {:?}; Sidecar fallback requires a stopped service",
                    status.current_state
                );
            }
            Ok(())
        }
        Err(WindowsServiceError::Winapi(error))
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) =>
        {
            Ok(())
        }
        Err(error) => Err(error).context("cannot confirm that the service has stopped"),
    }
}

pub(crate) struct WindowsProcess {
    pub(crate) id: u32,
    pub(crate) parent: u32,
    pub(crate) name: String,
}

pub(crate) fn windows_processes() -> Result<Vec<WindowsProcess>> {
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error()).context("cannot inspect existing processes");
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    let mut processes = Vec::new();
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|value| *value == 0)
            .unwrap_or(entry.szExeFile.len());
        processes.push(WindowsProcess {
            id: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..length]),
        });
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error).context("process enumeration did not complete");
    }
    Ok(processes)
}

pub(super) fn require_no_core_process() -> Result<()> {
    #[cfg(not(feature = "test"))]
    let is_core = |name: &str| crate::is_core_file_name(&name.to_ascii_lowercase());
    #[cfg(feature = "test")]
    let is_core = |name: &str| {
        ["mock_binary.exe", "crash_binary.exe"]
            .iter()
            .any(|core| name.eq_ignore_ascii_case(core))
    };
    // SCM can be stopped while a core from an earlier service process remains alive.
    if let Some(core) = windows_processes()?.into_iter().find(|process| is_core(&process.name)) {
        bail!(
            "process {} (PID {}) is still running; refusing a second core",
            core.name,
            core.id
        );
    }
    Ok(())
}
