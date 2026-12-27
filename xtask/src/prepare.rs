use crate::{
    archive::{decompress_gzip, extract_zip_matching_file},
    cli::PrepareArgs,
    config::{BuildProfile, ProductMetadata, WorkspaceLayout, is_usable_version},
    download::{
        CacheManifest, DownloadClient, ExpectedFormat, MAX_DOWNLOAD_BYTES, VersionCache, sha256_hex, write_file_atomic,
    },
    target::{TargetOs, TargetSpec},
};
use anyhow::{Context as _, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const MIHOMO_VERSION_URL: &str = "https://github.com/MetaCubeX/mihomo/releases/latest/download/version.txt";
/// Builds a certain version instead of the latest one. The packaging workflow sets it to give all packages one core.
const MIHOMO_VERSION_ENV: &str = "CVR_MIHOMO_VERSION";
const MIHOMO_RELEASE_URL_PREFIX: &str = "https://github.com/MetaCubeX/mihomo/releases/download";

const GEO_RESOURCES: &[RemoteResource] = &[
    RemoteResource {
        file_name: "Country.mmdb",
        download_url: "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/country.mmdb",
        checksum_url: Some(
            "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/country.mmdb.sha256sum",
        ),
        format: ExpectedFormat::Mmdb,
        executable: false,
    },
    RemoteResource {
        file_name: "ASN.mmdb",
        download_url: "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/GeoLite2-ASN.mmdb",
        checksum_url: Some(
            "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/GeoLite2-ASN.mmdb.sha256sum",
        ),
        format: ExpectedFormat::Mmdb,
        executable: false,
    },
    RemoteResource {
        file_name: "geosite.dat",
        download_url: "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geosite.dat",
        checksum_url: Some(
            "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geosite.dat.sha256sum",
        ),
        format: ExpectedFormat::GeoDat,
        executable: false,
    },
    RemoteResource {
        file_name: "geoip.dat",
        download_url: "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geoip.dat",
        checksum_url: Some("https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geoip.dat.sha256sum"),
        format: ExpectedFormat::GeoDat,
        executable: false,
    },
];

const WINDOWS_LOOPBACK_RESOURCE: RemoteResource = RemoteResource {
    file_name: "enableLoopback.exe",
    download_url: "https://github.com/Kuingsmile/uwp-tool/releases/download/latest/enableLoopback.exe",
    checksum_url: None,
    format: ExpectedFormat::Executable(TargetOs::Windows),
    executable: false,
};

const MACOS_DNS_SCRIPTS: &[(&str, &str)] = &[
    ("set_dns.sh", "scripts/macos/set_dns.sh"),
    ("unset_dns.sh", "scripts/macos/unset_dns.sh"),
];

#[derive(Debug, Clone, Copy)]
struct RemoteResource {
    file_name: &'static str,
    download_url: &'static str,
    checksum_url: Option<&'static str>,
    format: ExpectedFormat,
    executable: bool,
}

/// Summary returned by [`prepare`].
#[derive(Debug, Clone)]
pub struct PrepareReport {
    pub target: TargetSpec,
    pub profile: BuildProfile,
    pub output_dir: PathBuf,
    pub updated: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
}

/// Builds the service and stages its binaries alongside the downloaded core and runtime resources.
///
pub async fn prepare(layout: &WorkspaceLayout, args: &PrepareArgs) -> Result<PrepareReport> {
    let target = TargetSpec::resolve(args.target.as_deref())?;
    let profile = if args.release {
        BuildProfile::Release
    } else {
        BuildProfile::Debug
    };
    let output_dir = layout.profile_dir(&target, profile);
    let resources_dir = layout.resources_dir(&target, profile);
    let service_dir = layout.service_dir(&target, profile);

    fs::create_dir_all(&output_dir).with_context(|| format!("failed to create {}", output_dir.display()))?;
    fs::create_dir_all(&resources_dir).with_context(|| format!("failed to create {}", resources_dir.display()))?;
    fs::create_dir_all(&service_dir).with_context(|| format!("failed to create {}", service_dir.display()))?;

    let manifest_path = layout
        .cache_dir
        .join(format!("manifest-{}-{}.json", profile.dir_name(), target.triple));
    let mut cache = CacheManifest::load(&manifest_path);
    let client = DownloadClient::new()?;

    let mut report = PrepareReport {
        target: target.clone(),
        profile,
        output_dir: output_dir.clone(),
        updated: Vec::new(),
        skipped: Vec::new(),
    };

    prepare_mihomo(
        layout,
        &target,
        &output_dir,
        args.force,
        &client,
        &mut cache,
        &mut report,
    )
    .await?;
    prepare_service_binaries(layout, &target, &service_dir, args.force, &mut report)?;

    for resource in GEO_RESOURCES {
        prepare_remote_resource(resource, &resources_dir, args.force, &client, &mut cache, &mut report).await?;
    }

    match target.os {
        TargetOs::Windows => {
            prepare_remote_resource(
                &WINDOWS_LOOPBACK_RESOURCE,
                &resources_dir,
                args.force,
                &client,
                &mut cache,
                &mut report,
            )
            .await?;
        }
        TargetOs::Macos => {
            prepare_macos_scripts(layout, &resources_dir, args.force, &mut cache, &mut report)?;
        }
        TargetOs::Linux => {}
    }

    cache.save(&manifest_path)?;
    Ok(report)
}

async fn resolve_mihomo_version(layout: &WorkspaceLayout, force: bool, client: &DownloadClient) -> Result<String> {
    if let Ok(pinned) = std::env::var(MIHOMO_VERSION_ENV)
        && !pinned.is_empty()
    {
        if !is_usable_version(&pinned) {
            bail!("{MIHOMO_VERSION_ENV} holds the invalid version `{pinned}`");
        }
        return Ok(pinned);
    }

    let version_cache_path = layout.cache_dir.join("version_cache.json");
    let mut version_cache = VersionCache::load(&version_cache_path);
    if !force
        && let Some(cached) = version_cache.get_fresh("mihomo")
        && is_usable_version(cached)
    {
        return Ok(cached.to_owned());
    }

    let fetched = client.fetch_text(MIHOMO_VERSION_URL).await?;
    let version = fetched.trim().to_owned();
    if !is_usable_version(&version) {
        bail!("upstream {MIHOMO_VERSION_URL} returned invalid version `{version}`");
    }
    let _ = version_cache.insert_and_save(&version_cache_path, "mihomo".to_owned(), version.clone());
    Ok(version)
}

async fn prepare_mihomo(
    layout: &WorkspaceLayout,
    target: &TargetSpec,
    output_dir: &Path,
    force: bool,
    client: &DownloadClient,
    cache: &mut CacheManifest,
    report: &mut PrepareReport,
) -> Result<()> {
    let version = resolve_mihomo_version(layout, force, client).await?;
    let archive_ext = target.os.mihomo_archive_ext();
    let archive_name = format!("{}-{version}.{archive_ext}", target.mihomo_asset_base);
    let url = format!("{MIHOMO_RELEASE_URL_PREFIX}/{version}/{archive_name}");
    let core_file_name = target.binary_name(ProductMetadata::DEFAULT.core_binary_name);
    let dest = output_dir.join(&core_file_name);
    let cache_key = format!("core:{core_file_name}");

    if !force && cache.is_up_to_date(&cache_key, &dest, &url, &version) {
        report.skipped.push(dest);
        return Ok(());
    }

    println!("Downloading Mihomo {version} ({})...", target.triple);
    let archive_bytes = client.fetch_bytes(&url, MAX_DOWNLOAD_BYTES).await?;
    let binary_bytes = match target.os {
        TargetOs::Windows => {
            ExpectedFormat::ZipArchive.verify(&archive_bytes, &archive_name)?;
            let preferred_exe = format!("{}.exe", target.mihomo_asset_base);
            extract_zip_matching_file(&archive_bytes, &preferred_exe, true)?
        }
        TargetOs::Macos | TargetOs::Linux => {
            ExpectedFormat::Gzip.verify(&archive_bytes, &archive_name)?;
            decompress_gzip(&archive_bytes)?
        }
    };

    ExpectedFormat::Executable(target.os).verify(&binary_bytes, &dest.display().to_string())?;
    let digest = sha256_hex(&binary_bytes);
    write_file_atomic(&dest, &binary_bytes, target.os.is_unix())?;
    cache.record(cache_key, url, version, digest);
    report.updated.push(dest);
    Ok(())
}

fn prepare_service_binaries(
    layout: &WorkspaceLayout,
    target: &TargetSpec,
    service_dir: &Path,
    force: bool,
    report: &mut PrepareReport,
) -> Result<()> {
    let target_dir = layout.target_dir.join("bundled-service");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    println!("Building phoenix-service ({})...", target.triple);
    let status = Command::new(cargo)
        .current_dir(&layout.workspace_root)
        .args([
            "build",
            "--locked",
            "-p",
            "phoenix-service",
            "--features",
            "standalone,client",
            "--release",
            "--bins",
        ])
        .args(["--target", target.triple, "--target-dir"])
        .arg(&target_dir)
        // A panic in a supervisor task must fail the service so the OS can restart it.
        .env("CARGO_PROFILE_RELEASE_PANIC", "abort")
        .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "3")
        .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1")
        .status()
        .context("failed to invoke cargo for phoenix-service")?;
    if !status.success() {
        bail!("phoenix-service build failed with status {status}");
    }

    let built_dir = target_dir.join(target.triple).join("release");
    for stem in ProductMetadata::DEFAULT.service_binaries {
        let name = target.binary_name(stem);
        let src = built_dir.join(&name);
        let bytes = fs::read(&src).with_context(|| format!("missing built service binary {}", src.display()))?;
        ExpectedFormat::Executable(target.os).verify(&bytes, &name)?;
        let dest = service_dir.join(name);
        if !force && fs::read(&dest).is_ok_and(|staged| staged == bytes) {
            report.skipped.push(dest);
            continue;
        }
        write_file_atomic(&dest, &bytes, target.os.is_unix())?;
        report.updated.push(dest);
    }
    Ok(())
}

