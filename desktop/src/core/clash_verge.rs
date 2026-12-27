//! Clash Verge Rev, which can run beside Phoenix but starts with the same proxy port.

use crate::{
    config::{Config, IClashTemp},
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
const LOOPBACK: &str = "127.0.0.1";
/// Releases before the singleton instance record used a fixed PAC port.
const LEGACY_PAC_PORT: u16 = 33331;

static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);
static WARNED_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

struct Endpoint {
    host: String,
    port: u16,
}

impl Endpoint {
    fn read() -> Option<Self> {
        let home = dirs::clash_verge_home_dir()?;
        let yaml = std::fs::read_to_string(home.join(dirs::VERGE_CONFIG)).ok()?;
        Self::from_settings(&yaml, || std::fs::read_to_string(home.join(dirs::CLASH_CONFIG)).ok())
    }

    fn from_settings(yaml: &str, read_core: impl FnOnce() -> Option<String>) -> Option<Self> {
        #[derive(serde::Deserialize, Default)]
        struct Settings {
            verge_mixed_port: Option<u16>,
            proxy_host: Option<String>,
        }

        let settings = serde_yaml_ng::from_str::<Option<Settings>>(yaml)
            .ok()?
            .unwrap_or_default();
        let port = settings.verge_mixed_port.unwrap_or_else(|| {
            let config = read_core()
                .and_then(|yaml| serde_yaml_ng::from_str(&yaml).ok())
                .unwrap_or_default();
            IClashTemp(config).get_mixed_port()
        });
        Some(Self {
            host: settings.proxy_host.unwrap_or_else(|| LOOPBACK.to_owned()),
            port,
        })
    }

    fn matches_host(&self, host: &str) -> bool {
        // The macOS helper only accepts loopback. Local writes use proxy_host.
        same_host(host, &self.host) || (cfg!(target_os = "macos") && host == LOOPBACK)
    }

    fn owns_manual(&self, current: &Sysproxy, applied: &Sysproxy, runtime_port: impl FnOnce() -> Option<u16>) -> bool {
        current.enable
            && self.matches_host(&current.host)
            && !(applied.enable && applied.port == current.port && same_host(&applied.host, &current.host))
            && (current.port == self.port || runtime_port() == Some(current.port))
    }

    fn matches_pac(&self, url: &str, port: u16) -> bool {
        url.strip_prefix("http://")
            .and_then(|address| address.strip_suffix(&format!(":{port}/commands/pac")))
            .is_some_and(|host| self.matches_host(host))
    }
}

/// A port borrowed at startup is only written to the generated configuration.
fn runtime_port() -> Option<u16> {
    #[derive(serde::Deserialize)]
    struct Runtime {
        #[serde(rename = "mixed-port")]
        mixed_port: u16,
    }
    let yaml = std::fs::read_to_string(dirs::clash_verge_home_dir()?.join("clash-verge.yaml")).ok()?;
    Some(serde_yaml_ng::from_str::<Runtime>(&yaml).ok()?.mixed_port)
}

fn same_host(left: &str, right: &str) -> bool {
    // WinINET reports IPv6 hosts without the brackets used in the settings.
    left.strip_circumfix('[', ']')
        .unwrap_or(left)
        .eq_ignore_ascii_case(right.strip_circumfix('[', ']').unwrap_or(right))
}

fn pac_port() -> Option<u16> {
    #[derive(serde::Deserialize)]
    struct Instance {
        port: u16,
    }

    let path = dirs::clash_verge_home_dir()?.join(server::INSTANCE_RECORD_FILE);
    match std::fs::read(path) {
        Ok(record) => Some(serde_json::from_slice::<Instance>(&record).ok()?.port),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(LEGACY_PAC_PORT),
        Err(_) => None,
    }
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
        let shared = AsyncHandler::spawn_blocking(move || {
            Ok(Endpoint::read().is_some_and(|endpoint| endpoint.port == port) && is_running()?)
        })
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

/// Writes needed to leave an open Clash Verge in control of its proxy.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Cleanup {
    Both,
    Nothing,
    Manual(Sysproxy),
    Pac(Autoproxy),
}

