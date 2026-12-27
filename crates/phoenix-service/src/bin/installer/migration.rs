//! Retire the old registration only after the replacement succeeded. Leave the old
//! state and binaries alone. An old uninstaller would also delete Verge's cores.
use anyhow::{Result, ensure};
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

// An idle service can lack an owner record. Only NSIS can then prove an upgrade
// by finding the previous Phoenix payload beside the new installer.
fn may_retire(previous_bundle: bool, owner: Option<&Path>, verge: Result<Verge>) -> Result<bool> {
    let phoenix = match owner {
        Some(path) => path.is_absolute() && path.ends_with(phoenix_service::MACOS_APP_BUNDLE_ID),
        None => previous_bundle,
    };
    Ok(phoenix && verge? == Verge::Absent)
}

fn eligible(state: &Path, previous_bundle: bool) -> Result<bool> {
    let path = state.join("active-owner.json");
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
    may_retire(previous_bundle, owner.as_deref(), platform::verge_presence())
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

pub(super) fn retire_shared_service() {
    if !cfg!(feature = "test")
        && let Err(error) = platform::retire()
    {
        eprintln!("Could not retire the shared Clash Verge service: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_phoenix_upgrade_with_no_sign_of_verge_can_retire_the_shared_service() -> Result<()> {
        let phoenix = std::env::temp_dir().join(phoenix_service::MACOS_APP_BUNDLE_ID);
        let other = std::env::temp_dir().join(VERGE_ID);
        assert!(may_retire(false, Some(&phoenix), Ok(Verge::Absent))?);
        assert!(may_retire(true, None, Ok(Verge::Absent))?);
        assert!(!may_retire(false, None, Ok(Verge::Absent))?);
        assert!(!may_retire(true, Some(&other), Ok(Verge::Absent))?);
        for presence in [Verge::Installed, Verge::Running, Verge::Data] {
            assert!(!may_retire(true, Some(&phoenix), Ok(presence))?);
        }
        assert!(may_retire(true, Some(&phoenix), Err(anyhow::anyhow!("incomplete scan"))).is_err());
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