async fn prepare_remote_resource(
    resource: &RemoteResource,
    resources_dir: &Path,
    force: bool,
    client: &DownloadClient,
    cache: &mut CacheManifest,
    report: &mut PrepareReport,
) -> Result<()> {
    let dest = resources_dir.join(resource.file_name);
    let cache_key = format!("resource:{}", resource.file_name);

    if !force && cache.is_up_to_date(&cache_key, &dest, resource.download_url, "latest") {
        report.skipped.push(dest);
        return Ok(());
    }

    println!("Downloading {}...", resource.file_name);
    let expected_sha256 = match resource.checksum_url {
        Some(url) => client.fetch_optional_sha256sum(url).await?,
        None => None,
    };

    let bytes = client.fetch_bytes(resource.download_url, MAX_DOWNLOAD_BYTES).await?;
    let actual_sha256 = sha256_hex(&bytes);
    if let Some(expected) = expected_sha256
        && actual_sha256 != expected
    {
        bail!(
            "SHA-256 mismatch for {}: expected {expected}, got {actual_sha256}",
            resource.file_name
        );
    }

    resource.format.verify(&bytes, resource.file_name)?;
    write_file_atomic(&dest, &bytes, resource.executable)?;
    cache.record(
        cache_key,
        resource.download_url.to_owned(),
        "latest".to_owned(),
        actual_sha256,
    );
    report.updated.push(dest);
    Ok(())
}

fn prepare_macos_scripts(
    layout: &WorkspaceLayout,
    resources_dir: &Path,
    force: bool,
    cache: &mut CacheManifest,
    report: &mut PrepareReport,
) -> Result<()> {
    for &(file_name, rel_source) in MACOS_DNS_SCRIPTS {
        let src = layout.workspace_root.join(rel_source);
        let bytes = fs::read(&src).with_context(|| format!("missing macOS helper script at {}", src.display()))?;
        ExpectedFormat::ShellScript.verify(&bytes, file_name)?;
        let src_digest = sha256_hex(&bytes);
        let dest = resources_dir.join(file_name);
        let cache_key = format!("resource:{file_name}");

        if !force && cache.is_up_to_date(&cache_key, &dest, rel_source, &src_digest) {
            report.skipped.push(dest);
            continue;
        }

        write_file_atomic(&dest, &bytes, true)?;
        cache.record(cache_key, rel_source.to_owned(), src_digest.clone(), src_digest);
        report.updated.push(dest);
    }
    Ok(())
}
