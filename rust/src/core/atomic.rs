//! Atomic and in-place file modification utilities.
//! Validates patch bounds/original bytes, refuses symlinks, preserves POSIX
//! owner/permissions, and uses temp-file + rename + fsync on Unix so a
//! running target never blocks the patch with ETXTBSY.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Returns true when `path` itself is a symbolic link (does not follow it).
pub fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// Refuses symlinks and non-regular files as patch/restore targets.
pub fn ensure_regular_not_symlink(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Refusing to patch symlink",
        ));
    }
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Target is not a regular file",
        ));
    }
    Ok(())
}

fn create_temp_next_to(target: &Path) -> io::Result<(File, PathBuf)> {
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("target");
    let pid = std::process::id();
    for attempt in 0..10_000u32 {
        let name = format!(".{}.{}.{}.tmp", base, pid, attempt);
        let tmp = dir.join(&name);
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(f) => return Ok((f, tmp)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temporary file",
    ))
}

#[cfg(unix)]
fn copy_owner_and_mode(meta: &fs::Metadata, dst: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // Preserve owner/group first: chown may clear setuid/setgid bits.
    if let Ok(cpath) = CString::new(dst.as_os_str().as_bytes()) {
        unsafe {
            let _ = libc::chown(cpath.as_ptr(), meta.uid(), meta.gid());
        }
    }
    let _ = fs::set_permissions(dst, fs::Permissions::from_mode(meta.mode() & 0o7777));
}

#[cfg(not(unix))]
fn copy_owner_and_mode(meta: &fs::Metadata, dst: &Path) {
    let mut perms = meta.permissions();
    perms.set_readonly(false);
    let _ = fs::set_permissions(dst, perms);
}

fn copy_file_data(src: &mut File, dst: &mut File) -> io::Result<()> {
    // Try a copy-on-write reflink first (btrfs/xfs); the kernel instantly
    // clones extents instead of copying hundreds of megabytes.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::io::AsRawFd;
        const FICLONE: libc::c_ulong = 0x4004_9409;
        if unsafe { libc::ioctl(dst.as_raw_fd(), FICLONE as _, src.as_raw_fd()) } == 0 {
            return Ok(());
        }
    }
    io::copy(src, dst)?;
    Ok(())
}

fn fsync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

fn validate_patch_specs(
    file_len: u64,
    patches: &[(usize, &[u8], &[u8])],
) -> io::Result<()> {
    for &(offset, orig, fix) in patches {
        if orig.len() != fix.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Patch changes file size: orig={}, fix={}",
                    orig.len(),
                    fix.len()
                ),
            ));
        }
        let off = u64::try_from(offset).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "Negative/invalid offset")
        })?;
        let end_orig = off.checked_add(orig.len() as u64);
        let end_fix = off.checked_add(fix.len() as u64);
        match (end_orig, end_fix) {
            (Some(eo), Some(ef)) if eo <= file_len && ef <= file_len => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Patch offset out of bounds: offset={}, patch_size={}, file_size={}",
                        offset,
                        orig.len(),
                        file_len
                    ),
                ))
            }
        }
    }
    Ok(())
}

