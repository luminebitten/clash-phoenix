//! Reads manifest-declared provider caches and geo databases from the private runtime directory.
//! Undeclared paths are rejected before target lookup.

use super::assets::{
    destination_comparison_key, destination_key, invalid_asset, resolve_in_generation, validate_destination,
};
use super::staging::{CORE_UPDATED_ASSETS, SourceIdentity, modified_nanos, read_manifest};
use crate::RuntimeFileOutcome;
use crate::core::auth::{AuthenticatedOwner, ServiceError};
use crate::core::paths::service_paths;
use std::path::Path;

/// Stays below the transport's 10 MiB in-memory response limit after hex encoding.
const RUNTIME_FILE_CHUNK_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) async fn read_runtime_file(
    owner: &AuthenticatedOwner,
    destination: &str,
    offset: u64,
) -> Result<RuntimeFileOutcome, ServiceError> {
    let generation = service_paths()
        .map_err(|error| invalid_asset(error.to_string()))?
        .for_owner(&owner.identity)
        .runtime_dir();
    let key = destination_key(&validate_destination(destination)?)?;
    let manifest = read_manifest(&generation).await.map_err(invalid_asset)?;
    let (declared, copied_from) = if CORE_UPDATED_ASSETS.contains(&key.as_str())
        && let Some((name, source)) = declaration(&manifest.assets, &key)
        && CORE_UPDATED_ASSETS.contains(&name)
    {
        (name, Some(source))
    } else if let Some((name, _)) = declaration(&manifest.remote_providers, &key) {
        (name, None)
    } else {
        return Err(invalid_asset(format!(
            "runtime file {key:?} is not a declared provider cache or geo database"
        )));
    };
    read_chunk(
        &generation,
        &resolve_in_generation(&generation, declared)?,
        offset,
        copied_from,
    )
    .await
}

// An alias must open the spelling the service actually staged, even on case-sensitive volumes.
fn declaration<'a, T>(entries: &'a std::collections::BTreeMap<String, T>, key: &str) -> Option<(&'a str, &'a T)> {
    entries
        .get_key_value(key)
        .or_else(|| {
            let wanted = destination_comparison_key(key);
            entries
                .iter()
                .find(|(name, _)| destination_comparison_key(name) == wanted)
        })
        .map(|(name, value)| (name.as_str(), value))
}

async fn read_chunk(
    generation: &Path,
    path: &Path,
    offset: u64,
    copied_from: Option<&SourceIdentity>,
) -> Result<RuntimeFileOutcome, ServiceError> {
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

    let unreadable = |error: std::io::Error| invalid_asset(format!("runtime file {path:?} cannot be read: {error}"));
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(RuntimeFileOutcome::Absent),
        Err(error) => return Err(unreadable(error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid_asset(format!("runtime file {path:?} is not an ordinary file")));
    }
    // Resolve filesystem aliases (including Windows 8.3 names) before checking reserved files.
    let canonical = tokio::fs::canonicalize(path).await.map_err(unreadable)?;
    let canonical_generation = tokio::fs::canonicalize(generation).await.map_err(unreadable)?;
    let relative = canonical
        .strip_prefix(&canonical_generation)
        .map_err(|_| invalid_asset(format!("runtime file {path:?} resolves outside the generation")))?;
    destination_key(relative)?;
    let mut file = tokio::fs::File::open(&canonical).await.map_err(unreadable)?;
    let metadata = file.metadata().await.map_err(unreadable)?;
    let len = metadata.len();
    // The service read a copied asset with its own rights, so an unchanged copy is not the owner's to read.
    if copied_from.is_some_and(|source| source.len == len && source.mtime_ns == modified_nanos(&metadata)) {
        return Ok(RuntimeFileOutcome::Absent);
    }
    let mut content = Vec::new();
    if offset < len {
        file.seek(std::io::SeekFrom::Start(offset)).await.map_err(unreadable)?;
        file.take(RUNTIME_FILE_CHUNK_BYTES)
            .read_to_end(&mut content)
            .await
            .map_err(unreadable)?;
    }
    Ok(RuntimeFileOutcome::Chunk {
        hex: hex_encode(&content),
        len,
        mtime_ns: modified_nanos(&metadata).and_then(|nanos| u64::try_from(nanos).ok()),
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::read_chunk;
    use crate::RuntimeFileOutcome;

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_coalesced_alias_uses_the_declared_spelling() {
        let names = std::collections::BTreeMap::from([("geosite.dat".to_owned(), ())]);
        assert_eq!(super::declaration(&names, "GeoSite.dat"), Some(("geosite.dat", &())));
    }

    #[tokio::test]
    async fn generation_names_are_reserved_only_at_the_resolved_root() -> anyhow::Result<()> {
        let generation = std::env::temp_dir().join(format!("runtime-readback-{}", std::process::id()));
        let providers = generation.join("providers");
        std::fs::create_dir(&generation)?;
        std::fs::create_dir(&providers)?;
        for name in ["config.yaml", ".runtime-manifest.json"] {
            let nested = providers.join(name);
            let reserved = generation.join(name);
            std::fs::write(&nested, b"cache")?;
            std::fs::write(&reserved, b"private")?;
            assert!(matches!(
                read_chunk(&generation, &nested, 0, None).await?,
                RuntimeFileOutcome::Chunk { len: 5, .. }
            ));
            assert!(read_chunk(&generation, &reserved, 0, None).await.is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&generation, providers.join("alias"))?;
            assert!(
                read_chunk(&generation, &providers.join("alias/config.yaml"), 0, None)
                    .await
                    .is_err()
            );
        }
        std::fs::remove_dir_all(generation)?;
        Ok(())
    }
}
