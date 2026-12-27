//! In-app Clash core upgrades.
//!
//! The core replaces itself by truncating its own running executable in place, which macOS
//! kills under Hardened Runtime and which leaves a 0-byte core behind when interrupted
//! (clash-verge-rev#6834). Verge downloads the release itself instead, stages a verified
//! copy beside the managed core and renames it into place: `rename` never touches the inode
//! the running core is executing from, so no page validation can fail.

use crate::{
    config::{ClashCore, Config},
    core::{
        CoreManager,
        manager::RunningMode,
        notify::{Refresh, announce},
        updater::DownloadEvent,
    },
    utils::{
        dirs,
        network::{NetworkManager, ProxyType},
    },
};
use anyhow::{Context as _, Result, anyhow, bail};
use phoenix_logging::{Type, logging};
use sha2::{Digest as _, Sha256};
use std::{
    ffi::OsStr,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const RELEASE_VERSION_URL: &str = "https://github.com/MetaCubeX/mihomo/releases/latest/download/version.txt";
const ALPHA_BASE_URL: &str = "https://github.com/MetaCubeX/mihomo/releases/download/Prerelease-Alpha";
const RELEASE_DOWNLOAD_URL: &str = "https://github.com/MetaCubeX/mihomo/releases/download";
const CLASH_RS_RELEASE_VERSION_URL: &str = "https://github.com/oxi-proxy/clash-rs/releases/latest/download/version.txt";
const CLASH_RS_ALPHA_VERSION_URL: &str = "https://github.com/oxi-proxy/clash-rs/releases/download/latest/version.txt";
const MEOW_RELEASES_ATOM_URL: &str = "https://github.com/meow-rs/meow-rs/releases.atom";
const VERSION_TIMEOUT_SECS: u64 = 20;
const PACKAGE_STALL_SECS: u64 = 30;
/// Well above any real core package, low enough that a wrong response cannot exhaust memory.
const MAX_PACKAGE_BYTES: usize = 128 * 1024 * 1024;
/// Mihomo alone unpacks to more than 64 MiB.
const MAX_UNPACKED_CORE_BYTES: usize = 128 * 1024 * 1024;
const MAX_UNPACKED_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 64 * 1024;
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

static STAGING_GENERATION: AtomicU64 = AtomicU64::new(0);
/// `.rollback` and `.old` are fixed paths, so two upgrades must not overlap.
static UPGRADE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static DOWNLOAD_CANCEL: parking_lot::Mutex<Option<CancellationToken>> = parking_lot::Mutex::new(None);

#[derive(Debug)]
pub struct CoreUpgradeReport {
    /// False when the managed core was already at the latest version.
    pub upgraded: bool,
}

/// A core as the core manager lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreStatus {
    pub core: ClashCore,
    pub installed: bool,
    /// What the installed executable reports, or `None` when it is missing or cannot say.
    pub version: Option<std::string::String>,
}

pub async fn core_statuses() -> Vec<CoreStatus> {
    let mut probes = Vec::with_capacity(ClashCore::ALL.len());
    for core in ClashCore::ALL {
        let path = dirs::clash_core_path(core).ok();
        let installed = path.as_ref().is_some_and(|path| path.is_file());
        let probe = if installed {
            path.map(|path| tokio::task::spawn_blocking(move || read_core_version(core, &path)))
        } else {
            None
        };
        probes.push((core, installed, probe));
    }

    let mut statuses = Vec::with_capacity(probes.len());
    for (core, installed, probe) in probes {
        let version = match probe {
            Some(probe) => probe.await.ok().and_then(Result::ok),
            None => None,
        };
        statuses.push(CoreStatus {
            core,
            installed,
            version,
        });
    }
    statuses
}

/// The newest version of `core` upstream publishes for this platform.
pub async fn latest_core_version(core: ClashCore) -> Result<std::string::String> {
    let (_, version) = resolve_latest_version(core).await?;
    release_for(core, &version)?;
    Ok(version)
}

/// Whether an installed `version` is the build that [`latest_core_version`] named.
pub fn is_latest_core(core: ClashCore, version: &str, latest: &str) -> bool {
    versions_match(core, version, latest)
}

