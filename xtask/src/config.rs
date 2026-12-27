use crate::target::TargetSpec;
use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use std::{fs, path::PathBuf};

/// Cargo build profile directory used for staging and packaging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildProfile {
    Debug,
    Release,
}

impl BuildProfile {
    /// Directory name under `target/` (`debug` or `release`).
    pub const fn dir_name(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
        }
    }
}

/// Product metadata owned by `xtask` for native builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProductMetadata {
    pub product_name: &'static str,
    pub binary_name: &'static str,
    pub core_binary_name: &'static str,
    pub default_identifier: &'static str,
    pub publisher: &'static str,
    pub short_description: &'static str,
    pub copyright: &'static str,
    pub macos_category: &'static str,
    pub macos_min_system_version: &'static str,
    pub macos_service_bundle_id: &'static str,
    pub linux_categories: &'static str,
    pub url_schemes: &'static [&'static str],
    pub service_binaries: &'static [&'static str],
    pub required_geo_resources: &'static [&'static str],
}

impl ProductMetadata {
    /// Canonical Clash Phoenix product metadata.
    pub const DEFAULT: Self = Self {
        product_name: "Clash Phoenix",
        binary_name: "clash-phoenix",
        core_binary_name: "phoenix-mihomo",
        default_identifier: "io.github.georg1ewifey.clash-phoenix",
        publisher: "Clash Phoenix",
        short_description: "Clash Phoenix",
        copyright: "GNU General Public License v3.0",
        macos_category: "public.app-category.developer-tools",
        macos_min_system_version: "11.0",
        macos_service_bundle_id: "io.github.georg1ewifey.clash-phoenix.service",
        linux_categories: "Network;Utility;",
        url_schemes: &["clash", "clash-phoenix"],
        service_binaries: &[
            "clash-phoenix-service",
            "clash-phoenix-service-install",
            "clash-phoenix-service-uninstall",
        ],
        required_geo_resources: &["Country.mmdb", "ASN.mmdb", "geosite.dat", "geoip.dat"],
    };
}

/// Resolved repository and build directory paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceLayout {
    pub workspace_root: PathBuf,
    pub desktop_dir: PathBuf,
    pub target_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl WorkspaceLayout {
    /// Discovers the workspace root from `CARGO_MANIFEST_DIR` and resolves standard directories.
    pub fn discover() -> Result<Self> {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir
            .parent()
            .context("xtask manifest directory has no workspace parent")?
            .to_path_buf();
        Self::from_root(workspace_root)
    }

    /// Constructs a workspace layout anchored at `workspace_root`.
    pub fn from_root(workspace_root: PathBuf) -> Result<Self> {
        let root_manifest = workspace_root.join("Cargo.toml");
        if !root_manifest.is_file() {
            bail!("workspace Cargo.toml not found at {}", root_manifest.display());
        }

        let target_dir = match std::env::var_os("CARGO_TARGET_DIR") {
            Some(dir) if !dir.is_empty() => {
                let path = PathBuf::from(dir);
                if path.is_absolute() {
                    path
                } else {
                    workspace_root.join(path)
                }
            }
            _ => workspace_root.join("target"),
        };

        let desktop_dir = workspace_root.join("desktop");
        let cache_dir = target_dir.join("xtask-cache");

        Ok(Self {
            workspace_root,
            desktop_dir,
            target_dir,
            cache_dir,
        })
    }

    /// Path to `desktop/Cargo.toml`.
    pub fn desktop_manifest_path(&self) -> PathBuf {
        self.desktop_dir.join("Cargo.toml")
    }

    /// Path to the profile output directory: `target/[<triple>/]<debug|release>`.
    pub fn profile_dir(&self, target: &TargetSpec, profile: BuildProfile) -> PathBuf {
        if target.explicit {
            self.target_dir.join(target.triple).join(profile.dir_name())
        } else {
            self.target_dir.join(profile.dir_name())
        }
    }

    /// Path to the resources subdirectory inside the profile output directory.
    pub fn resources_dir(&self, target: &TargetSpec, profile: BuildProfile) -> PathBuf {
        self.profile_dir(target, profile).join("resources")
    }

    /// Directory where service binaries are staged for `target`.
    pub fn service_dir(&self, target: &TargetSpec, profile: BuildProfile) -> PathBuf {
        if target.os.service_in_resources() {
            self.resources_dir(target, profile)
        } else {
            self.profile_dir(target, profile)
        }
    }
}

/// Metadata extracted from `desktop/Cargo.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopManifest {
    pub package_name: String,
    pub version: String,
    pub description: String,
    pub license: Option<String>,
    pub bundle_identifier: String,
}

impl DesktopManifest {
    /// Reads and parses `desktop/Cargo.toml`.
    pub fn load(layout: &WorkspaceLayout) -> Result<Self> {
        let manifest_path = layout.desktop_manifest_path();
        let raw = fs::read_to_string(&manifest_path)
            .with_context(|| format!("failed to read desktop manifest at {}", manifest_path.display()))?;
        Self::parse_toml(&raw)
    }

    /// Parses desktop manifest metadata from TOML text.
    pub fn parse_toml(desktop_toml: &str) -> Result<Self> {
        let parsed: RawDesktopManifest = toml::from_str(desktop_toml).context("failed to parse desktop/Cargo.toml")?;

        let bundle_identifier = parsed
            .package
            .metadata
            .and_then(|meta| meta.bundle)
            .and_then(|bundle| bundle.identifier)
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| ProductMetadata::DEFAULT.default_identifier.to_owned());

        let description = parsed
            .package
            .description
            .filter(|desc| !desc.trim().is_empty())
            .unwrap_or_else(|| ProductMetadata::DEFAULT.short_description.to_owned());

        Ok(Self {
            package_name: parsed.package.name,
            version: parsed.package.version,
            description,
            license: parsed.package.license,
            bundle_identifier,
        })
    }
}

/// Validates that a version string is safe to interpolate into release URLs and filenames.
pub(crate) fn is_usable_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && version.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

#[derive(Debug, Deserialize)]
struct RawDesktopManifest {
    package: RawPackage,
}

#[derive(Debug, Deserialize)]
struct RawPackage {
    name: String,
    version: String,
    description: Option<String>,
    license: Option<String>,
    metadata: Option<RawMetadata>,
}

#[derive(Debug, Deserialize)]
struct RawMetadata {
    bundle: Option<RawBundleMetadata>,
}

#[derive(Debug, Deserialize)]
struct RawBundleMetadata {
    identifier: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::DesktopManifest;

    #[test]
    fn parses_desktop_package_metadata() -> anyhow::Result<()> {
        let toml = r#"
[package]
name = "clash-phoenix"
version = "2.6.1"
description = "clash phoenix"
license = "GPL-3.0-only"

[package.metadata.bundle]
identifier = "io.github.georg1ewifey.clash-phoenix"
"#;
        let manifest = DesktopManifest::parse_toml(toml)?;
        assert_eq!(manifest.package_name, "clash-phoenix");
        assert_eq!(manifest.version, "2.6.1");
        assert_eq!(manifest.bundle_identifier, "io.github.georg1ewifey.clash-phoenix");
        Ok(())
    }
}
