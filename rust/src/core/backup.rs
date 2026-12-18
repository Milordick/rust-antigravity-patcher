//! Safe backup and restore engine.
//! Matches the reference patcher: a backup is a snapshot of a pristine target,
//! and a stale backup (target updated) is refreshed instead of keeping an old
//! build around. Restores are atomic and preserve backup metadata.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::core::atomic::atomic_copy_with_meta;

fn backup_path(path: &Path, ext: &str) -> PathBuf {
    PathBuf::from(format!("{}{}", path.display(), ext))
}

/// Ensures `<path><ext>` is an exact copy of `path`.
/// If the backup exists and differs, it is refreshed atomically (caller must
/// only invoke this when `path` is a known-pristine build).
pub fn refresh_backup(path: &Path, ext: &str) -> io::Result<PathBuf> {
    let bak_path = backup_path(path, ext);

    if bak_path.exists() && files_identical(path, &bak_path)? {
        return Ok(bak_path);
    }

    atomic_copy_with_meta(path, &bak_path)?;
    Ok(bak_path)
}

/// Backwards-compatible alias: backup creation now follows the reference
/// "pristine snapshot, refresh when stale" semantics.
pub fn make_backup(path: &Path, ext: &str) -> io::Result<PathBuf> {
    refresh_backup(path, ext)
}

pub fn restore_backup(path: &Path, ext: &str) -> io::Result<bool> {
    let bak_path = backup_path(path, ext);
    if !bak_path.exists() {
        return Ok(false);
    }

    atomic_copy_with_meta(&bak_path, path)?;
    Ok(true)
}

pub fn files_identical(a: &Path, b: &Path) -> io::Result<bool> {
    let meta_a = fs::metadata(a)?;
    let meta_b = fs::metadata(b)?;

    if meta_a.len() != meta_b.len() {
        return Ok(false);
    }
    if meta_a.len() == 0 {
        return Ok(true);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta_a.ino() == meta_b.ino() && meta_a.dev() == meta_b.dev() {
            return Ok(true);
        }
    }

    let mut fa = fs::File::open(a)?;
    let mut fb = fs::File::open(b)?;

    let mut buf_a = [0u8; 65536];
    let mut buf_b = [0u8; 65536];

    loop {
        let n_a = fa.read(&mut buf_a)?;
        let n_b = fb.read(&mut buf_b)?;
        if n_a != n_b || buf_a[..n_a] != buf_b[..n_b] {
            return Ok(false);
        }
        if n_a == 0 {
            break;
        }
    }

    Ok(true)
}