#[tracing::instrument(skip_all, level = "debug", fields(core = %core.id(), force, from, to))]
pub async fn upgrade_core(
    core: ClashCore,
    force: bool,
    on_event: impl Fn(DownloadEvent) + Sync,
) -> Result<CoreUpgradeReport> {
    let _serialized = UPGRADE_LOCK.lock().await;
    let selected = Config::verge().await.latest_arc().get_valid_clash_core() == core;
    let target = dirs::clash_core_path(core)?;

    // A core already broken by the in-place updater cannot report a version; upgrading is the repair.
    let installed = read_core_version(core, &target).unwrap_or_else(|error| {
        logging!(warn, Type::Core, "core upgrade: unreadable installed core: {error:#}");
        std::string::String::new()
    });

    let (proxy, latest) = resolve_latest_version(core).await?;
    let span = tracing::Span::current();
    span.record("from", tracing::field::display(&installed));
    span.record("to", tracing::field::display(&latest));
    logging!(debug, Type::Core, "core upgrade: latest version resolved via {proxy:?}");

    if !force && is_latest_core(core, &installed, &latest) {
        return Ok(CoreUpgradeReport { upgraded: false });
    }

    let release = release_for(core, &latest)?;
    let package = download_package(proxy, core, &release, &on_event).await?;
    let staged = stage_core(core, &target, &package, &latest, release.format)?;

    if !selected {
        // Selecting the core hands these bytes to the Service.
        staged.publish(&target)?;
        #[cfg(windows)]
        let _ = std::fs::remove_file(target.with_extension("old"));
        return Ok(CoreUpgradeReport { upgraded: true });
    }

    // A hard link keeps the previous core reachable without touching the inode the running
    // core executes from, so publishing below stays one atomic rename.
    let rollback = target.with_file_name(format!(".{}.rollback", core.id()));
    let _ = std::fs::remove_file(&rollback);
    // Nothing to roll back to when the core we are replacing could not report a version.
    let restorable = !installed.is_empty() && std::fs::hard_link(&target, &rollback).is_ok();

    // Decided before anything can crash: after a failed restart the mode reads NotRunning, which
    // says nothing about whether this upgrade went through the Service.
    let service_mode = matches!(*CoreManager::global().get_running_mode(), RunningMode::Service);

    let mut result = staged.publish(&target);
    // The Service executes its own administrator-approved copy, never this file; hand the new
    // bytes over before the restart below asks for them, or a service-mode restart would keep
    // running the previous core while the app reports the new version. Sidecar mode runs the
    // file directly and gets no elevation prompt.
    let service_staging = if result.is_ok() && service_mode {
        result =
            crate::core::service::stage_approved_core(&target).context("core replaced but not accepted by the service");
        if result.is_ok() {
            ServiceStaging::Succeeded
        } else {
            ServiceStaging::Refused
        }
    } else {
        ServiceStaging::NotAttempted
    };
    if result.is_ok() {
        result = CoreManager::global()
            .restart_core()
            .await
            .context("core replaced but failed to restart");
    }

    if let Err(error) = result {
        // Put the previous core back when its file is gone or its process is down. A failure
        // after the new core started must keep the new file instead. A service that refused the
        // new core also restores: leaving the new file would make a retry read the new version
        // and report nothing to do while the service keeps running the old core.
        let core_is_down = matches!(*CoreManager::global().get_running_mode(), RunningMode::NotRunning);
        if restorable
            && (matches!(service_staging, ServiceStaging::Refused) || core_is_down || !target.exists())
            && std::fs::rename(&rollback, &target).is_ok()
        {
            logging!(warn, Type::Core, "core upgrade: rolled back to {installed:?}");
            // Only a staging that SUCCEEDED left the failing bytes in the approved copy, and only
            // then must the restore reach it too — otherwise the restart below would spawn the
            // very core that just failed. Refused or never-attempted staging left the approved
            // copy untouched, and re-staging would raise an elevation prompt for a no-op. This is
            // deliberately not gated on the current running mode, which reads NotRunning after
            // the very crash being rolled back.
            if matches!(service_staging, ServiceStaging::Succeeded)
                && let Err(stage_error) = crate::core::service::stage_approved_core(&target)
            {
                logging!(
                    warn,
                    Type::Core,
                    "core upgrade: could not restore the service copy: {stage_error:#}"
                );
            }
            if core_is_down {
                let _ = CoreManager::global().restart_core().await;
            }
        }
        // Renaming one hard link over the other succeeds without consuming the name.
        let _ = std::fs::remove_file(&rollback);
        // Redundant once the rollback link exists; without one it is the only copy left.
        #[cfg(windows)]
        if restorable {
            let _ = std::fs::remove_file(target.with_extension("old"));
        }
        return Err(error);
    }
    let _ = std::fs::remove_file(&rollback);
    // The displaced core could not be deleted while it was still executing.
    #[cfg(windows)]
    let _ = std::fs::remove_file(target.with_extension("old"));

    announce(Refresh::Clash);
    Ok(CoreUpgradeReport { upgraded: true })
}

/// Whether this upgrade handed bytes to the Service's approved core directory.
///
/// Three states matter, not two: a staging that never ran (publish failed, or sidecar mode) left
/// the approved copy alone just like a refused one, but only a SUCCEEDED staging obliges the
/// rollback path to restore that copy as well. A user who upgrades in sidecar mode and later
/// switches to service mode runs the previously approved core until the next elevated
/// (re)install or upgrade; the Service logs that drift on every spawn.
#[derive(Clone, Copy)]
enum ServiceStaging {
    NotAttempted,
    Succeeded,
    Refused,
}

pub fn is_core_installed(core: ClashCore) -> Result<bool> {
    Ok(dirs::clash_core_path(core)?.is_file())
}

/// Installs a core that is not bundled with the app; returns false when cancelled.
pub async fn download_core(core: ClashCore, on_event: impl Fn(DownloadEvent) + Sync) -> Result<bool> {
    if core.is_bundled() {
        bail!("clash core {} cannot be downloaded", core.id());
    }
    // A download waiting here has no cancel token yet, so it must not queue behind an upgrade.
    let _serialized = UPGRADE_LOCK
        .try_lock()
        .context("another core upgrade or download is in progress")?;
    let target = dirs::clash_core_path(core)?;
    if target.is_file() {
        return Ok(true);
    }

    let cancel = CancellationToken::new();
    *DOWNLOAD_CANCEL.lock() = Some(cancel.clone());
    let installed = tokio::select! {
        installed = install_core(core, &target, &on_event) => installed,
        () = cancel.cancelled() => Ok(()),
    };
    DOWNLOAD_CANCEL.lock().take();
    installed?;
    // A cancel that raced the last poll still wins.
    Ok(!cancel.is_cancelled())
}

