//! Clash Verge Rev, which can run beside Phoenix but starts with the same proxy port.

use crate::{
    config::Config,
    core::{handle::Handle, notify::NoticeStatus},
    process::AsyncHandler,
    utils::{dirs, server},
};
use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use phoenix_logging::{Type, logging};
use std::time::{Duration, Instant};
use sysproxy::{Autoproxy, Sysproxy};

/// The window can gain the focus often, and listing processes is not free.
const CHECK_INTERVAL: Duration = Duration::from_secs(5);
const DEFAULT_PORT: u16 = 7897;
/// Where Clash Verge serves its PAC script.
const PAC_PORT: u16 = 33331;

static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);
static WARNED_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Settings {
    verge_mixed_port: Option<u16>,
}

/// Warns once per port while Clash Verge is open and set to the proxy port of this app. Only one of
/// them can have it, so the other one silently works on another port or not at all.
pub(crate) fn warn_about_shared_port() {
    {
        let mut last = LAST_CHECK.lock();
        if last.is_some_and(|last| last.elapsed() < CHECK_INTERVAL) {
            return;
        }
        *last = Some(Instant::now());
    }
    check_shared_port();
}

/// A saved port needs a fresh check even when the window just gained focus.
pub(crate) fn check_shared_port() {
    AsyncHandler::spawn(|| async {
        let port = Config::clash().await.data_arc().get_mixed_port();
        let shared = AsyncHandler::spawn_blocking(move || Ok(configured_port() == Some(port) && is_running()?))
            .await
            .map_err(anyhow::Error::from)
            .flatten();
        match shared {
            Ok(true) if Config::clash().await.data_arc().get_mixed_port() == port => {}
            Ok(_) => return,
            Err(error) => {
                logging!(
                    warn,
                    Type::Network,
                    "cannot tell whether Clash Verge is open: {error:#}"
                );
                return;
            }
        }
        {
            let mut warned = WARNED_PORTS.lock();
            if warned.contains(&port) {
                return;
            }
            warned.push(port);
        }
        logging!(
            warn,
            Type::Network,
            "Clash Verge is open and also uses proxy port {port}"
        );
        Handle::notice(NoticeStatus::ProxyPortSharedWithClashVerge, port.to_string());
    });
}

/// Whether the system proxy leads to an open Clash Verge, which would lose it to a cleanup here.
/// `applied` is the port that this app last turned the system proxy on for, if it is still on.
/// Blocks on the operating system.
pub(crate) fn uses_system_proxy(applied: Option<u16>) -> bool {
    let Some(port) = configured_port() else { return false };
    let manual = Sysproxy::get_system_proxy().is_ok_and(|proxy| proxy.enable && leads_to(proxy.port, port, applied));
    let automatic =
        || Autoproxy::get_auto_proxy().is_ok_and(|proxy| proxy.enable && server::is_pac_url(&proxy.url, PAC_PORT));
    // Without an answer the proxy is cleared, as a dead one would cut the connection.
    (manual || automatic()) && is_running().unwrap_or(false)
}

/// With one port for both apps, only what this app did tells whose proxy it is.
fn leads_to(current: u16, clash_verge: u16, applied: Option<u16>) -> bool {
    current == clash_verge && applied != Some(current)
}

/// The proxy port in the settings of Clash Verge, if this account has any that can be read.
fn configured_port() -> Option<u16> {
    let settings = std::fs::read_to_string(dirs::clash_verge_home_dir()?.join(dirs::VERGE_CONFIG)).ok()?;
    port_in(&settings)
}

fn port_in(settings: &str) -> Option<u16> {
    let settings = serde_yaml_ng::from_str::<Option<Settings>>(settings)
        .ok()?
        .unwrap_or_default();
    Some(settings.verge_mixed_port.unwrap_or(DEFAULT_PORT))
}

/// Matches Clash Verge itself, not its service or core.
fn is_client_process(executable: &str) -> bool {
    let name = executable.rsplit(['/', '\\']).next().unwrap_or(executable);
    let stem = match name.len().checked_sub(4).and_then(|at| name.split_at_checked(at)) {
        Some((stem, extension)) if extension.eq_ignore_ascii_case(".exe") => stem,
        _ => name,
    };
    stem.eq_ignore_ascii_case("clash-verge") || stem.eq_ignore_ascii_case("Clash Verge")
}

#[cfg(windows)]
fn is_running() -> Result<bool> {
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        },
    };

    // SAFETY: the call takes no pointers and its result is checked before use.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error()).context("cannot list running processes");
    }
    // SAFETY: raw is a valid handle owned by nothing else.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: snapshot is live and entry carries its own size, as both calls require.
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        if is_client_process(&String::from_utf16_lossy(&entry.szExeFile[..length])) {
            return Ok(true);
        }
        // SAFETY: as above.
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error).context("the list of running processes is incomplete");
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
fn is_running() -> Result<bool> {
    for entry in std::fs::read_dir("/proc").context("cannot list running processes")? {
        // Processes may exit during the scan.
        if let Ok(entry) = entry
            && let Ok(name) = std::fs::read_to_string(entry.path().join("comm"))
            && is_client_process(name.trim_end())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
fn is_running() -> Result<bool> {
    let output = std::process::Command::new("ps")
        .args(["-axo", "comm="])
        .output()
        .context("cannot list running processes")?;
    anyhow::ensure!(output.status.success(), "cannot list running processes");
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| is_client_process(line.trim_end())))
}

#[cfg(test)]
mod tests {
    use super::{is_client_process, leads_to, port_in};

    #[test]
    fn only_the_client_itself_counts_as_open() {
        for name in [
            "clash-verge.exe",
            "Clash-Verge.EXE",
            "clash-verge",
            "/Applications/x/Clash Verge",
        ] {
            assert!(is_client_process(name), "{name}");
        }
        for name in ["clash-phoenix.exe", "clash-verge-service.exe", "verge-mihomo.exe", ""] {
            assert!(!is_client_process(name), "{name}");
        }
    }

    #[test]
    fn a_missing_port_means_the_default_of_clash_verge() {
        assert_eq!(port_in("verge_mixed_port: 7890\nlanguage: en\n"), Some(7890));
        for settings in ["", "language: en", "verge_mixed_port: null"] {
            assert_eq!(port_in(settings), Some(7897), "{settings}");
        }
        assert_eq!(port_in(": not yaml ["), None);
    }

    #[test]
    fn a_proxy_that_this_app_turned_on_is_not_mistaken_for_the_one_of_clash_verge() {
        assert!(leads_to(7897, 7897, None));
        assert!(leads_to(7897, 7897, Some(7890)));
        assert!(!leads_to(7897, 7897, Some(7897)));
        assert!(!leads_to(7890, 7897, None));
    }
}
