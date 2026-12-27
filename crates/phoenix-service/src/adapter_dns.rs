//! Puts the DNS servers of the Windows network adapters back after a core that replaced them.
//!
//! While TUN is on, Meow points every adapter at its own DNS server on the loopback address. It undoes that only when
//! it quits by itself after a complete start, so a core that crashed, was killed or was stopped early would leave the
//! computer without DNS.

use crate::core::{paths::service_paths, windows_security::ensure_private_installer_directory};
use crate::execution::windows_processes;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};
use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_PROC_NOT_FOUND},
    NetworkManagement::{
        IpHelper::{
            ConvertInterfaceGuidToLuid, DNS_INTERFACE_SETTINGS, DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_IPV6,
            DNS_SETTING_NAMESERVER,
        },
        Ndis::NET_LUID_LH,
    },
    Storage::FileSystem::SYNCHRONIZE,
    System::{
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        Services::{
            CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT,
            SERVICE_CONTROL_PARAMCHANGE, SERVICE_PAUSE_CONTINUE, SERVICE_STATUS,
        },
        Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject},
    },
};
use windows_sys::core::{GUID, s, w};

const IPV4: &str = "Tcpip";
const IPV6: &str = "Tcpip6";

/// The configured servers of each adapter, by address family and interface GUID. None means automatic.
type Servers = BTreeMap<String, BTreeMap<String, String>>;

/// The service and an app with admin rights share one record, as only one of them runs a core at a time. Each can
/// then undo what the other left behind, and the folder is closed to everyone else.
fn record() -> io::Result<PathBuf> {
    Ok(service_paths()?.runtime_dir().join("adapter-dns.json"))
}

/// Creates the folder of the record for an app with admin rights. The service prepares it on its own.
pub fn prepare_folder() -> io::Result<()> {
    let paths = service_paths()?;
    for folder in [paths.persistent_state_dir(), paths.runtime_dir()] {
        ensure_private_installer_directory(folder).map_err(io::Error::other)?;
    }
    Ok(())
}

/// Records the servers of all adapters if `core`, which is about to start, may replace them.
pub fn save(core: &Path) -> io::Result<()> {
    save_to(&record()?, core)
}

fn save_to(record: &Path, core: &Path) -> io::Result<()> {
    // A record that is still there belongs to a core whose end nobody saw.
    restore_from(record, None)?;
    // With any other core, a loopback server that turns up is the choice of the user.
    if !replaces_servers(core) {
        return Ok(());
    }
    let temporary = record.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(&configured()?)?)?;
    std::fs::rename(temporary, record)
}

/// Whether `core` may leave the adapters on its own DNS server. It must not start without a record then.
pub fn replaces_servers(core: &Path) -> bool {
    core.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("phoenix-meow"))
}

/// Gives the adapters that a core left on the loopback address their recorded servers back, and removes the record.
/// Call it once the core has ended; `core` is its process ID.
pub fn restore(core: Option<u32>) -> io::Result<()> {
    restore_from(&record()?, core)
}

fn restore_from(record: &Path, core: Option<u32>) -> io::Result<()> {
    let saved = match std::fs::read(record) {
        Ok(saved) => saved,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if let Some(core) = core {
        end_shells_of(core)?;
    }
    // An unreadable record says nothing about the adapters, which then become automatic.
    let saved = serde_json::from_slice(&saved).unwrap_or_default();
    let mut result = Ok(());
    for (family, interface, servers) in taken_over(&saved, &configured()?) {
        // One adapter that fails must not keep the others from getting theirs.
        result = result.and(set_servers(&family, &interface, &servers));
    }
    result?;
    std::fs::remove_file(record)
}

fn interfaces(family: &str) -> String {
    format!(r"SYSTEM\CurrentControlSet\Services\{family}\Parameters\Interfaces")
}

fn configured() -> io::Result<Servers> {
    let mut servers = Servers::new();
    for family in [IPV4, IPV6] {
        let interfaces = LOCAL_MACHINE.open(interfaces(family))?;
        let of_family = servers.entry(family.to_owned()).or_default();
        for interface in interfaces.keys()? {
            let configured = interfaces
                .open(&interface)
                .and_then(|key| key.get_string("NameServer"))
                .unwrap_or_default();
            of_family.insert(interface, configured);
        }
    }
    Ok(servers)
}

/// The adapters now on the loopback address that were not when `saved` was made, with the servers they need.
fn taken_over(saved: &Servers, now: &Servers) -> Vec<(String, String, String)> {
    let mut changed = Vec::new();
    for (family, adapters) in now {
        let loopback = if family == IPV6 { "::1" } else { "127.0.0.1" };
        for (interface, servers) in adapters {
            let before = saved
                .get(family)
                .and_then(|adapters| adapters.get(interface))
                .map_or("", String::as_str);
            if servers == loopback && before != loopback {
                changed.push((family.clone(), interface.clone(), before.to_owned()));
            }
        }
    }
    changed
}

/// Ends the PowerShell processes with which Meow changes the adapters. They outlive it and would go on.
fn end_shells_of(core: u32) -> io::Result<()> {
    for process in windows_processes().map_err(io::Error::other)? {
        if process.parent != core || !process.name.eq_ignore_ascii_case("powershell.exe") {
            continue;
        }
        // SAFETY: the handle is checked before use and closed once.
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, process.id);
            if !handle.is_null() {
                TerminateProcess(handle, 1);
                WaitForSingleObject(handle, 1000);
                CloseHandle(handle);
            }
        }
    }
    Ok(())
}

