use super::{OLD_SLUG, Parting, VERGE_ID, Verge, check_profiles, is_verge_process, plan, settle};
use crate::shared::run_command;
use anyhow::{Result, ensure};
use std::{path::Path, process::Command};

pub(super) fn verge_presence() -> Result<Verge> {
    #[cfg(target_os = "linux")]
    let found = {
        for directory in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).chain([
            "/usr/bin".into(),
            "/usr/local/bin".into(),
            "/opt/clash-verge".into(),
        ]) {
            if directory.join("clash-verge").try_exists()? {
                return Ok(Verge::Installed);
            }
        }
        if let Some(data) = std::env::var_os("XDG_DATA_HOME")
            && Path::new(&data).join(VERGE_ID).try_exists()?
        {
            return Ok(Verge::Data);
        }
        let check = |home: &Path| -> Result<Verge> {
            if home.join(".local/bin/clash-verge").try_exists()? {
                return Ok(Verge::Installed);
            }
            if home.join(".local/share").join(VERGE_ID).try_exists()?
                || home.join(".config").join(VERGE_ID).try_exists()?
            {
                return Ok(Verge::Data);
            }
            Ok(Verge::Absent)
        };
        let root = check(Path::new("/root"))?;
        if root != Verge::Absent {
            return Ok(root);
        }
        check_profiles(Path::new("/home"), check)?
    };
    #[cfg(target_os = "macos")]
    let found = {
        let check = |home: &Path| -> Result<Verge> {
            if home.join("Applications/Clash Verge.app").try_exists()? {
                return Ok(Verge::Installed);
            }
            if home.join("Library/Application Support").join(VERGE_ID).try_exists()? {
                return Ok(Verge::Data);
            }
            Ok(Verge::Absent)
        };
        for root in ["/", "/var/root"] {
            let found = check(Path::new(root))?;
            if found != Verge::Absent {
                return Ok(found);
            }
        }
        check_profiles(Path::new("/Users"), check)?
    };
    if found != Verge::Absent {
        return Ok(found);
    }
    let output = Command::new("/bin/ps").args(["-axo", "comm="]).output()?;
    ensure!(
        output.status.success() && !output.stdout.is_empty(),
        "cannot list processes"
    );
    if std::str::from_utf8(&output.stdout)?
        .lines()
        .any(|line| is_verge_process(line.trim()))
    {
        return Ok(Verge::Running);
    }
    Ok(Verge::Absent)
}

// A mask, alias or replacement unit is not the registration the old installer wrote.
fn owns_registration(path: &Path, command: &str) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(std::fs::read_to_string(path)?
            .lines()
            .any(|line| line.trim() == command)),
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn part() -> Result<()> {
    let state = Path::new("/var/lib").join(OLD_SLUG);
    let openrc = crate::shared::openrc_booted();
    let unit = format!("{OLD_SLUG}.service");
    let image = state.join("bin").join(OLD_SLUG);
    let (file, command) = if openrc {
        (
            Path::new("/etc/init.d").join(OLD_SLUG),
            format!("command=\"{}\"", image.display()),
        )
    } else {
        (
            Path::new("/etc/systemd/system").join(&unit),
            format!("ExecStart={}", image.display()),
        )
    };
    if !owns_registration(&file, &command)? {
        return Ok(());
    }
    if plan(&state, false)? == Parting::Keep {
        return Ok(());
    }
    let (manager, stop, start, query) = if openrc {
        (
            "rc-service",
            [OLD_SLUG, "stop"],
            [OLD_SLUG, "start"],
            [OLD_SLUG, "status"],
        )
    } else {
        ("systemctl", ["stop", &unit], ["start", &unit], ["is-active", &unit])
    };
    let running = crate::shared::system_command(manager)?
        .args(query)
        .output()?
        .status
        .success();
    if running {
        run_command(manager, &stop, false)?;
    }
    let settled = settle(&state, false);
    if matches!(settled, Ok(Parting::Retire)) {
        if !openrc {
            run_command("systemctl", &["disable", &unit], false)?;
        } else if Path::new("/etc/runlevels/default").join(OLD_SLUG).try_exists()? {
            run_command("rc-update", &["del", OLD_SLUG, "default"], false)?;
        }
        std::fs::remove_file(file)?;
        if !openrc {
            run_command("systemctl", &["daemon-reload"], false)?;
        }
    } else if running {
        run_command(manager, &start, false)?;
    }
    settled.map(drop)
}

#[cfg(target_os = "macos")]
pub(super) fn part() -> Result<()> {
    let state = Path::new("/Library/Application Support").join(OLD_SLUG);
    let id = format!("{VERGE_ID}.service");
    let file = Path::new("/Library/LaunchDaemons").join(format!("{id}.plist"));
    let program = format!("<string>/Library/PrivilegedHelperTools/{id}.bundle/Contents/MacOS/{OLD_SLUG}</string>");
    if !owns_registration(&file, &program)? {
        return Ok(());
    }
    if plan(&state, false)? == Parting::Keep {
        return Ok(());
    }
    let target = format!("system/{id}");
    let loaded = crate::probe_launchd_service(&target, false)? == crate::LaunchdInstallPlan::Bootout;
    if loaded {
        run_command("launchctl", &["bootout", &target], false)?;
    }
    let settled = settle(&state, false);
    if matches!(settled, Ok(Parting::Retire)) {
        std::fs::remove_file(file)?;
    } else if loaded {
        run_command("launchctl", &["bootstrap", "system", &file.to_string_lossy()], false)?;
    }
    settled.map(drop)
}
