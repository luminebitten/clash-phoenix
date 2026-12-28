use super::{OLD_SLUG, Parting, VERGE_ID, Verge, check_profiles, is_verge_process, plan, settle};
use anyhow::{Context as _, Result, ensure};
use platform_lib::{
    Error as ServiceError,
    service::{Service, ServiceAccess, ServiceStartType, ServiceState},
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use std::{io, path::PathBuf};
use windows_sys::Win32::{
    Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SUCCESS, INVALID_HANDLE_VALUE,
    },
    System::{
        Com::CoTaskMemFree,
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        },
        Registry::{
            HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RegCloseKey,
            RegOpenKeyExW,
        },
    },
    UI::Shell::{
        FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_RoamingAppData, FOLDERID_UserProfiles,
        SHGetKnownFolderPath,
    },
};

const OLD_SERVICE: &str = "clash_verge_service";

fn previous_bundle() -> Result<bool> {
    Ok(std::env::current_exe()?
        .with_file_name("clash-verge-service.exe")
        .try_exists()?)
}

fn registration(manager: &ServiceManager, name: &str, access: ServiceAccess) -> Result<Option<Service>> {
    match manager.open_service(name, access | ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS) {
        Ok(service) => Ok(Some(service)),
        Err(ServiceError::Winapi(error)) if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

// A fresh install beside Verge must not opt the user into service mode.
pub(in super::super) fn upgrade_settings() -> Result<Option<(ServiceStartType, bool)>> {
    ensure!(
        !cfg!(feature = "test"),
        "service upgrades are unavailable in test builds"
    );
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let service = match registration(&manager, phoenix_service::WINDOWS_SERVICE_NAME, ServiceAccess::empty())? {
        Some(service) => Some(service),
        None if previous_bundle()? => registration(&manager, OLD_SERVICE, ServiceAccess::empty())?,
        None => None,
    };
    let Some(service) = service else { return Ok(None) };
    let running = service.query_status()?.current_state == ServiceState::Running;
    Ok(Some((service.query_config()?.start_type, running)))
}

pub(in super::super) fn finish_upgrade() -> Result<()> {
    part_with_bundle(previous_bundle()?).context("Could not part with the shared Clash Verge service")
}

pub(super) fn part() -> Result<()> {
    // Repairs also run beside the installed payload, but only NSIS confirms a Phoenix upgrade.
    part_with_bundle(false)
}

fn part_with_bundle(previous_bundle: bool) -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let access = ServiceAccess::START | ServiceAccess::STOP | ServiceAccess::DELETE;
    let Some(service) = registration(&manager, OLD_SERVICE, access)? else {
        return Ok(());
    };
    let state = phoenix_service::service_paths()?
        .persistent_state_dir()
        .with_file_name(OLD_SLUG);
    let config = service.query_config()?;
    let expected = state.join("bin").join("clash-verge-service.exe");
    if !config
        .executable_path
        .to_string_lossy()
        .trim_matches('"')
        .eq_ignore_ascii_case(&expected.to_string_lossy())
    {
        return Ok(());
    }
    if plan(&state, previous_bundle)? == Parting::Keep {
        return Ok(());
    }
    let running = service.query_status()?.current_state == ServiceState::Running;
    super::super::stop_windows_service(&service)?;
    let settled = settle(&state, previous_bundle);
    if matches!(settled, Ok(Parting::Retire)) {
        service.delete()?;
    } else if running && config.start_type != ServiceStartType::Disabled {
        service.start(&Vec::<&std::ffi::OsStr>::new())?;
    }
    settled.map(drop)
}

fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};
    let mut raw = std::ptr::null_mut();
    let status = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    if status < 0 || raw.is_null() {
        unsafe { CoTaskMemFree(raw.cast()) };
        anyhow::bail!("known folder unavailable ({status:#x})");
    }
    let path = unsafe {
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        PathBuf::from(path)
    };
    ensure!(path.is_absolute(), "known folder unavailable ({status:#x})");
    Ok(path)
}

pub(super) fn verge_presence() -> Result<Verge> {
    let key = windows_sys::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Clash Verge");
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let mut handle = std::ptr::null_mut();
            match unsafe { RegOpenKeyExW(root, key, 0, KEY_READ | view, &mut handle) } {
                ERROR_SUCCESS => {
                    unsafe { RegCloseKey(handle) };
                    return Ok(Verge::Installed);
                }
                ERROR_FILE_NOT_FOUND => {}
                code => {
                    return Err(io::Error::from_raw_os_error(code as i32)).context("cannot inspect Verge registration");
                }
            }
        }
    }
    for id in [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86] {
        if known_folder(&id)?.join("Clash Verge").try_exists()? {
            return Ok(Verge::Installed);
        }
    }
    if known_folder(&FOLDERID_RoamingAppData)?.join(VERGE_ID).try_exists()? {
        return Ok(Verge::Data);
    }
    let found = check_profiles(&known_folder(&FOLDERID_UserProfiles)?, |home| {
        let local = home.join(r"AppData\Local");
        if local.join("Clash Verge").try_exists()? || local.join(r"Programs\Clash Verge").try_exists()? {
            return Ok(Verge::Installed);
        }
        if home.join(r"AppData\Roaming").join(VERGE_ID).try_exists()? || local.join(VERGE_ID).try_exists()? {
            return Ok(Verge::Data);
        }
        Ok(Verge::Absent)
    })?;
    if found != Verge::Absent {
        return Ok(found);
    }

    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error()).context("cannot list running processes");
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    if found == 0 {
        return Err(io::Error::last_os_error()).context("cannot read the process list");
    }
    while found != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        if is_verge_process(&String::from_utf16_lossy(&entry.szExeFile[..length])) {
            return Ok(Verge::Running);
        }
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error).context("the process list is incomplete");
    }
    Ok(Verge::Absent)
}