fn set_servers(family: &str, interface: &str, servers: &str) -> io::Result<()> {
    let id = interface_id(interface)?;
    let Err(error) = set_live_servers(family, id, servers) else {
        return Ok(());
    };
    let mut luid = NET_LUID_LH::default();
    // SAFETY: both pointers are valid for the call.
    let connected = unsafe { ConvertInterfaceGuidToLuid(&raw const id, &raw mut luid) } == 0;
    // The next attempt only finds this adapter while its configuration still names the loopback address.
    if connected && error.raw_os_error() != Some(ERROR_PROC_NOT_FOUND as i32) {
        return Err(error);
    }
    write_servers(family, interface, servers)?;
    // An adapter that is not plugged in reads them when it connects.
    if connected { reload_dns_client() } else { Ok(()) }
}

fn write_servers(family: &str, interface: &str, servers: &str) -> io::Result<()> {
    LOCAL_MACHINE
        .options()
        .read()
        .write()
        .open(format!(r"{}\{interface}", interfaces(family)))?
        .set_string("NameServer", servers)?;
    Ok(())
}

/// Makes Windows use the written servers. Before Windows 10 2004, nothing else does while the adapter is connected.
fn reload_dns_client() -> io::Result<()> {
    // SAFETY: each handle is checked before use and closed once.
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return Err(io::Error::last_os_error());
        }
        let client = OpenServiceW(manager, w!("Dnscache"), SERVICE_PAUSE_CONTINUE);
        let mut status = SERVICE_STATUS::default();
        let result = if client.is_null() || ControlService(client, SERVICE_CONTROL_PARAMCHANGE, &raw mut status) == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        if !client.is_null() {
            CloseServiceHandle(client);
        }
        CloseServiceHandle(manager);
        result
    }
}

fn interface_id(interface: &str) -> io::Result<GUID> {
    let digits: String = interface.chars().filter(char::is_ascii_hexdigit).collect();
    let id = u128::from_str_radix(&digits, 16).map_err(io::Error::other)?;
    Ok(GUID::from_u128(id))
}

fn set_live_servers(family: &str, interface: GUID, servers: &str) -> io::Result<()> {
    type SetInterfaceDnsSettings = unsafe extern "system" fn(GUID, *const DNS_INTERFACE_SETTINGS) -> u32;

    let mut servers: Vec<u16> = servers.encode_utf16().chain([0]).collect();
    let settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        Flags: u64::from(DNS_SETTING_NAMESERVER | if family == IPV6 { DNS_SETTING_IPV6 } else { 0 }),
        NameServer: servers.as_mut_ptr(),
        ..DNS_INTERFACE_SETTINGS::default()
    };
    // Windows 10 has this function since version 2004, so it cannot be linked directly.
    // SAFETY: the signature is the documented one, and `servers` outlives the call.
    let status = unsafe {
        let library = LoadLibraryExW(w!("iphlpapi.dll"), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        match GetProcAddress(library, s!("SetInterfaceDnsSettings")) {
            Some(function) => std::mem::transmute::<unsafe extern "system" fn() -> isize, SetInterfaceDnsSettings>(
                function,
            )(interface, &raw const settings),
            None => ERROR_PROC_NOT_FOUND,
        }
    };
    match status {
        0 => Ok(()),
        status => Err(io::Error::from_raw_os_error(status as i32)),
    }
}