pub fn cancel_core_download() {
    // Cancelled under the lock, so the state `download_core` reads after taking the token back is final.
    let mut slot = DOWNLOAD_CANCEL.lock();
    if let Some(cancel) = slot.take() {
        cancel.cancel();
    }
}

async fn install_core(core: ClashCore, target: &Path, on_event: &(dyn Fn(DownloadEvent) + Sync)) -> Result<()> {
    let (proxy, latest) = resolve_latest_version(core).await?;
    let release = release_for(core, &latest)?;
    let package = download_package(proxy, core, &release, on_event).await?;
    if let Some(directory) = target.parent() {
        std::fs::create_dir_all(directory).with_context(|| format!("failed to create {}", directory.display()))?;
    }
    stage_core(core, target, &package, &latest, release.format)?.publish(target)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageFormat {
    MihomoZip,
    MihomoGzip,
    Raw,
    MeowZip,
    MeowTarGz,
}

struct ChecksumSource {
    url: String,
    asset: String,
}

struct CoreRelease {
    asset: String,
    url: String,
    checksum: Option<ChecksumSource>,
    format: PackageFormat,
}

fn release_for(core: ClashCore, version: &str) -> Result<CoreRelease> {
    release_for_platform(core, version, std::env::consts::OS, std::env::consts::ARCH)
}

fn release_for_platform(core: ClashCore, version: &str, os: &str, arch: &str) -> Result<CoreRelease> {
    if !is_usable_version(version) {
        bail!("unusable {} version: {version:?}", core.display_name());
    }

    match core.family() {
        crate::config::CoreFamily::Mihomo => {
            let asset_base = mihomo_asset_base_name(core.is_alpha(), os, arch)?;
            let (extension, format) = if os == "windows" {
                ("zip", PackageFormat::MihomoZip)
            } else {
                ("gz", PackageFormat::MihomoGzip)
            };
            let url = if core.is_alpha() {
                format!("{ALPHA_BASE_URL}/{asset_base}-{version}.{extension}")
            } else {
                format!("{RELEASE_DOWNLOAD_URL}/{version}/{asset_base}-{version}.{extension}")
            };
            Ok(CoreRelease {
                asset: format!("{asset_base}-{version}.{extension}"),
                url,
                checksum: None,
                format,
            })
        }
        crate::config::CoreFamily::ClashRs => {
            let asset = clash_rs_asset_name(os, arch)?;
            let tag = if core.is_alpha() {
                "latest".to_owned()
            } else {
                format!("v{version}")
            };
            let base = format!("https://github.com/oxi-proxy/clash-rs/releases/download/{tag}");
            Ok(CoreRelease {
                asset: asset.to_owned(),
                url: format!("{base}/{asset}"),
                checksum: Some(ChecksumSource {
                    url: format!("{base}/SHA256SUMS"),
                    asset: asset.to_owned(),
                }),
                format: PackageFormat::Raw,
            })
        }
        crate::config::CoreFamily::Meow => {
            let asset_suffix = meow_asset_suffix(os, arch)?;
            let (release_tag, asset_tag) = if core.is_alpha() {
                let hash = version
                    .strip_prefix("alpha+")
                    .context("Meow Alpha version has no release commit")?;
                ("Prerelease-Alpha".to_owned(), format!("alpha-{hash}"))
            } else {
                let tag = format!("v{version}");
                (tag.clone(), tag)
            };
            let extension = if os == "windows" { "zip" } else { "tar.gz" };
            let asset = format!("meow-{asset_tag}-{asset_suffix}.{extension}");
            let url = format!("https://github.com/meow-rs/meow-rs/releases/download/{release_tag}/{asset}");
            Ok(CoreRelease {
                checksum: Some(ChecksumSource {
                    url: format!("{url}.sha256"),
                    asset: asset.clone(),
                }),
                asset,
                url,
                format: if os == "windows" {
                    PackageFormat::MeowZip
                } else {
                    PackageFormat::MeowTarGz
                },
            })
        }
    }
}

fn mihomo_asset_base_name(alpha: bool, os: &str, arch: &str) -> Result<&'static str> {
    let unsupported = || anyhow!("no mihomo release asset for {os}-{arch}");
    let name = if os == "windows" {
        match arch {
            "x86_64" => "mihomo-windows-amd64-v2",
            "x86" => "mihomo-windows-386",
            "aarch64" => "mihomo-windows-arm64",
            _ => return Err(unsupported()),
        }
    } else if os == "macos" {
        match arch {
            "x86_64" if alpha => "mihomo-darwin-amd64-v1-go122",
            "x86_64" => "mihomo-darwin-amd64-v2-go122",
            "aarch64" => "mihomo-darwin-arm64-go122",
            _ => return Err(unsupported()),
        }
    } else if os == "linux" {
        match arch {
            "x86_64" => "mihomo-linux-amd64-v2",
            "x86" => "mihomo-linux-386",
            "aarch64" => "mihomo-linux-arm64",
            "arm" => "mihomo-linux-armv7",
            "riscv64" => "mihomo-linux-riscv64",
            "loongarch64" => "mihomo-linux-loong64",
            _ => return Err(unsupported()),
        }
    } else {
        return Err(unsupported());
    };
    Ok(name)
}

