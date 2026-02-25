use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use fs2::FileExt;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use walkdir::WalkDir;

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

fn cache_has_tex_files(dir: &Path) -> bool {
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .any(|entry| {
            entry.file_type().is_file()
                && entry.path().extension().and_then(|s| s.to_str()) == Some("tex")
        })
}

fn is_cache_complete(dir: &Path) -> bool {
    dir.join(COMPLETE_MARKER).is_file() && cache_has_tex_files(dir)
}

fn ensure_has_tex_files(dir: &Path) -> Result<()> {
    if cache_has_tex_files(dir) {
        return Ok(());
    }
    Err(ArxivToPromptError::Archive(
        "downloaded archive does not contain any .tex files".into(),
    ))
}

fn make_backup_dir(final_dir: &Path) -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = final_dir
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("cache");
    final_dir
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{file_name}.old.{timestamp}"))
}

struct LockGuard<'a> {
    file: &'a fs::File,
}

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Materialize the arXiv source tree.
///
/// - If `use_cache` is false, downloads + extracts into a temp dir.
/// - If `use_cache` is true, uses a stable disk cache (hashed by arxiv_id).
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
        ensure_has_tex_files(tmp.path())?;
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
    lock_file.lock_exclusive()?;
    let _lock_guard = LockGuard { file: &lock_file };

    let final_dir = cached_paper_dir(&cache_root, arxiv_id);
    if final_dir.exists() && is_cache_complete(&final_dir) {
        return Ok(SourceDir::Cached(final_dir));
    }

    let key = cache_key_for_id(arxiv_id);
    let staging = tempfile::Builder::new()
        .prefix(&format!("{key}_"))
        .tempdir_in(staging_root(&cache_root))?;

    let bytes = arxiv::download_source_tarball(arxiv_id).await?;
    unpack_tarball(&bytes, staging.path(), max_source_bytes)?;
    ensure_has_tex_files(staging.path())?;

    fs::write(staging.path().join(COMPLETE_MARKER), b"ok\n")?;
    fs::write(staging.path().join("arxiv_id.txt"), arxiv_id.as_bytes())?;

    let mut backup_dir: Option<PathBuf> = None;
    if final_dir.exists() {
        let backup = make_backup_dir(&final_dir);
        fs::rename(&final_dir, &backup).map_err(|e| {
            ArxivToPromptError::Cache(format!("failed to prepare cache backup: {e}"))
        })?;
        backup_dir = Some(backup);
    }

    match fs::rename(staging.path(), &final_dir) {
        Ok(()) => {
            if let Some(backup) = &backup_dir {
                let _ = fs::remove_dir_all(backup);
            }
            // staging TempDir is now invalid; prevent drop cleanup.
            std::mem::forget(staging);
            Ok(SourceDir::Cached(final_dir))
        }
        Err(e) => {
            if let Some(backup) = backup_dir {
                if !final_dir.exists() {
                    match fs::rename(&backup, &final_dir) {
                        Ok(()) => {
                            return Err(ArxivToPromptError::Cache(format!(
                                "failed to publish cache; rolled back to previous cache: {e}"
                            )));
                        }
                        Err(rollback_err) => {
                            return Err(ArxivToPromptError::Cache(format!(
                                "failed to publish cache and rollback failed: {e}; rollback error: {rollback_err}"
                            )));
                        }
                    }
                }
            }
            Err(ArxivToPromptError::Cache(format!(
                "failed to publish cache: {e}"
            )))
        }
    }
}

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.get(0..2) == Some(&[0x1f, 0x8b])
}

fn unpack_archive<R: Read>(
    archive: &mut tar::Archive<R>,
    dest_dir: &Path,
    max_source_bytes: u64,
) -> Result<()> {
    use std::path::Component;

    let mut total: u64 = 0;
    for entry in archive
        .entries()
        .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?
    {
        let mut entry = entry.map_err(|e| ArxivToPromptError::Archive(e.to_string()))?;
        let path = entry
            .path()
            .map_err(|e| ArxivToPromptError::Archive(e.to_string()))?
            .into_owned();

        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(ArxivToPromptError::Archive(format!(
                "unsafe path in tar archive: {}",
                path.display()
            )));
        }

        let et = entry.header().entry_type();
        if et.is_symlink() || et.is_hard_link() {
            return Err(ArxivToPromptError::Archive(format!(
                "link entry in tar archive is not allowed: {}",
                path.display()
            )));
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
    Ok(())
}

/// Safely unpack a tarball (possibly gzipped) into `dest_dir`.
///
/// Security: rejects absolute paths, `..` traversal components, and link entries.
///
/// Safety limit: the sum of entry sizes cannot exceed `max_source_bytes`.
pub fn unpack_tarball(bytes: &[u8], dest_dir: &Path, max_source_bytes: u64) -> Result<()> {
    fs::create_dir_all(dest_dir)?;

    if is_gzip(bytes) {
        let dec = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
        let mut archive = tar::Archive::new(dec);
        return unpack_archive(&mut archive, dest_dir, max_source_bytes);
    }

    let mut archive = tar::Archive::new(std::io::Cursor::new(bytes));
    unpack_archive(&mut archive, dest_dir, max_source_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append_raw_path_entry(builder: &mut tar::Builder<&mut Vec<u8>>, path: &str, data: &[u8]) {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();

        let path_bytes = path.as_bytes();
        assert!(path_bytes.len() < 100, "path too long for ustar name field");
        {
            let raw = header.as_mut_bytes();
            raw[..100].fill(0);
            raw[..path_bytes.len()].copy_from_slice(path_bytes);

            raw[148..156].fill(b' ');
            let checksum: u32 = raw.iter().map(|b| *b as u32).sum();
            let checksum_field = format!("{checksum:06o}\0 ");
            raw[148..156].copy_from_slice(checksum_field.as_bytes());
        }

        builder
            .append(&header, data)
            .expect("append raw-path entry");
    }

    #[test]
    fn cache_validity_requires_marker_and_tex_files() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();

        // Marker without tex is incomplete.
        fs::write(root.join(COMPLETE_MARKER), b"ok\n").expect("write marker");
        assert!(!is_cache_complete(root));

        // Marker + tex is complete.
        fs::write(root.join("main.tex"), "\\documentclass{article}\n").expect("write tex");
        assert!(is_cache_complete(root));

        // Tex without marker is incomplete.
        fs::remove_file(root.join(COMPLETE_MARKER)).expect("remove marker");
        assert!(!is_cache_complete(root));
    }

    #[test]
    fn unpack_tarball_rejects_traversal_entries() {
        let mut archive_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut archive_bytes);
            let data = b"evil";
            append_raw_path_entry(&mut builder, "../evil.tex", data);
            builder.finish().expect("finish archive");
        }

        let out = tempfile::TempDir::new().expect("temp dir");
        let err = unpack_tarball(&archive_bytes, out.path(), 1024).expect_err("must reject");
        assert!(matches!(err, ArxivToPromptError::Archive(_)));
        assert!(err.to_string().contains("unsafe path"));
    }

    #[test]
    fn unpack_tarball_rejects_link_entries() {
        let mut archive_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut archive_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_link(&mut header, "linked.tex", "target.tex")
                .expect("append symlink entry");
            builder.finish().expect("finish archive");
        }

        let out = tempfile::TempDir::new().expect("temp dir");
        let err = unpack_tarball(&archive_bytes, out.path(), 1024).expect_err("must reject");
        assert!(matches!(err, ArxivToPromptError::Archive(_)));
        assert!(err.to_string().contains("link entry"));
    }
}
