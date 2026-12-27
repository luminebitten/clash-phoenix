//! Part with the service shared with Clash Verge only after the replacement succeeded.
//! Leave its binaries alone. An old uninstaller would also delete Verge's cores.
use anyhow::{Context as _, Result, ensure};
use std::path::{Path, PathBuf};

#[cfg(unix)]
#[path = "migration_unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "migration_windows.rs"]
mod platform;

#[cfg(windows)]
pub(super) use platform::upgrade_settings;

const VERGE_ID: &str = "io.github.clash-verge-rev.clash-verge-rev";
const OLD_SLUG: &str = "clash-verge-service";

#[derive(Debug, PartialEq, Eq)]
enum Verge {
    Installed,
    Running,
    Data,
    Absent,
}

fn is_verge_process(executable: &str) -> bool {
    let name = executable.rsplit(['/', '\\']).next().unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.strip_suffix(".exe").unwrap_or(&lower),
        "clash-verge" | "clash verge" | "clash verge rev"
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Parting {
    Keep,
    /// Stop the core that Phoenix left running and leave the service to Verge.
    Release,
    Retire,
}

// A normal stop clears the owner record, so one that names Phoenix means its core outlived it
// and would compete with the new core for ports and TUN, also after a restart of the service.
// Without a record, only NSIS can prove an upgrade by finding the previous Phoenix payload
// beside the new installer.
fn parting(previous_bundle: bool, owner: Option<&Path>, verge: Result<Verge>) -> Result<Parting> {
    let owned = match owner {
        Some(path) if path.is_absolute() && path.ends_with(phoenix_service::MACOS_APP_BUNDLE_ID) => true,
        None if previous_bundle => false,
        _ => return Ok(Parting::Keep),
    };
    Ok(match verge {
        Ok(Verge::Absent) => Parting::Retire,
        _ if owned => Parting::Release,
        Ok(_) => Parting::Keep,
        Err(error) => return Err(error),
    })
}

fn owner_record(state: &Path) -> PathBuf {
    state.join("active-owner.json")
}

fn plan(state: &Path, previous_bundle: bool) -> Result<Parting> {
    let path = owner_record(state);
    let owner = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file() && metadata.len() <= 64 * 1024,
                "unexpected shared owner record"
            );
            #[derive(serde::Deserialize)]
            struct Owner {
                app_data_root: PathBuf,
            }
            Some(serde_json::from_slice::<Owner>(&std::fs::read(path)?)?.app_data_root)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    parting(previous_bundle, owner.as_deref(), platform::verge_presence())
}

/// Decide again once the service is stopped, because Verge may have claimed it in between, and
/// forget the owner: a service that Verge runs later would start the core of Phoenix again.
fn settle(state: &Path, previous_bundle: bool) -> Result<Parting> {
    let parting = plan(state, previous_bundle)?;
    if parting != Parting::Keep {
        match std::fs::remove_file(owner_record(state)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error).context("cannot clear the shared owner record");
            }
            _ => {}
        }
    }
    Ok(parting)
}

fn check_profiles(directory: &Path, check: impl Fn(&Path) -> Result<Verge>) -> Result<Verge> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let found = check(&entry.path())?;
            if found != Verge::Absent {
                return Ok(found);
            }
        }
    }
    Ok(Verge::Absent)
}

pub(super) fn part_with_shared_service() -> Result<()> {
    if cfg!(feature = "test") {
        return Ok(());
    }
    platform::part().context("Could not part with the shared Clash Verge service")
}

pub(super) fn try_part_with_shared_service() {
    if let Err(error) = part_with_shared_service() {
        eprintln!("{error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_phoenix_upgrade_with_no_sign_of_verge_can_retire_the_shared_service() -> Result<()> {
        let phoenix = std::env::temp_dir().join(phoenix_service::MACOS_APP_BUNDLE_ID);
        let other = std::env::temp_dir().join(VERGE_ID);
        assert_eq!(parting(false, Some(&phoenix), Ok(Verge::Absent))?, Parting::Retire);
        assert_eq!(parting(true, None, Ok(Verge::Absent))?, Parting::Retire);
        assert_eq!(parting(false, None, Ok(Verge::Absent))?, Parting::Keep);
        assert_eq!(parting(true, Some(&other), Ok(Verge::Absent))?, Parting::Keep);
        assert!(parting(true, None, Err(anyhow::anyhow!("incomplete scan"))).is_err());
        Ok(())
    }

    #[test]
    fn a_core_phoenix_left_running_is_stopped_even_if_verge_keeps_the_service() -> Result<()> {
        let phoenix = std::env::temp_dir().join(phoenix_service::MACOS_APP_BUNDLE_ID);
        let other = std::env::temp_dir().join(VERGE_ID);
        for presence in [Verge::Installed, Verge::Running, Verge::Data] {
            assert_eq!(parting(true, Some(&phoenix), Ok(presence))?, Parting::Release);
        }
        let unknown = Err(anyhow::anyhow!("incomplete scan"));
        assert_eq!(parting(false, Some(&phoenix), unknown)?, Parting::Release);
        assert_eq!(parting(true, None, Ok(Verge::Data))?, Parting::Keep);
        assert_eq!(parting(true, Some(&other), Ok(Verge::Running))?, Parting::Keep);
        Ok(())
    }

    #[test]
    fn process_probe_distinguishes_the_client_from_both_services() {
        for name in [
            "Clash Verge.EXE",
            "clash-verge",
            "/Applications/Clash Verge.app/Contents/MacOS/clash-verge",
        ] {
            assert!(is_verge_process(name));
        }
        for name in [
            "clash-phoenix.exe",
            "clash-verge-service.exe",
            "clash-verge-ser",
            "verge-mihomo",
        ] {
            assert!(!is_verge_process(name));
        }
    }
}