fn clash_rs_asset_name(os: &str, arch: &str) -> Result<&'static str> {
    let asset = match (os, arch) {
        ("windows", "x86_64") => "clash-rs-x86_64-pc-windows-msvc-static-crt.exe",
        ("windows", "x86") => "clash-rs-i686-pc-windows-msvc-static-crt.exe",
        ("windows", "aarch64") => "clash-rs-aarch64-pc-windows-msvc-static-crt.exe",
        ("macos", "x86_64") => "clash-rs-x86_64-apple-darwin",
        ("macos", "aarch64") => "clash-rs-aarch64-apple-darwin",
        ("linux", "x86_64") => "clash-rs-x86_64-unknown-linux-gnu-static-crt",
        ("linux", "x86") => "clash-rs-i686-unknown-linux-musl",
        ("linux", "aarch64") => "clash-rs-aarch64-unknown-linux-gnu",
        ("linux", "arm") => "clash-rs-armv7-unknown-linux-gnueabihf",
        ("linux", "riscv64") => "clash-rs-riscv64gc-unknown-linux-gnu",
        _ => bail!("no Clash Rust release asset for {os}-{arch}"),
    };
    Ok(asset)
}

fn meow_asset_suffix(os: &str, arch: &str) -> Result<&'static str> {
    let asset = match (os, arch) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("windows", "x86") => "i686-pc-windows-msvc",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("linux", "riscv64") => "riscv64gc-unknown-linux-musl",
        ("linux", "arm") => "armv7-unknown-linux-musleabihf",
        _ => bail!("no Meow release asset for {os}-{arch}"),
    };
    Ok(asset)
}

/// Returns the proxy that reached GitHub so the package and checksum reuse it.
#[tracing::instrument(skip_all, level = "debug", fields(core = %core.id()))]
async fn resolve_latest_version(core: ClashCore) -> Result<(ProxyType, std::string::String)> {
    let url = match core.family() {
        crate::config::CoreFamily::Mihomo if core.is_alpha() => format!("{ALPHA_BASE_URL}/version.txt"),
        crate::config::CoreFamily::Mihomo => RELEASE_VERSION_URL.to_owned(),
        crate::config::CoreFamily::ClashRs if core.is_alpha() => CLASH_RS_ALPHA_VERSION_URL.to_owned(),
        crate::config::CoreFamily::ClashRs => CLASH_RS_RELEASE_VERSION_URL.to_owned(),
        crate::config::CoreFamily::Meow => MEOW_RELEASES_ATOM_URL.to_owned(),
    };
    let mut last_error = None;

    for proxy in [ProxyType::Localhost, ProxyType::System, ProxyType::None] {
        let attempt = NetworkManager::new()
            .get(&url, proxy, Some(VERSION_TIMEOUT_SECS), None, false)
            .await;

        match attempt {
            Ok(response) if response.status().is_success() => {
                // An error page answered with 200 must not become a version, nor reach the URL.
                match parse_latest_version(core, response.text()) {
                    Ok(version) => return Ok((proxy, version)),
                    Err(error) => {
                        logging!(
                            warn,
                            Type::Core,
                            "core upgrade: {url} returned unusable release metadata: {error:#}"
                        );
                        last_error = Some(error.context(format!("{url} returned unusable release metadata")));
                    }
                }
            }
            Ok(response) => {
                logging!(
                    debug,
                    Type::Core,
                    "core upgrade: version probe via {proxy:?}: status {}",
                    response.status()
                );
                last_error = Some(anyhow!("{url} returned status {}", response.status()));
            }
            Err(error) => {
                logging!(
                    debug,
                    Type::Core,
                    "core upgrade: version probe via {proxy:?} failed: {error:#}"
                );
                last_error = Some(error.context(format!("{proxy:?} could not reach {url}")));
            }
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("failed to read the latest core version from {url}")))
}

fn parse_latest_version(core: ClashCore, metadata: &str) -> Result<String> {
    let version = match core.family() {
        crate::config::CoreFamily::Mihomo | crate::config::CoreFamily::ClashRs => metadata.trim().to_owned(),
        crate::config::CoreFamily::Meow => parse_meow_release_version(metadata, core.is_alpha())?,
    };
    if !is_usable_version(&version) {
        bail!("unusable version {version:?}");
    }
    Ok(version)
}

fn parse_meow_release_version(feed: &str, alpha: bool) -> Result<String> {
    let mut stable: Option<semver::Version> = None;
    for entry in feed.split("<entry>").skip(1) {
        let Some(title) = entry
            .split_once("<title>")
            .and_then(|(_, rest)| rest.split_once("</title>"))
            .map(|(title, _)| title.trim())
        else {
            continue;
        };
        if alpha {
            if let Some(hash) = title
                .strip_prefix("Prerelease-Alpha (")
                .and_then(|title| title.strip_suffix(')'))
                && (7..=40).contains(&hash.len())
                && hash.chars().all(|character| character.is_ascii_hexdigit())
            {
                // The rolling release feed publishes only its short commit. The binary's full
                // semver is checked after its checksum-verified package is staged.
                return Ok(format!("alpha+{}", hash.to_ascii_lowercase()));
            }
        } else {
            // The feed also lists release candidates, and later fixes for older versions.
            let version = semver::Version::parse(title.strip_prefix('v').unwrap_or(title)).ok();
            stable = stable.max(version.filter(|version| version.pre.is_empty()));
        }
    }
    stable.map(|version| version.to_string()).with_context(|| {
        format!(
            "the Meow release feed has no matching {} entry",
            if alpha { "alpha" } else { "stable" }
        )
    })
}

/// Keeps error pages, and anything that could steer the package URL, out of the version.
fn is_usable_version(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_alphanumeric())
        && version.len() <= 64
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

