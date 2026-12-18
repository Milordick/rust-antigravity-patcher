//! Shared binary literal gate: `ineligible` -> `inexigible`.
//!
//! Method ported from ag-unblock-rs via the reference Python patcher
//! (`source/patcher/utils/literal.py`). Both literals are exactly 10 bytes, so
//! file size and all offsets stay invariant; the patch is architecture and OS
//! independent (x64 / ARM64 / Android Termux) and needs no machine-code gates.

use std::fs::File;
use std::path::Path;

use crate::core::atomic::{apply_checked_patches, atomic_copy_with_meta};
use crate::core::backup::refresh_backup;
use crate::core::gate::GateStatus;

/// Both literals are exactly 10 bytes — file size is invariant.
pub const OLD: &[u8] = b"ineligible";
pub const NEW: &[u8] = b"inexigible";
pub const GATE_DESC: &str = "ineligible -> inexigible (client gate)";

/// Runs `func` over the file bytes. Uses mmap on non-macOS for low memory use;
/// on macOS reads into memory to avoid CODESIGNING SIGKILL when scanning
/// signed Mach-O binaries.
pub fn with_file_bytes<T>(
    path: &Path,
    func: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    #[cfg(target_os = "macos")]
    {
        let data = std::fs::read(path)
            .map_err(|e| format!("read error {}: {}", path.display(), e))?;
        func(&data)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let f = File::open(path)
            .map_err(|e| format!("read error {}: {}", path.display(), e))?;
        let len = f
            .metadata()
            .map_err(|e| format!("metadata error {}: {}", path.display(), e))?
            .len();
        if len == 0 {
            return func(&[]);
        }
        let mmap = unsafe { memmap2::Mmap::map(&f) }
            .map_err(|e| format!("cannot map {}: {}", path.display(), e))?;
        func(&mmap)
    }
}

/// True when `needle` occurs in `data` at least once (early exit).
pub fn contains_subslice(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || data.len() < needle.len() {
        return false;
    }
    memchr::memmem::find(data, needle).is_some()
}

/// Counts non-overlapping occurrences of `needle` in `data`.
pub fn count_subslice(data: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || data.len() < needle.len() {
        return 0;
    }
    let finder = memchr::memmem::Finder::new(needle);
    let mut count = 0usize;
    let mut pos = 0usize;
    while pos + needle.len() <= data.len() {
        match finder.find(&data[pos..]) {
            Some(rel) => {
                count += 1;
                pos += rel + needle.len();
            }
            None => break,
        }
    }
    count
}

/// Offsets of all non-overlapping occurrences of `needle`.
pub fn offsets_of(data: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || data.len() < needle.len() {
        return Vec::new();
    }
    let finder = memchr::memmem::Finder::new(needle);
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + needle.len() <= data.len() {
        match finder.find(&data[pos..]) {
            Some(rel) => {
                let idx = pos + rel;
                out.push(idx);
                pos = idx + needle.len();
            }
            None => break,
        }
    }
    out
}

/// Replaces all non-overlapping occurrences of `old` with `new` in `data`.
/// Lengths must match (otherwise offsets would shift).
pub fn replace_subslice(data: &mut [u8], old: &[u8], new: &[u8]) -> Result<usize, String> {
    if old.is_empty() {
        return Err("literal patch needle must not be empty".into());
    }
    if old.len() != new.len() {
        return Err("literal patch must preserve file size".into());
    }
    let offs = offsets_of(data, old);
    for idx in &offs {
        data[*idx..*idx + old.len()].copy_from_slice(new);
    }
    Ok(offs.len())
}

/// Status by literal counts:
/// - patched   — `inexigible` present, no `ineligible`
/// - unpatched — `ineligible` present (even alongside `inexigible`; remaining
///               old occurrences are patched)
/// - unknown   — neither literal present (unsupported version)
pub fn status_of_counts(n_old: usize, n_new: usize) -> GateStatus {
    if n_new > 0 && n_old == 0 {
        GateStatus::Patched
    } else if n_old > 0 {
        GateStatus::Unpatched
    } else {
        GateStatus::Unknown
    }
}

pub fn status_of_data(data: &[u8]) -> GateStatus {
    // Single pass over the shared `ine` prefix of both 10-byte literals:
    // any remaining `ineligible` means Unpatched (early exit), otherwise a
    // seen `inexigible` means Patched, else Unknown.
    let finder = memchr::memmem::Finder::new(b"ine");
    let mut pos = 0usize;
    let mut saw_new = false;
    while pos + 3 <= data.len() {
        let Some(rel) = finder.find(&data[pos..]) else {
            break;
        };
        let idx = pos + rel;
        if idx + OLD.len() <= data.len() {
            let tail = &data[idx..idx + OLD.len()];
            if tail == OLD {
                return GateStatus::Unpatched;
            }
            if tail == NEW {
                saw_new = true;
            }
        }
        pos = idx + 3;
    }
    if saw_new {
        GateStatus::Patched
    } else {
        GateStatus::Unknown
    }
}

/// Non-throwing status check matching the reference `get_status(path)`.
pub fn get_status(path: &Path) -> GateStatus {
    if !path.is_file() {
        return GateStatus::Unknown;
    }
    with_file_bytes(path, |data| Ok(status_of_data(data))).unwrap_or(GateStatus::Unknown)
}