/// Validates and applies a list of `(offset, orig, fix)` patches to one file.
///
/// All patches are validated against the original file bytes before the first
/// byte is changed. On Unix the replacement is atomic (temp file in the same
/// directory + fsync + rename + directory fsync) and preserves ownership and
/// permissions. On Windows the file is updated in place with fsync and a
/// best-effort rollback on error.
pub fn apply_checked_patches(
    path: &Path,
    patches: &[(usize, &[u8], &[u8])],
) -> io::Result<()> {
    if patches.is_empty() {
        return Ok(());
    }
    ensure_regular_not_symlink(path)?;
    let meta = fs::metadata(path)?;
    let file_len = meta.len();
    validate_patch_specs(file_len, patches)?;

    #[cfg(unix)]
    {
        let (mut tmp_file, tmp_path) = create_temp_next_to(path)?;
        let result = (|| -> io::Result<()> {
            {
                let mut src = File::open(path)?;
                copy_file_data(&mut src, &mut tmp_file)?;
            }
            // Validate every original slice before changing anything.
            let mut buf: Vec<u8> = Vec::new();
            for &(offset, orig, _) in patches {
                buf.resize(orig.len(), 0);
                tmp_file.seek(SeekFrom::Start(offset as u64))?;
                tmp_file.read_exact(&mut buf)?;
                if buf.as_slice() != orig {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Original bytes mismatch at offset {}", offset),
                    ));
                }
            }
            for &(offset, _, fix) in patches {
                tmp_file.seek(SeekFrom::Start(offset as u64))?;
                tmp_file.write_all(fix)?;
            }
            tmp_file.flush()?;
            tmp_file.sync_all()?;
            drop(tmp_file);
            copy_owner_and_mode(&meta, &tmp_path);
            fs::rename(&tmp_path, path)?;
            if let Some(parent) = path.parent() {
                let dir = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
                fsync_dir(dir);
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        return result;
    }

    #[cfg(not(unix))]
    {
        let mut f = OpenOptions::new().read(true).write(true).open(path)?;
        // Validate all originals first.
        let mut buf: Vec<u8> = Vec::new();
        for &(offset, orig, _) in patches {
            buf.resize(orig.len(), 0);
            f.seek(SeekFrom::Start(offset as u64))?;
            f.read_exact(&mut buf)?;
            if buf.as_slice() != orig {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Original bytes mismatch at offset {}", offset),
                ));
            }
        }
        let mut originals: Vec<Vec<u8>> = Vec::with_capacity(patches.len());
        for &(offset, orig, _) in patches {
            let mut cur = vec![0u8; orig.len()];
            f.seek(SeekFrom::Start(offset as u64))?;
            f.read_exact(&mut cur)?;
            originals.push(cur);
        }
        let mut applied = 0usize;
        let mut write_err = None;
        for &(offset, _, fix) in patches {
            if let Err(e) = f.seek(SeekFrom::Start(offset as u64)) {
                write_err = Some(e);
                break;
            }
            if let Err(e) = f.write_all(fix) {
                write_err = Some(e);
                break;
            }
            applied += 1;
        }
        if let Some(e) = write_err {
            for i in 0..applied {
                let (offset, _, _) = patches[i];
                let _ = f.seek(SeekFrom::Start(offset as u64));
                let _ = f.write_all(&originals[i]);
            }
            let _ = f.flush();
            return Err(e);
        }
        f.flush()?;
        f.sync_all()?;
        Ok(())
    }
}

/// Legacy unchecked-signature entry point: reads original bytes and delegates
/// to `apply_checked_patches` so bounds and content validation still apply.
pub fn fast_apply_patches(path: &Path, patches: &[(usize, &[u8])]) -> io::Result<()> {
    if patches.is_empty() {
        return Ok(());
    }
    ensure_regular_not_symlink(path)?;
    let mut src = File::open(path)?;
    let mut originals: Vec<(usize, Vec<u8>)> = Vec::with_capacity(patches.len());
    for &(offset, fix) in patches {
        let mut orig = vec![0u8; fix.len()];
        src.seek(SeekFrom::Start(offset as u64))?;
        src.read_exact(&mut orig)?;
        originals.push((offset, orig));
    }
    let checked: Vec<(usize, &[u8], &[u8])> = patches
        .iter()
        .zip(originals.iter())
        .map(|(&(offset, fix), (_, orig))| (offset, orig.as_slice(), fix))
        .collect();
    apply_checked_patches(path, &checked)
}