async fn download_package(
    proxy: ProxyType,
    core: ClashCore,
    release: &CoreRelease,
    on_event: &(dyn Fn(DownloadEvent) + Sync),
) -> Result<Vec<u8>> {
    if let Some(checksum) = &release.checksum {
        let contents = download_bytes(proxy, &checksum.url, MAX_CHECKSUM_BYTES)
            .await
            .with_context(|| format!("failed to download the checksum for {}", release.asset))?;
        let contents = std::str::from_utf8(&contents).context("checksum file is not UTF-8")?;
        let expected = parse_checksum(contents, &checksum.asset)
            .with_context(|| format!("checksum for {} is missing or invalid", release.asset))?;

        let package = download_package_bytes(proxy, core, release, on_event).await?;
        verify_checksum(&package, &expected).with_context(|| format!("checksum mismatch for {}", release.asset))?;
        on_event(DownloadEvent::Finished);
        return Ok(package);
    }

    let package = download_package_bytes(proxy, core, release, on_event).await?;
    on_event(DownloadEvent::Finished);
    Ok(package)
}

async fn download_package_bytes(
    proxy: ProxyType,
    core: ClashCore,
    release: &CoreRelease,
    on_event: &(dyn Fn(DownloadEvent) + Sync),
) -> Result<Vec<u8>> {
    logging!(info, Type::Core, "core upgrade: downloading {}", release.url);

    let started = AtomicBool::new(false);
    let package = NetworkManager::new()
        .get_bytes(
            &release.url,
            proxy,
            PACKAGE_STALL_SECS,
            MAX_PACKAGE_BYTES,
            &|chunk_length, content_length| {
                if !started.swap(true, Ordering::Relaxed) {
                    on_event(DownloadEvent::Started { content_length });
                }
                on_event(DownloadEvent::Progress { chunk_length });
            },
        )
        .await
        .with_context(|| format!("failed to download {}", release.url))?;
    if release.checksum.is_some() {
        // Do not let an unverified package reach archive parsing or a version probe.
        logging!(
            debug,
            Type::Core,
            "core upgrade: downloaded checksummed {} package",
            core.id()
        );
    }
    Ok(package)
}

async fn download_bytes(proxy: ProxyType, url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    NetworkManager::new()
        .get_bytes(url, proxy, PACKAGE_STALL_SECS, max_bytes, &|_, _| {})
        .await
        .with_context(|| format!("failed to download {url}"))
}

fn parse_checksum(contents: &str, asset: &str) -> Result<String> {
    let mut found = None;
    for line in contents.lines() {
        let mut fields = line.split_whitespace();
        let Some(digest) = fields.next() else { continue };
        let Some(filename) = fields.next() else { continue };
        if fields.next().is_some() || filename.strip_prefix('*').unwrap_or(filename) != asset {
            continue;
        }
        if digest.len() != 64 || !digest.chars().all(|character| character.is_ascii_hexdigit()) {
            bail!("invalid SHA-256 for {asset}");
        }
        if found.is_some() {
            bail!("duplicate SHA-256 entries for {asset}");
        }
        found = Some(digest.to_ascii_lowercase());
    }
    found.with_context(|| format!("no SHA-256 entry for {asset}"))
}

fn verify_checksum(package: &[u8], expected: &str) -> Result<()> {
    let digest = Sha256::digest(package);
    let actual = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    if actual != expected {
        bail!("expected {expected}, received {actual}");
    }
    Ok(())
}

fn versions_match(core: ClashCore, version: &str, latest: &str) -> bool {
    if core == ClashCore::MeowAlpha {
        return latest
            .strip_prefix("alpha+")
            .is_some_and(|hash| version.ends_with(&format!("-alpha+{hash}")));
    }
    version == latest
}

/// A staged core that is removed unless publishing renamed it away.
struct StagedCore {
    path: PathBuf,
}

impl Drop for StagedCore {
    fn drop(&mut self) {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => logging!(
                warn,
                Type::Core,
                "core upgrade: failed to clean {}: {error}",
                self.path.display()
            ),
        }
    }
}

