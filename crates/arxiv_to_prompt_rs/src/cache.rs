use std::fs;
use std::path::{Path, PathBuf};

use fs2::FileExt;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::{arxiv, ArxivToPromptError, Result};

const COMPLETE_MARKER: &str = ".arxiv_cache_complete";

/// A materialized arXiv source directory.
///
/// If this is a temp dir, it will be deleted on drop.
#[derive(Debug)]
pub enum SourceDir {
    Temp(TempDir),
    Cached(PathBuf),
}

impl SourceDir {
    pub fn path(&self) -> &Path {
        match self {
            SourceDir::Temp(t) => t.path(),
            SourceDir::Cached(p) => p.as_path(),
        }
    }
}

/// Compute a stable hash to key cache entries.
pub fn cache_key_for_id(arxiv_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(arxiv_id.as_bytes());
    hex::encode(hasher.finalize())
}

fn default_cache_root() -> PathBuf {
    // Roughly matches Python's `platformdirs.user_cache_dir("arxiv-to-prompt")`.
    if let Some(base) = directories::BaseDirs::new() {
        base.cache_dir().join("arxiv-to-prompt")
    } else {
        std::env::temp_dir().join("arxiv-to-prompt")
    }
}

/// Ensure we have a cache root directory.
fn resolve_cache_root(explicit: Option<&PathBuf>) -> PathBuf {
    explicit.cloned().unwrap_or_else(default_cache_root)
}

fn lock_path(cache_root: &Path, arxiv_id: &str) -> PathBuf {
    let key = cache_key_for_id(arxiv_id);
    cache_root.join(".locks").join(key)
}

fn staging_root(cache_root: &Path) -> PathBuf {
    cache_root.join(".staging")
}

fn cached_paper_dir(cache_root: &Path, arxiv_id: &str) -> PathBuf {
    // Safety: arXiv ids can contain `/` (old style) so we never use them directly.
    let key = cache_key_for_id(arxiv_id);
    cache_root.join("sources").join(key)
}

fn is_cache_complete(dir: &Path) -> bool {
    dir.join(COMPLETE_MARKER).is_file()
}

/// Materialize the arXiv source tree.
///
/// - If `use_cache` is false, downloads + extracts into a temp dir.
/// - If `use_cache` is true, uses a stable disk cache (hashed by arxiv_id).
///
/// The caller is responsible for processing files; no paths escape protection is handled
/// inside `unpack_tarball`.
pub async fn materialize_source_dir(
    arxiv_id: &str,
    cache_dir: Option<&PathBuf>,
    use_cache: bool,
    max_source_bytes: u64,
) -> Result<SourceDir> {
    if !use_cache {
        let tmp = TempDir::new()?;
        let bytes = arxiv::download_source_tarball(arxiv_id).await?;
        unpack_tarball(&bytes, tmp.path(), max_source_bytes)?;
        return Ok(SourceDir::Temp(tmp));
    }

    let cache_root = resolve_cache_root(cache_dir);
    fs::create_dir_all(cache_root.join("sources"))?;
    fs::create_dir_all(cache_root.join(".locks"))?;
    fs::create_dir_all(staging_root(&cache_root))?;

    let lock_path = lock_path(&cache_root, arxiv_id);
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)?;

    // Block until we acquire the lock.
    lock_file.lock_exclusive()?;

    let final_dir = cached_paper_dir(&cache_root, arxiv_id);

    // Fast-path: completed cache exists.
    if final_dir.exists() && is_cache_complete(&final_dir) {
        let _ = lock_file.unlock();
        return Ok(SourceDir::Cached(final_dir));
    }

    // Remove any partial/corrupt directory.
    if final_dir.exists() {
        let _ = fs::remove_dir_all(&final_dir);
    }

    // Create staging directory.
    let key = cache_key_for_id(arxiv_id);
    let staging = tempfile::Builder::new()
        .prefix(&format!("{key}_"))
        .tempdir_in(staging_root(&cache_root))?;

    let bytes = arxiv::download_source_tarball(arxiv_id).await?;
    unpack_tarball(&bytes, staging.path(), max_source_bytes)?;

    // Mark complete.
    fs::write(staging.path().join(COMPLETE_MARKER), b"ok")?;
    fs::write(staging.path().join("arxiv_id.txt"), arxiv_id.as_bytes())?;

    // Atomically publish.
    // On Windows, rename over an existing directory fails; we removed earlier.
    fs::rename(staging.path(), &final_dir)
        .map_err(|e| ArxivToPromptError::Cache(format!("failed to publish cache: {e}")))?;

    // staging TempDir is now invalid; prevent drop cleanup.
    std::mem::forget(staging);

    let _ = lock_file.unlock();
    Ok(SourceDir::Cached(final_dir))
}

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.get(0..2) == Some(&[0x1f, 0x8b])
}