/// Atomically writes complete file contents, preserving target ownership and
/// permissions. Refuses symlinks.
pub fn write_file_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    ensure_regular_not_symlink(path)?;
    let meta = fs::metadata(path)?;

    let (mut tmp_file, tmp_path) = create_temp_next_to(path)?;
    let result = (|| -> io::Result<()> {
        tmp_file.write_all(data)?;
        tmp_file.flush()?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        copy_owner_and_mode(&meta, &tmp_path);
        fs::rename(&tmp_path, path)?;
        if let Some(parent) = path.parent() {
            let dir = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            fsync_dir(dir);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn ensure_not_symlink_or_missing(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Refusing to patch symlink",
                ));
            }
            if !meta.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Target is not a regular file",
                ));
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Atomically copies `src` over `dst`, preserving metadata from `src`.
pub fn atomic_copy_with_meta(src: &Path, dst: &Path) -> io::Result<()> {
    ensure_not_symlink_or_missing(dst)?;
    let src_meta = fs::metadata(src)?;

    let (mut tmp_file, tmp_path) = create_temp_next_to(dst)?;
    let result = (|| -> io::Result<()> {
        {
            let mut src_file = File::open(src)?;
            copy_file_data(&mut src_file, &mut tmp_file)?;
        }
        tmp_file.flush()?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        copy_owner_and_mode(&src_meta, &tmp_path);
        fs::rename(&tmp_path, dst)?;
        if let Some(parent) = dst.parent() {
            let dir = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            fsync_dir(dir);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

pub fn apply_string_replacement(
    path: &Path,
    transform: impl FnOnce(&str) -> Result<String, String>,
) -> Result<bool, String> {
    ensure_regular_not_symlink(path)
        .map_err(|e| format!("refusing target {}: {}", path.display(), e))?;
    let mut content = String::new();
    {
        let mut f =
            File::open(path).map_err(|e| format!("cannot open file {}: {}", path.display(), e))?;
        f.read_to_string(&mut content)
            .map_err(|e| format!("cannot read file {}: {}", path.display(), e))?;
    }

    let new_content = transform(&content)?;
    if new_content == content {
        return Ok(false);
    }

    write_file_atomic(path, new_content.as_bytes())
        .map_err(|e| format!("cannot replace original file {}: {}", path.display(), e))?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_in_place_success() {
        let tmp_file =
            std::env::temp_dir().join(format!("agy_test_atomic_{}.bin", std::process::id()));
        fs::write(&tmp_file, b"HELLO WORLD 12345").unwrap();

        fast_apply_patches(&tmp_file, &[(6, b"RUST!")]).unwrap();

        let updated = fs::read(&tmp_file).unwrap();
        assert_eq!(&updated[..11], b"HELLO RUST!");

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn test_atomic_out_of_bounds_rejection() {
        let tmp_file =
            std::env::temp_dir().join(format!("agy_test_bounds_{}.bin", std::process::id()));
        fs::write(&tmp_file, b"SHORT").unwrap();

        let res = fast_apply_patches(&tmp_file, &[(100, b"OVERFLOW")]);
        assert!(res.is_err());

        let content = fs::read(&tmp_file).unwrap();
        assert_eq!(content, b"SHORT");

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn test_checked_patch_rejects_wrong_original() {
        let tmp_file =
            std::env::temp_dir().join(format!("agy_test_orig_{}.bin", std::process::id()));
        fs::write(&tmp_file, b"abcdefgh").unwrap();
        let res = apply_checked_patches(&tmp_file, &[(2, b"WRONG", b"12345")]);
        assert!(res.is_err());
        assert_eq!(fs::read(&tmp_file).unwrap(), b"abcdefgh");
        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn test_apply_string_replacement() {
        let tmp_file =
            std::env::temp_dir().join(format!("agy_test_str_{}.txt", std::process::id()));
        fs::write(&tmp_file, "shouldCheckEligibility() { return false; }").unwrap();

        let changed = apply_string_replacement(&tmp_file, |s| {
            Ok(s.replace("return false;", "return true;"))
        })
        .unwrap();

        assert!(changed);
        let content = fs::read_to_string(&tmp_file).unwrap();
        assert_eq!(content, "shouldCheckEligibility() { return true; }");

        let _ = fs::remove_file(&tmp_file);
    }

    #[cfg(unix)]
    #[test]
    fn test_refuses_symlink() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("agy_test_symlink_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.bin");
        let link = dir.join("link.bin");
        fs::write(&real, b"ineligible").unwrap();
        symlink(&real, &link).unwrap();
        let res = apply_checked_patches(&link, &[(0, b"ineligible", b"inexigible")]);
        assert!(res.is_err());
        assert_eq!(fs::read(&real).unwrap(), b"ineligible");
        let _ = fs::remove_dir_all(&dir);
    }
}