/// Unpacks, permits, signs and runs the new core before it is allowed anywhere near the
/// live path, so a bad download can never replace a working core.
fn stage_core(
    core: ClashCore,
    target: &Path,
    package: &[u8],
    version: &str,
    format: PackageFormat,
) -> Result<StagedCore> {
    let directory = target
        .parent()
        .with_context(|| format!("the managed core has no parent directory: {}", target.display()))?;
    let core_name = target
        .file_name()
        .with_context(|| format!("the managed core has no file name: {}", target.display()))?;

    let (path, mut file) = create_staging_file(directory, core_name)?;
    let staged = StagedCore { path };

    unpack(package, &mut file, format)
        .with_context(|| format!("failed to unpack the {} package for {version}", core.display_name()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let mut permissions = file
            .metadata()
            .with_context(|| format!("failed to inspect {}", staged.path.display()))?
            .permissions();
        permissions.set_mode(0o755);
        file.set_permissions(permissions)
            .with_context(|| format!("failed to make {} executable", staged.path.display()))?;
    }

    file.sync_all()
        .with_context(|| format!("failed to flush {}", staged.path.display()))?;
    drop(file);

    let staged_version = read_core_version(core, &staged.path).context("the staged core is not runnable")?;
    if !versions_match(core, &staged_version, version) {
        bail!("the staged core reports {staged_version}, expected {version}");
    }

    Ok(staged)
}

fn create_staging_file(directory: &Path, core_name: &OsStr) -> Result<(PathBuf, File)> {
    use phoenix_task::retry::{RetryError, RetryPolicy, retry_sync};
    retry_sync(
        RetryPolicy::fixed(
            std::num::NonZeroUsize::MIN.saturating_add(31),
            std::time::Duration::ZERO,
        ),
        |_| {
            let generation = STAGING_GENERATION.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(
                ".{}.{}.{generation}.tmp",
                core_name.to_string_lossy(),
                std::process::id()
            ));

            match File::options().write(true).create_new(true).open(&path) {
                Ok(file) => Ok((path, file)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(RetryError::Retry(
                    anyhow::anyhow!("failed to create a unique staging file in {}", directory.display()),
                )),
                Err(error) => Err(RetryError::Stop(
                    anyhow::Error::from(error).context(format!("failed to create {}", path.display())),
                )),
            }
        },
    )
}

fn unpack(package: &[u8], out: &mut File, format: PackageFormat) -> Result<()> {
    match format {
        PackageFormat::Raw => copy_limited(std::io::Cursor::new(package), out, MAX_UNPACKED_CORE_BYTES),
        PackageFormat::MihomoZip => unpack_zip(package, out, None),
        PackageFormat::MihomoGzip => {
            let decoder = flate2::read::GzDecoder::new(package);
            copy_limited(decoder, out, MAX_UNPACKED_CORE_BYTES)
        }
        PackageFormat::MeowZip => {
            let executable = if cfg!(windows) { "meow.exe" } else { "meow" };
            unpack_zip(package, out, Some(executable))
        }
        PackageFormat::MeowTarGz => unpack_tar_gz(package, out),
    }
}

fn unpack_zip(package: &[u8], out: &mut File, executable: Option<&str>) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package)).context("invalid core archive")?;
    let index = if let Some(executable) = executable {
        let mut found = None;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).context("invalid ZIP entry")?;
            let name = entry.name()?;
            let basename = name.rsplit('/').next().unwrap_or_default();
            if entry.is_file() && basename == executable && found.replace(index).is_some() {
                bail!("the core archive contains multiple {executable} files");
            }
        }
        found.with_context(|| format!("the core archive has no {executable} executable"))?
    } else {
        if archive.is_empty() {
            bail!("the core archive is empty");
        }
        0
    };
    let mut entry = archive.by_index(index).context("invalid core archive entry")?;
    copy_limited(&mut entry, out, MAX_UNPACKED_CORE_BYTES)
}

fn unpack_tar_gz(package: &[u8], out: &mut File) -> Result<()> {
    let decoder = flate2::read::GzDecoder::new(package);
    let limited = decoder.take(MAX_UNPACKED_ARCHIVE_BYTES as u64 + 1);
    let mut archive = tar::Archive::new(limited);
    for entry in archive.entries().context("invalid Meow tar archive")? {
        let mut entry = entry.context("invalid Meow tar entry")?;
        if entry.header().entry_type().is_file()
            && entry
                .path()
                .ok()
                .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
                .as_deref()
                == Some("meow")
        {
            return copy_limited(&mut entry, out, MAX_UNPACKED_CORE_BYTES);
        }
    }
    bail!("the Meow tar archive has no meow executable")
}

fn copy_limited(mut input: impl Read, out: &mut File, max_bytes: usize) -> Result<()> {
    let copied =
        std::io::copy(&mut input.by_ref().take(max_bytes as u64 + 1), out).context("failed to extract the core")?;
    if copied > max_bytes as u64 {
        bail!("the unpacked core exceeded the {max_bytes} byte limit");
    }
    Ok(())
}

impl StagedCore {
    #[cfg(not(windows))]
    fn publish(self, target: &Path) -> Result<()> {
        std::fs::rename(&self.path, target)
            .with_context(|| format!("failed to publish the core to {}", target.display()))
    }

    #[cfg(windows)]
    fn publish(self, target: &Path) -> Result<()> {
        if std::fs::rename(&self.path, target).is_ok() {
            return Ok(());
        }

        // A running executable cannot be replaced on Windows, but it can be moved aside.
        let displaced = target.with_extension("old");
        let _ = std::fs::remove_file(&displaced);
        std::fs::rename(target, &displaced)
            .with_context(|| format!("failed to move the running core aside from {}", target.display()))?;

        if let Err(error) = std::fs::rename(&self.path, target) {
            // Say where the old core went when it cannot be put back either.
            return match std::fs::rename(&displaced, target) {
                Ok(()) => Err(error).with_context(|| format!("failed to publish the core to {}", target.display())),
                Err(restore) => Err(error).with_context(|| {
                    format!(
                        "failed to publish the core to {} and to restore it from {}: {restore}",
                        target.display(),
                        displaced.display()
                    )
                }),
            };
        }

        let _ = std::fs::remove_file(&displaced);
        Ok(())
    }
}

/// Keeps the `-v` probe and codesign from flashing a console window.
#[cfg(windows)]
fn new_command(program: impl AsRef<OsStr>) -> Command {
    use std::os::windows::process::CommandExt as _;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(not(windows))]
fn new_command(program: impl AsRef<OsStr>) -> Command {
    Command::new(program)
}

