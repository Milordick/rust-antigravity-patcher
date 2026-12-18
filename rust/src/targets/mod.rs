pub mod ide;
pub mod manager;
pub mod agy;
pub mod vscode;

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use crate::core::arch::{detect_arch_of_file, Arch};

/// Environment lookup that accepts several spelling variants (Windows env
/// names are case-insensitive there, but tests/locales may set uppercase
/// variants on other platforms).
pub fn env_any(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(v) = std::env::var(name) {
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

/// ASCII case-insensitive substring check without allocating a lowercase copy.
pub fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// ASCII case-insensitive prefix check without allocating.
pub fn starts_with_ascii_ignore_case(haystack: &str, prefix: &str) -> bool {
    let h = haystack.as_bytes();
    let p = prefix.as_bytes();
    h.len() >= p.len() && h[..p.len()].eq_ignore_ascii_case(p)
}

/// Strips surrounding whitespace/quotes from a user-supplied path.
pub fn clean_path_input(raw: &str) -> String {
    raw.trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string()
}

/// Expands `~`, `$VAR` / `${VAR}` and Windows `%VAR%` in a user path.
pub fn expand_user_path(raw: &str) -> PathBuf {
    let cleaned = clean_path_input(raw);
    let home = env_any(&["HOME", "USERPROFILE"]).unwrap_or_default();

    let mut expanded = if cleaned == "~" {
        home.clone()
    } else if let Some(rest) = cleaned.strip_prefix("~/") {
        if home.is_empty() {
            cleaned.clone()
        } else {
            format!("{}/{}", home.trim_end_matches('/'), rest)
        }
    } else if let Some(rest) = cleaned.strip_prefix("~\\") {
        if home.is_empty() {
            cleaned.clone()
        } else {
            format!("{}\\{}", home.trim_end_matches(['/', '\\']), rest)
        }
    } else {
        cleaned.clone()
    };

    // ${VAR} and $VAR
    let mut out = String::with_capacity(expanded.len());
    let chars: Vec<char> = expanded.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                if let Some(end_rel) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let name: String = chars[i + 2..i + 2 + end_rel].iter().collect();
                    out.push_str(&std::env::var(name).unwrap_or_default());
                    i = i + 3 + end_rel;
                    continue;
                }
            } else {
                let start = i + 1;
                let mut end = start;
                while end < chars.len()
                    && (chars[end].is_ascii_alphanumeric() || chars[end] == '_')
                {
                    end += 1;
                }
                if end > start {
                    let name: String = chars[start..end].iter().collect();
                    out.push_str(&std::env::var(name).unwrap_or_default());
                    i = end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    expanded = out;

    // %VAR% (Windows style)
    if expanded.contains('%') {
        let mut res = String::with_capacity(expanded.len());
        let mut rest = expanded.as_str();
        while let Some(start) = rest.find('%') {
            res.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            if let Some(end) = after.find('%') {
                let name = &after[..end];
                res.push_str(&std::env::var(name).unwrap_or_default());
                rest = &after[end + 1..];
            } else {
                res.push('%');
                rest = after;
                break;
            }
        }
        res.push_str(rest);
        expanded = res;
    }

    PathBuf::from(expanded)
}

/// All auto-discovered target paths, resolved in parallel where possible.
pub struct TargetPaths {
    pub ide: Option<PathBuf>,
    pub manager: Option<PathBuf>,
    pub agy: Option<PathBuf>,
    pub vscode: Option<PathBuf>,
    pub vscode_agy: Option<PathBuf>,
}

/// Fast auto-discovery for all five targets. IDE is resolved once, then the
/// manager search (which may reuse the IDE hint) overlaps with the cheap
/// CLI/VS Code lookups in a single worker thread.
pub fn discover_all() -> TargetPaths {
    let ide = ide::find_ide_main_js();
    let (manager, agy, vscode, vscode_agy) = std::thread::scope(|scope| {
        let mgr_handle = scope.spawn(|| manager::find_manager_binary_with_ide(ide.as_deref()));
        let agy = agy::find_agy_binary();
        let vscode = vscode::find_extension_js();
        let vscode_agy = vscode::find_gemini_antigravity_binary();
        (
            mgr_handle.join().unwrap_or(None),
            agy,
            vscode,
            vscode_agy,
        )
    });
    TargetPaths {
        ide,
        manager,
        agy,
        vscode,
        vscode_agy,
    }
}

/// Pick the best binary from a list of candidate paths.
///
/// Strategy: collect every candidate that exists, dedup by canonical path
/// (symlinks collapse to one entry), order newest-mtime-first (larger file
/// wins ties), then accept the first candidate that is actually a native
/// executable (ELF/PE/Mach-O, x64 or arm64). A shell stub, installer shim
/// or leftover wrapper that merely shares the target's file name no longer
/// wins just by being listed first — this is the "collect all, newest
/// wins" approach, with a robust header architecture check on top.
///
/// Returns `None` when no candidate looks like a real binary, so callers
/// report "not found" instead of patching (or misdiagnosing) the wrong file.
pub fn select_best_binary(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut seen_raw: HashSet<PathBuf> = HashSet::with_capacity(candidates.len());
    let mut ranked: Vec<(SystemTime, u64, PathBuf)> = Vec::new();

    for mut c in candidates {
        // Skip duplicate candidate paths before any syscall.
        if !seen_raw.insert(c.clone()) {
            continue;
        }
        // Prefer the real target path: patch/restore refuses symlinks, and the
        // symlink keeps pointing at the updated real file. A single lstat per
        // candidate is enough for regular files (type + size + mtime).
        let sym_meta = match fs::symlink_metadata(&c) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let meta = if sym_meta.file_type().is_symlink() {
            // Resolve symlink to its real file; then use target metadata.
            let Ok(real) = fs::canonicalize(&c) else { continue };
            let Ok(target_meta) = fs::metadata(&real) else { continue };
            if !target_meta.is_file() {
                continue;
            }
            c = real;
            target_meta
        } else if sym_meta.file_type().is_file() {
            sym_meta
        } else {
            continue;
        };
        // Fast dedup: absolute paths are already normalized; canonicalize
        // only relative candidates.
        let key = if c.is_absolute() {
            c.clone()
        } else {
            fs::canonicalize(&c).unwrap_or_else(|_| c.clone())
        };
        if !seen.insert(key) {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let size = meta.len();
        ranked.push((mtime, size, c));
    }

    // Newest first; on equal mtime prefer the larger file.
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, _, path) in ranked {
        if detect_arch_of_file(&path) != Arch::Other {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn elf_bytes(machine: u16) -> [u8; 64] {
        let mut b = [0u8; 64];
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2; // 64-bit
        b[5] = 1; // little endian
        b[18..20].copy_from_slice(&machine.to_le_bytes());
        b
    }

    fn tmp_file(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join("agy_finder_test");
        let _ = fs::create_dir_all(&dir);
        let p = dir.join(name);
        let mut f = fs::File::create(&p).unwrap();
        f.write_all(data).unwrap();
        f.sync_all().unwrap();
        p
    }

    fn cleanup(paths: &[PathBuf]) {
        for p in paths {
            let _ = fs::remove_file(p);
        }
    }

    fn pe_bytes(machine: u16) -> Vec<u8> {
        let mut b = vec![0u8; 256];
        b[0] = b'M';
        b[1] = b'Z';
        // e_lfanew at 0x3C points to PE header at 0x80
        b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        // Machine at e_lfanew + 4
        b[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        b
    }

    #[test]
    fn test_selects_windows_pe_binary_over_batch_shim() {
        let real_pe = tmp_file("agy_win.exe", &pe_bytes(0x8664)); // x64 PE
        let shim_bat = tmp_file("agy_win.bat", b"@echo off\r\ncall node agy.js\r\n");
        let picked = select_best_binary(vec![shim_bat.clone(), real_pe.clone()]);
        assert_eq!(picked, Some(real_pe.clone()));
        cleanup(&[shim_bat, real_pe]);
    }

    #[test]
    fn test_windows_pe_arm64_selection() {
        let real_pe = tmp_file("language_server_windows_arm64.exe", &pe_bytes(0xAA64)); // Arm64 PE
        let picked = select_best_binary(vec![real_pe.clone()]);
        assert_eq!(picked, Some(real_pe.clone()));
        cleanup(&[real_pe]);
    }

    #[test]
    fn test_rejects_newer_larger_stub_in_favor_of_real_binary() {
        // Regression test for the Termux/Linux bug: a 20 KB shim named `agy`
        // (newer and even larger than the header-only fake, like the real
        // 20 KB vs 180 MB case) must not win over the real binary.
        let real = tmp_file("agy_real", &elf_bytes(0xB7)); // arm64 ELF
        let stub = tmp_file("agy_stub", &vec![b'#'; 20 * 1024]);
        let picked = select_best_binary(vec![stub.clone(), real.clone()]);
        assert_eq!(picked, Some(real.clone()));
        cleanup(&[stub, real]);
    }

    #[test]
    fn test_newest_valid_binary_wins() {
        let old = tmp_file("agy_old", &elf_bytes(0x3E)); // x64 ELF
        std::thread::sleep(std::time::Duration::from_millis(30));
        let new = tmp_file("agy_new", &elf_bytes(0xB7)); // arm64 ELF
        let picked = select_best_binary(vec![old.clone(), new.clone()]);
        assert_eq!(picked, Some(new.clone()));
        cleanup(&[old, new]);
    }

    #[test]
    fn test_returns_none_when_no_candidate_is_a_binary() {
        let stub = tmp_file("agy_only_stub", b"#!/bin/sh\necho shim\n");
        assert_eq!(select_best_binary(vec![stub.clone()]), None);
        cleanup(&[stub]);
    }

    #[test]
    fn test_skips_missing_files() {
        let missing = std::env::temp_dir().join("agy_finder_test/agy_missing_file_xyz");
        let _ = fs::remove_file(&missing);
        assert_eq!(select_best_binary(vec![missing]), None);
    }

    #[cfg(unix)]
    #[test]
    fn test_dedups_symlinks() {
        use std::os::unix::fs::symlink;
        let real = tmp_file("agy_sym_target", &elf_bytes(0xB7));
        let link = std::env::temp_dir().join("agy_finder_test/agy_sym_link");
        let _ = fs::remove_file(&link);
        symlink(&real, &link).unwrap();
        // Both entries resolve to the same file; either path is acceptable.
        let picked = select_best_binary(vec![link.clone(), real.clone()]);
        assert!(picked == Some(link.clone()) || picked == Some(real.clone()));
        cleanup(&[link, real]);
    }

    #[test]
    fn test_windows_ide_discovery_via_localappdata() {
        let _guard = ENV_LOCK.lock().unwrap();
        let test_root = std::env::temp_dir().join("win_ide_test");
        let main_js = test_root.join("Programs/Antigravity IDE/resources/app/out/main.js");
        let _ = fs::create_dir_all(main_js.parent().unwrap());
        fs::write(&main_js, b"console.log('antigravity');").unwrap();

        let old_lad = std::env::var("LOCALAPPDATA").ok();
        std::env::set_var("LOCALAPPDATA", test_root.to_str().unwrap());

        let found = ide::find_ide_main_js();
        if let Some(ref val) = old_lad {
            std::env::set_var("LOCALAPPDATA", val);
        } else {
            std::env::remove_var("LOCALAPPDATA");
        }
        let _ = fs::remove_dir_all(&test_root);

        assert!(found.is_some());
        assert_eq!(found.unwrap().file_name().unwrap(), "main.js");
    }

    #[test]
    fn test_windows_manager_discovery_in_extensions_bin() {
        let _guard = ENV_LOCK.lock().unwrap();
        let test_root = std::env::temp_dir().join("win_mgr_test");
        let bin_path = test_root.join("Programs/Antigravity IDE/resources/app/extensions/antigravity/bin/language_server_windows_x64.exe");
        let _ = fs::create_dir_all(bin_path.parent().unwrap());
        fs::write(&bin_path, pe_bytes(0x8664)).unwrap();

        let old_lad = std::env::var("LOCALAPPDATA").ok();
        std::env::set_var("LOCALAPPDATA", test_root.to_str().unwrap());

        let found = manager::find_manager_binary();
        if let Some(ref val) = old_lad {
            std::env::set_var("LOCALAPPDATA", val);
        } else {
            std::env::remove_var("LOCALAPPDATA");
        }
        let _ = fs::remove_dir_all(&test_root);

        assert!(found.is_some());
        assert_eq!(found.unwrap().file_name().unwrap(), "language_server_windows_x64.exe");
    }

    #[test]
    fn test_windows_agy_discovery_in_gemini() {
        let _guard = ENV_LOCK.lock().unwrap();
        let test_root = std::env::temp_dir().join("win_agy_test");
        let agy_path = test_root.join(".gemini/antigravity-cli/bin/agy.exe");
        let _ = fs::create_dir_all(agy_path.parent().unwrap());
        fs::write(&agy_path, pe_bytes(0x8664)).unwrap();

        let old_up = std::env::var("USERPROFILE").ok();
        std::env::set_var("USERPROFILE", test_root.to_str().unwrap());

        let found = agy::find_agy_binary();
        if let Some(ref val) = old_up {
            std::env::set_var("USERPROFILE", val);
        } else {
            std::env::remove_var("USERPROFILE");
        }
        let _ = fs::remove_dir_all(&test_root);

        assert!(found.is_some());
        assert_eq!(found.unwrap().file_name().unwrap(), "agy.exe");
    }

    #[test]
    fn test_windows_vscode_discovery() {
        let _guard = ENV_LOCK.lock().unwrap();
        let test_root = std::env::temp_dir().join("win_vscode_test");
        let ext_js = test_root.join(".vscode/extensions/google.google-antigravity-0.9.0/extension.js");
        let bin_path = test_root.join(".gemini/bin/antigravity.exe");
        let _ = fs::create_dir_all(ext_js.parent().unwrap());
        let _ = fs::create_dir_all(bin_path.parent().unwrap());
        fs::write(&ext_js, b"module.exports = {};").unwrap();
        fs::write(&bin_path, pe_bytes(0x8664)).unwrap();

        let old_up = std::env::var("USERPROFILE").ok();
        std::env::set_var("USERPROFILE", test_root.to_str().unwrap());

        let found_js = vscode::find_extension_js();
        let found_bin = vscode::find_gemini_antigravity_binary();

        if let Some(ref val) = old_up {
            std::env::set_var("USERPROFILE", val);
        } else {
            std::env::remove_var("USERPROFILE");
        }
        let _ = fs::remove_dir_all(&test_root);

        assert!(found_js.is_some());
        assert_eq!(found_js.unwrap().file_name().unwrap(), "extension.js");
        assert!(found_bin.is_some());
        assert_eq!(found_bin.unwrap().file_name().unwrap(), "antigravity.exe");
    }
}