pub(super) fn cleanup(applied: &Sysproxy) -> Cleanup {
    let Some(endpoint) = Endpoint::read() else {
        return Cleanup::Both;
    };
    let manual = Sysproxy::get_system_proxy().unwrap_or_default();
    let pac = Autoproxy::get_auto_proxy().unwrap_or_default();
    let keep_manual = endpoint.owns_manual(&manual, applied, runtime_port);
    let keep_pac = pac.enable && pac_port().is_some_and(|port| endpoint.matches_pac(&pac.url, port));
    if !(keep_manual || keep_pac) || !is_running().unwrap_or(false) {
        return Cleanup::Both;
    }
    if !manual.enable || !pac.enable || (keep_manual && keep_pac) || cfg!(target_os = "linux") {
        return Cleanup::Nothing;
    }
    mixed_cleanup(manual, pac, keep_manual, cfg!(windows))
}

fn mixed_cleanup(manual: Sysproxy, pac: Autoproxy, keep_manual: bool, windows: bool) -> Cleanup {
    // WinINET's two disable calls both select direct mode. Selecting the surviving mode
    // clears the other flag. macOS has independent switches and Linux only one mode.
    if windows == keep_manual {
        Cleanup::Manual(Sysproxy {
            enable: keep_manual,
            ..manual
        })
    } else {
        Cleanup::Pac(Autoproxy {
            enable: !keep_manual,
            ..pac
        })
    }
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
    use super::{Cleanup, Endpoint, is_client_process, mixed_cleanup};
    use sysproxy::{Autoproxy, Sysproxy};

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
    fn the_selected_port_precedes_the_core_port_then_the_default() {
        let port_in =
            |settings, core: &str| Endpoint::from_settings(settings, || Some(core.to_owned())).map(|e| e.port);
        assert_eq!(
            port_in("verge_mixed_port: 7890\nlanguage: en\n", "mixed-port: 8080"),
            Some(7890)
        );
        for settings in ["", "language: en", "verge_mixed_port: null"] {
            assert_eq!(port_in(settings, "mixed-port: '8080'"), Some(8080), "{settings}");
            assert_eq!(port_in(settings, ""), Some(7897), "{settings}");
        }
        assert_eq!(port_in(": not yaml [", ""), None);
    }

    #[test]
    fn manual_and_pac_match_the_configured_host_and_their_own_ports() -> anyhow::Result<()> {
        let endpoint = Endpoint::from_settings("proxy_host: '[::1]'\nverge_mixed_port: 8080", || None)
            .ok_or_else(|| anyhow::anyhow!("invalid settings"))?;
        let current = Sysproxy {
            enable: true,
            host: "::1".into(),
            port: 8080,
            ..Sysproxy::default()
        };
        let other = Sysproxy {
            host: "192.0.2.1".into(),
            ..current.clone()
        };
        assert!(endpoint.owns_manual(&current, &other, || None));
        assert!(!endpoint.owns_manual(&current, &current, || None));
        assert!(!endpoint.owns_manual(&other, &Sysproxy::default(), || None));
        let borrowed = Sysproxy { port: 8081, ..current };
        assert!(!endpoint.owns_manual(&borrowed, &other, || None));
        assert!(endpoint.owns_manual(&borrowed, &other, || Some(8081)));
        assert!(endpoint.matches_pac("http://[::1]:50123/commands/pac", 50123));
        assert!(!endpoint.matches_pac("http://[::1]:33331/commands/pac", 50123));
        assert!(!endpoint.matches_pac("http://192.0.2.1:50123/commands/pac", 50123));
        Ok(())
    }

    #[test]
    fn mixed_proxy_cleanup_selects_the_survivor_on_windows_and_turns_off_the_other_on_macos() {
        let manual = Sysproxy {
            enable: true,
            ..Sysproxy::default()
        };
        let pac = Autoproxy {
            enable: true,
            ..Autoproxy::default()
        };
        let cleanup = |keep_manual, windows| mixed_cleanup(manual.clone(), pac.clone(), keep_manual, windows);
        assert_eq!(cleanup(true, true), Cleanup::Manual(manual.clone()));
        assert_eq!(cleanup(false, true), Cleanup::Pac(pac.clone()));
        assert_eq!(cleanup(true, false), Cleanup::Pac(Autoproxy::default()));
        assert_eq!(cleanup(false, false), Cleanup::Manual(Sysproxy::default()));
    }
}