fn wait_for_version_output(mut child: Child, path: &Path) -> Result<std::process::Output> {
    let started = Instant::now();
    loop {
        let status = match child.try_wait() {
            Ok(status) => status,
            Err(error) => {
                if child.kill().is_ok() {
                    let _ = child.wait();
                }
                return Err(error).with_context(|| format!("failed to inspect {} -v", path.display()));
            }
        };
        match status {
            Some(_) => {
                return child
                    .wait_with_output()
                    .with_context(|| format!("failed to read {} -v", path.display()));
            }
            None if started.elapsed() >= VERSION_PROBE_TIMEOUT => {
                if child.kill().is_ok() {
                    let _ = child.wait();
                } else {
                    let _ = child.try_wait();
                }
                bail!(
                    "{} -v timed out after {} seconds",
                    path.display(),
                    VERSION_PROBE_TIMEOUT.as_secs()
                );
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

fn read_core_version(core: ClashCore, path: &Path) -> Result<std::string::String> {
    let child = new_command(path)
        .arg("-v")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to run {} -v", path.display()))?;
    let output = wait_for_version_output(child, path)?;

    if !output.status.success() {
        bail!("{} -v exited with {}", path.display(), output.status);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_version_output(core, &stdout)
        .with_context(|| format!("unexpected version output from {}: {stdout}", path.display()))
}

fn parse_version_output(core: ClashCore, output: &str) -> Result<String> {
    let mut words = output.split_whitespace();
    let version = match core.family() {
        crate::config::CoreFamily::Mihomo => {
            if words.next() != Some("Mihomo") || words.next() != Some("Meta") {
                bail!("Mihomo version prefix is missing");
            }
            words.next()
        }
        crate::config::CoreFamily::ClashRs => {
            if words.next() != Some("clash-rs") {
                bail!("Clash Rust version prefix is missing");
            }
            words.next()
        }
        crate::config::CoreFamily::Meow => {
            if words.next() != Some("Meow") || words.next() != Some("Meta") {
                bail!("Meow version prefix is missing");
            }
            words.next()
        }
    }
    .context("version token is missing")?;
    if !is_usable_version(version) {
        bail!("version token is unusable: {version:?}");
    }
    Ok(version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{
        ClashCore, PackageFormat, is_latest_core, is_usable_version, parse_checksum, parse_latest_version,
        parse_version_output, release_for_platform, unpack_tar_gz, unpack_zip, verify_checksum, versions_match,
    };
    use flate2::{Compression, write::GzEncoder};
    use sha2::{Digest as _, Sha256};
    use std::{
        fs::File,
        io::{Cursor, Write as _},
        path::PathBuf,
        sync::atomic::Ordering,
    };

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "phoenix-core-upgrade-test-{}-{}",
                std::process::id(),
                super::STAGING_GENERATION.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn version_tokens_accept_meow_build_metadata_and_reject_paths() {
        assert!(is_usable_version("v1.19.30"));
        assert!(is_usable_version("alpha-c0e43eb"));
        assert!(is_usable_version("0.33.3-alpha+d92890d"));
        for rejected in [
            "",
            ".",
            "..",
            "/etc/passwd",
            "v1.19.30 extra",
            "<html>nope</html>",
            &"v".repeat(65),
        ] {
            assert!(!is_usable_version(rejected), "accepted {rejected:?}");
        }
    }

    #[test]
    fn release_urls_and_assets_cover_each_core() {
        let cases = [
            (
                ClashCore::Mihomo,
                "v1.19.36",
                "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.36/mihomo-windows-amd64-v2-v1.19.36.zip",
                "mihomo-windows-amd64-v2-v1.19.36.zip",
                PackageFormat::MihomoZip,
            ),
            (
                ClashCore::MihomoAlpha,
                "alpha-c0e43eb",
                "https://github.com/MetaCubeX/mihomo/releases/download/Prerelease-Alpha/mihomo-windows-amd64-v2-alpha-c0e43eb.zip",
                "mihomo-windows-amd64-v2-alpha-c0e43eb.zip",
                PackageFormat::MihomoZip,
            ),
            (
                ClashCore::ClashRs,
                "0.14.1",
                "https://github.com/oxi-proxy/clash-rs/releases/download/v0.14.1/clash-rs-x86_64-pc-windows-msvc-static-crt.exe",
                "clash-rs-x86_64-pc-windows-msvc-static-crt.exe",
                PackageFormat::Raw,
            ),
            (
                ClashCore::ClashRsAlpha,
                "0.14.1-alpha+sha.fe81e34",
                "https://github.com/oxi-proxy/clash-rs/releases/download/latest/clash-rs-x86_64-pc-windows-msvc-static-crt.exe",
                "clash-rs-x86_64-pc-windows-msvc-static-crt.exe",
                PackageFormat::Raw,
            ),
            (
                ClashCore::Meow,
                "0.33.3",
                "https://github.com/meow-rs/meow-rs/releases/download/v0.33.3/meow-v0.33.3-x86_64-pc-windows-msvc.zip",
                "meow-v0.33.3-x86_64-pc-windows-msvc.zip",
                PackageFormat::MeowZip,
            ),
            (
                ClashCore::MeowAlpha,
                "alpha+d92890d",
                "https://github.com/meow-rs/meow-rs/releases/download/Prerelease-Alpha/meow-alpha-d92890d-x86_64-pc-windows-msvc.zip",
                "meow-alpha-d92890d-x86_64-pc-windows-msvc.zip",
                PackageFormat::MeowZip,
            ),
        ];

        for (core, version, url, asset, format) in cases {
            let release = release_for_platform(core, version, "windows", "x86_64").unwrap();
            assert_eq!(release.url, url, "{core:?}");
            assert_eq!(release.asset, asset, "{core:?}");
            assert_eq!(release.format, format, "{core:?}");
            match core.family() {
                crate::config::CoreFamily::Mihomo => assert!(release.checksum.is_none()),
                crate::config::CoreFamily::ClashRs => {
                    assert_eq!(
                        release.checksum.unwrap().url,
                        format!(
                            "https://github.com/oxi-proxy/clash-rs/releases/download/{}/SHA256SUMS",
                            if core.is_alpha() { "latest" } else { "v0.14.1" }
                        )
                    );
                }
                crate::config::CoreFamily::Meow => {
                    assert_eq!(release.checksum.unwrap().url, format!("{url}.sha256"));
                }
            }
        }
        let linux = release_for_platform(ClashCore::ClashRs, "0.14.1", "linux", "x86_64").unwrap();
        assert!(linux.asset.ends_with("gnu-static-crt"));
        assert!(release_for_platform(ClashCore::Meow, "0.33.3", "linux", "loongarch64").is_err());
    }

    #[test]
    fn versions_parse_from_all_core_outputs_and_meow_release_feed() {
        let outputs = [
            (
                ClashCore::Mihomo,
                "Mihomo Meta v1.19.36 windows amd64 with go1.25.0",
                "v1.19.36",
            ),
            (
                ClashCore::MihomoAlpha,
                "Mihomo Meta alpha-c0e43eb windows amd64",
                "alpha-c0e43eb",
            ),
            (ClashCore::ClashRs, "clash-rs 0.14.1", "0.14.1"),
            (
                ClashCore::ClashRsAlpha,
                "clash-rs 0.14.1-alpha+sha.fe81e34",
                "0.14.1-alpha+sha.fe81e34",
            ),
            (ClashCore::Meow, "Meow Meta 0.33.3", "0.33.3"),
            (
                ClashCore::MeowAlpha,
                "Meow Meta 0.33.3-alpha+d92890d",
                "0.33.3-alpha+d92890d",
            ),
        ];
        for (core, output, expected) in outputs {
            assert_eq!(parse_version_output(core, output).unwrap(), expected, "{core:?}");
        }

        let feed = "<feed><entry><title>Prerelease-Alpha (d92890d)</title></entry>\
                    <entry><title>v0.34.0-rc.1</title></entry><entry><title>v0.32.9</title></entry>\
                    <entry><title>v0.33.3</title></entry></feed>";
        assert_eq!(parse_latest_version(ClashCore::Meow, feed).unwrap(), "0.33.3");
        assert_eq!(
            parse_latest_version(ClashCore::MeowAlpha, feed).unwrap(),
            "alpha+d92890d"
        );
    }

    #[test]
    fn latest_comparison_handles_meow_alpha_commit_versions() {
        assert!(is_latest_core(ClashCore::Mihomo, "v1.19.36", "v1.19.36"));
        assert!(is_latest_core(ClashCore::MihomoAlpha, "alpha-c0e43eb", "alpha-c0e43eb"));
        assert!(is_latest_core(ClashCore::ClashRs, "0.14.1", "0.14.1"));
        assert!(is_latest_core(
            ClashCore::ClashRsAlpha,
            "0.14.1-alpha+sha.fe81e34",
            "0.14.1-alpha+sha.fe81e34"
        ));
        assert!(is_latest_core(ClashCore::Meow, "0.33.3", "0.33.3"));
        assert!(is_latest_core(
            ClashCore::MeowAlpha,
            "0.33.3-alpha+d92890d",
            "alpha+d92890d"
        ));
        assert!(!versions_match(
            ClashCore::MeowAlpha,
            "0.33.3-alpha+d92890d",
            "alpha+badc0de"
        ));
    }

    #[test]
    fn checksum_parsing_selects_the_requested_asset_and_rejects_bad_hashes() {
        let digest = "ab".repeat(32);
        let contents = format!("{}  other.exe\n{} *wanted.exe\n", "cd".repeat(32), digest);
        assert_eq!(parse_checksum(&contents, "wanted.exe").unwrap(), digest);
        assert!(parse_checksum("", "wanted.exe").is_err());
        assert!(parse_checksum("xyz *wanted.exe\n", "wanted.exe").is_err());
        let valid = Sha256::digest(b"verified bytes");
        let valid = valid.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        assert!(verify_checksum(b"verified bytes", &valid).is_ok());
        assert!(verify_checksum(b"verified bytes", &"00".repeat(32)).is_err());
    }

    #[test]
    fn zip_unpack_selects_meow_by_name() {
        let directory = TestDirectory::new();
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut archive = zip::ZipWriter::new(&mut bytes);
            let options = zip::write::SimpleFileOptions::default();
            archive.start_file("package/README", options).unwrap();
            archive.write_all(b"documentation").unwrap();
            archive.start_file("package/bin/meow.exe", options).unwrap();
            archive.write_all(b"meow executable").unwrap();
            archive.finish().unwrap();
        }
        let output_path = directory.0.join("staged.exe");
        let mut output = File::create(&output_path).unwrap();
        unpack_zip(bytes.get_ref(), &mut output, Some("meow.exe")).unwrap();
        drop(output);
        assert_eq!(std::fs::read(output_path).unwrap(), b"meow executable");
    }

    #[test]
    fn tar_gz_unpack_selects_meow_by_name() {
        let directory = TestDirectory::new();
        let payload = b"meow executable";
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut archive = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(b"documentation".len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        archive
            .append_data(&mut header, "package/README", &b"documentation"[..])
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        archive
            .append_data(&mut header, "package/bin/meow", &payload[..])
            .unwrap();
        let bytes = archive.into_inner().unwrap().finish().unwrap();

        let output_path = directory.0.join("staged");
        let mut output = File::create(&output_path).unwrap();
        unpack_tar_gz(&bytes, &mut output).unwrap();
        drop(output);
        assert_eq!(std::fs::read(output_path).unwrap(), payload);
    }
}