#[cfg(test)]
mod tests {
    use super::{IPV4, IPV6, Servers, configured, reload_dns_client, restore_from, save_to, taken_over, write_servers};
    use std::{
        net::{ToSocketAddrs as _, UdpSocket},
        time::{Duration, Instant},
    };

    fn servers(entries: &[(&str, &str, &str)]) -> Servers {
        let mut servers = Servers::new();
        for (family, interface, configured) in entries {
            servers
                .entry((*family).to_owned())
                .or_default()
                .insert((*interface).to_owned(), (*configured).to_owned());
        }
        servers
    }

    #[test]
    fn only_adapters_a_core_took_over_are_given_back() {
        let saved = servers(&[
            (IPV4, "{wifi}", ""),
            (IPV6, "{wifi}", "2400:3200::1"),
            (IPV4, "{own resolver}", "127.0.0.1"),
            (IPV4, "{changed since}", ""),
        ]);
        let now = servers(&[
            (IPV4, "{wifi}", "127.0.0.1"),
            (IPV6, "{wifi}", "::1"),
            (IPV4, "{own resolver}", "127.0.0.1"),
            (IPV4, "{changed since}", "1.1.1.1"),
            (IPV4, "{plugged in since}", "127.0.0.1"),
        ]);
        let given_back = [
            (IPV4, "{plugged in since}", ""),
            (IPV4, "{wifi}", ""),
            (IPV6, "{wifi}", "2400:3200::1"),
        ]
        .map(|(family, interface, servers)| (family.to_owned(), interface.to_owned(), servers.to_owned()));
        assert_eq!(taken_over(&saved, &now), given_back);
        // Nothing is known after an unreadable record, so every adapter on the loopback address becomes automatic.
        let automatic = taken_over(&Servers::new(), &now);
        assert_eq!(automatic.len(), 4);
        assert!(automatic.iter().all(|(_, _, servers)| servers.is_empty()));
    }

    /// Newer Windows never takes this way, and trying it changes the DNS servers of the machine.
    #[test]
    #[serial_test::serial]
    fn written_servers_are_used_at_once() -> anyhow::Result<()> {
        struct Restore(Servers);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (interface, servers) in &self.0[IPV4] {
                    let _ = write_servers(IPV4, interface, servers);
                }
                let _ = reload_dns_client();
            }
        }
        /// Whether a lookup of `name` reaches the server on the loopback address.
        fn is_asked(server: &UdpSocket, name: &'static str) -> bool {
            let lookup = std::thread::spawn(move || (name, 0).to_socket_addrs().is_ok());
            let label = name.split('.').next().unwrap_or(name).as_bytes();
            let start = Instant::now();
            let mut query = [0; 512];
            while start.elapsed() < Duration::from_secs(20) {
                match server.recv(&mut query) {
                    Ok(length) if query[..length].windows(label.len()).any(|part| part == label) => return true,
                    Err(_) if lookup.is_finished() => return false,
                    _ => {}
                }
            }
            false
        }

        if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
            return Ok(());
        }
        let server = UdpSocket::bind("127.0.0.1:53")?;
        server.set_read_timeout(Some(Duration::from_millis(200)))?;
        let restore = Restore(configured()?);
        for interface in restore.0[IPV4].keys() {
            write_servers(IPV4, interface, "127.0.0.1")?;
        }
        reload_dns_client()?;
        assert!(is_asked(&server, "phoenix-taken-over.example"));
        drop(restore);
        assert!(!is_asked(&server, "phoenix-given-back.example"));
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn meow_leaves_a_record_of_every_adapter_until_it_has_ended() -> anyhow::Result<()> {
        let record = std::env::temp_dir().join(format!("phoenix-adapter-dns-{}.json", std::process::id()));
        save_to(&record, "phoenix-mihomo.exe".as_ref())?;
        assert!(!record.exists());

        save_to(&record, r"C:\cores\phoenix-meow-alpha.exe".as_ref())?;
        let saved: Servers = serde_json::from_slice(&std::fs::read(&record)?)?;
        assert_eq!(saved, configured()?);
        assert!(saved.values().all(|adapters| !adapters.is_empty()));

        restore_from(&record, None)?;
        assert!(!record.exists());
        Ok(())
    }
}