/// Safely unpack a tarball (possibly gzipped) into `dest_dir`.
///
/// Security: rejects absolute paths, `..` traversal components, and link entries.
///
/// Safety limit: the sum of entry sizes cannot exceed `max_source_bytes`.
pub fn unpack_tarball(bytes: &[u8], dest_dir: &Path, max_source_bytes: u64) -> Result<()> {
    use std::path::Component;

    fs::create_dir_all(dest_dir)?;

    let mut total: u64 = 0;

    if is_gzip(bytes) {
        let dec = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
        let mut ar = tar::Archive::new(dec);

        for entry in ar
            .entries()
            .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?
        {
            let mut entry = entry.map_err(|e| ArxivToPromptError::Archive(e.to_string()))?;

            // Reject symlinks/hardlinks and other special entries.
            let et = entry.header().entry_type();
            if et.is_symlink() || et.is_hard_link() {
                continue;
            }

            let path = entry
                .path()
                .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?
                .into_owned();

            // Disallow absolute / traversal paths.
            if path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
            {
                continue;
            }

            let outpath = dest_dir.join(&path);

            if et.is_dir() {
                fs::create_dir_all(&outpath)?;
                continue;
            }

            if et.is_file() {
                total = total
                    .checked_add(entry.size())
                    .ok_or_else(|| ArxivToPromptError::Archive("size overflow".into()))?;
                if total > max_source_bytes {
                    return Err(ArxivToPromptError::Archive(format!(
                        "decompressed archive exceeds limit ({total} > {max_source_bytes})"
                    )));
                }

                if let Some(parent) = outpath.parent() {
                    fs::create_dir_all(parent)?;
                }

                entry
                    .unpack(&outpath)
                    .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?;
            }
        }
    } else {
        let mut ar = tar::Archive::new(std::io::Cursor::new(bytes));
        for entry in ar
            .entries()
            .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?
        {
            let mut entry = entry.map_err(|e| ArxivToPromptError::Archive(e.to_string()))?;

            let et = entry.header().entry_type();
            if et.is_symlink() || et.is_hard_link() {
                continue;
            }

            let path = entry
                .path()
                .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?
                .into_owned();

            if path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
            {
                continue;
            }

            let outpath = dest_dir.join(&path);

            if et.is_dir() {
                fs::create_dir_all(&outpath)?;
                continue;
            }

            if et.is_file() {
                total = total
                    .checked_add(entry.size())
                    .ok_or_else(|| ArxivToPromptError::Archive("size overflow".into()))?;
                if total > max_source_bytes {
                    return Err(ArxivToPromptError::Archive(format!(
                        "decompressed archive exceeds limit ({total} > {max_source_bytes})"
                    )));
                }

                if let Some(parent) = outpath.parent() {
                    fs::create_dir_all(parent)?;
                }

                entry
                    .unpack(&outpath)
                    .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?;
            }
        }
    }

    Ok(())
}