pub struct LiteralScan {
    pub status: GateStatus,
    pub old_count: usize,
    pub new_count: usize,
    pub old_offsets: Vec<usize>,
    pub new_offsets: Vec<usize>,
}

pub fn scan_file(path: &Path) -> Result<LiteralScan, String> {
    with_file_bytes(path, |data| {
        let old_offsets = offsets_of(data, OLD);
        let new_offsets = offsets_of(data, NEW);
        Ok(LiteralScan {
            status: status_of_counts(old_offsets.len(), new_offsets.len()),
            old_count: old_offsets.len(),
            new_count: new_offsets.len(),
            old_offsets,
            new_offsets,
        })
    })
}

/// Applies the literal gate to `path`.
///
/// - Returns `Ok(false)` when the file is already fully patched.
/// - Refuses symlinks and files with no literal at all (unsupported build).
/// - Patches every remaining `ineligible` occurrence at once.
/// - Backup `<path><bak_ext>` is created/refreshed only when the file is
///   100% pristine (no `inexigible` present yet), never from a partial patch.
/// - On POSIX the write is atomic (temp + rename), preserving mode/owner.
pub fn apply_literal_patch(path: &Path, bak_ext: &str) -> Result<bool, String> {
    crate::core::atomic::ensure_regular_not_symlink(path)
        .map_err(|e| format!("refusing target {}: {}", path.display(), e))?;

    let scan = scan_file(path)?;
    match scan.status {
        GateStatus::Patched => return Ok(false),
        GateStatus::Unknown => {
            return Err(
                "ineligible literal not found — nothing to patch (unsupported version?)".into(),
            );
        }
        GateStatus::Unpatched => {}
    }
    if scan.old_offsets.is_empty() {
        return Err("ineligible literal not found — nothing to patch".into());
    }

    // Snapshot only from a completely clean build (no NEW literal yet).
    if scan.new_count == 0 {
        refresh_backup(path, bak_ext).map_err(|e| format!("backup error: {}", e))?;
    }

    let patches: Vec<(usize, &[u8], &[u8])> = scan
        .old_offsets
        .iter()
        .map(|&off| (off, OLD, NEW))
        .collect();
    apply_checked_patches(path, &patches).map_err(|e| format!("write error: {}", e))?;

    Ok(true)
}

/// Restores a literal-patched target.
///
/// - Already clean (`status != patched`) => `Ok(false)` (downgrade protection).
/// - Backup exists => atomically restores the exact original build.
/// - No backup => byte-exact in-place revert `inexigible -> ineligible`.
pub fn restore_literal_patch(path: &Path, bak_ext: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Err(format!("target is not a file: {}", path.display()));
    }
    let status = get_status(path);
    if status != GateStatus::Patched {
        return Ok(false);
    }

    let bak_str = format!("{}{}", path.display(), bak_ext);
    let bak = Path::new(&bak_str);
    if bak.is_file() {
        atomic_copy_with_meta(bak, path)
            .map_err(|e| format!("restore error: {}", e))?;
        return Ok(true);
    }

    let new_offsets = with_file_bytes(path, |data| Ok(offsets_of(data, NEW)))?;
    if new_offsets.is_empty() {
        return Err("nothing to revert on place (inexigible literal not found)".into());
    }
    let patches: Vec<(usize, &[u8], &[u8])> = new_offsets
        .iter()
        .map(|&off| (off, NEW, OLD))
        .collect();
    apply_checked_patches(path, &patches).map_err(|e| format!("restore error: {}", e))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_count_offsets_and_replace() {
        let original = b"foo ineligible bar ineligibleTiers baz";
        assert_eq!(count_subslice(original, OLD), 2);
        assert_eq!(count_subslice(original, NEW), 0);
        assert_eq!(offsets_of(original, OLD), vec![4, 19]);

        let mut data = original.to_vec();
        let n = replace_subslice(&mut data, OLD, NEW).unwrap();
        assert_eq!(n, 2);
        assert_eq!(data, b"foo inexigible bar inexigibleTiers baz".to_vec());
        assert_eq!(data.len(), original.len());
        assert_eq!(count_subslice(&data, OLD), 0);
    }

    #[test]
    fn test_revert_is_byte_exact() {
        let original = b"ineligibleineligibleineligible";
        let mut data = original.to_vec();
        replace_subslice(&mut data, OLD, NEW).unwrap();
        replace_subslice(&mut data, NEW, OLD).unwrap();
        assert_eq!(data, original.to_vec());
    }

    #[test]
    fn test_status_detection() {
        assert_eq!(status_of_data(b"ineligible"), GateStatus::Unpatched);
        assert_eq!(status_of_data(b"inexigible"), GateStatus::Patched);
        assert_eq!(status_of_data(b"nothing here"), GateStatus::Unknown);
        assert_eq!(
            status_of_data(b"ineligibleinexigible"),
            GateStatus::Unpatched
        );
        assert_eq!(
            status_of_data(b"inexigible middle ineligible"),
            GateStatus::Unpatched
        );
        assert_eq!(status_of_data(b"define line nine"), GateStatus::Unknown);
        assert_eq!(
            status_of_data(b"prefix inexigible suffix"),
            GateStatus::Patched
        );
    }

    #[test]
    fn test_replace_rejects_size_change() {
        let mut data = b"ineligible".to_vec();
        assert!(replace_subslice(&mut data, OLD, b"inexig").is_err());
    }
}
