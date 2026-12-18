//! Antigravity CLI (agy) binary patcher and discovery.
//!
//! Patch gate (ported from the reference Python patcher / ag-unblock-rs):
//! replace the 10-byte protobuf literal `ineligible` with the same-length
//! literal `inexigible`. This is architecture- and OS-independent (x64/ARM64,
//! Linux/macOS/Windows/Android Termux), requires no machine-code signatures,
//! and is reversible byte-for-byte even without a backup.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::core::atomic::{apply_checked_patches, ensure_regular_not_symlink};
use crate::core::backup::refresh_backup;
use crate::core::cache::{drop_cached, get_cached, put_cached};
use crate::core::gate::GateStatus;
use crate::core::literal;
use crate::core::macos::{ensure_macos_writable, resign_macos_binary};

pub const BAK_EXT: &str = ".agybak";
pub const UPDATER_URL: &[u8] = b"https://antigravity-cli-auto-updater-974169037036.us-central1.run.app";
pub const DISABLED_URL: &[u8] = b"http://127.0.0.1:9999/disabled-auto-updater-server-url-disabled-block";
const UPDATE_LOCK_PATH: &str = "/workspace/.update_lock";
const CACHE_METHOD: &str = "literal";

#[derive(Debug, Clone)]
pub struct AgyStatus {
    pub exists: bool,
    pub is_patched: bool,
    pub is_android: bool,
    pub file_size: u64,
}

/// Detects Android aarch64 ELF binaries (Termux / Android builds).
pub fn is_android_aarch64(data: &[u8]) -> bool {
    if data.len() < 64 || &data[..4] != b"\x7fELF" {
        return false;
    }
    if data[4] != 2 || data[5] != 1 {
        return false;
    }
    let machine = u16::from_le_bytes([data[18], data[19]]);
    if machine != 0xB7 {
        return false;
    }
    let head_limit = data.len().min(65536);
    let head = &data[..head_limit];
    memchr::memmem::find(head, b"Android").is_some()
        || memchr::memmem::find(head, b".note.android.ident").is_some()
        || memchr::memmem::find(head, b"/system/bin/linker64").is_some()
}

struct AgyScan {
    status: GateStatus,
    new_count: usize,
    literal_offsets: Vec<usize>,
    url_patches: Vec<(usize, &'static [u8], &'static [u8])>,
}

fn scan_agy(path: &Path) -> Result<AgyScan, String> {
    let lock_path = Path::new(UPDATE_LOCK_PATH);
    let lock_exists = lock_path.exists();
    let lock_active = fs::read_to_string(lock_path)
        .map(|s| s.trim() != "false")
        .unwrap_or(false);

    literal::with_file_bytes(path, |data| {
        let old_offsets = literal::offsets_of(data, literal::OLD);
        let new_offsets = literal::offsets_of(data, literal::NEW);
        let status = literal::status_of_counts(old_offsets.len(), new_offsets.len());

        let mut url_patches = Vec::new();
        if lock_active {
            if let Some(off) = memchr::memmem::find(data, UPDATER_URL) {
                url_patches.push((off, UPDATER_URL, DISABLED_URL));
            }
        } else if lock_exists {
            if let Some(off) = memchr::memmem::find(data, DISABLED_URL) {
                url_patches.push((off, DISABLED_URL, UPDATER_URL));
            }
        }

        Ok(AgyScan {
            status,
            new_count: new_offsets.len(),
            literal_offsets: old_offsets,
            url_patches,
        })
    })
}

pub fn check_agy_status(path: &Path) -> AgyStatus {
    if !path.is_file() {
        return AgyStatus {
            exists: false,
            is_patched: false,
            is_android: false,
            file_size: 0,
        };
    }

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => {
            return AgyStatus {
                exists: true,
                is_patched: false,
                is_android: false,
                file_size: 0,
            }
        }
    };
    let sz = meta.len();

    // Check cache (only entries produced by the literal-gate scanner).
    if let Some(val) = get_cached(path) {
        if let Some(arr) = val.as_array() {
            if arr.get(3).and_then(|v| v.as_str()) == Some(CACHE_METHOD) {
                let state = arr[0].as_str().unwrap_or("");
                let is_android = arr.get(2).and_then(|v| v.as_bool()).unwrap_or(false);
                return AgyStatus {
                    exists: true,
                    is_patched: state == "patched",
                    is_android,
                    file_size: sz,
                };
            }
        }
    }

    let scan = match literal::with_file_bytes(path, |data| {
        Ok((
            literal::status_of_data(data),
            is_android_aarch64(data),
        ))
    }) {
        Ok(v) => v,
        Err(_) => {
            return AgyStatus {
                exists: true,
                is_patched: false,
                is_android: false,
                file_size: sz,
            }
        }
    };
    let (status, is_android) = scan;

    let state_str = status.as_str();
    put_cached(
        path,
        serde_json::json!([state_str, null, is_android, CACHE_METHOD]),
    );

    AgyStatus {
        exists: true,
        is_patched: status == GateStatus::Patched,
        is_android,
        file_size: sz,
    }
}

pub fn apply_agy_patch(path: &Path) -> Result<bool, String> {
    if !path.is_file() {
        return Err(format!("agy binary not found: {}", path.display()));
    }
    ensure_regular_not_symlink(path)
        .map_err(|e| format!("refusing target {}: {}", path.display(), e))?;

    let scan = scan_agy(path)?;
    if scan.status == GateStatus::Unknown {
        return Err(
            "ineligible literal not found — nothing to patch (unsupported version?)".into(),
        );
    }

    let mut patches: Vec<(usize, &[u8], &[u8])> = scan
        .literal_offsets
        .iter()
        .map(|&off| (off, literal::OLD, literal::NEW))
        .collect();
    patches.extend(scan.url_patches.iter().copied());

    if patches.is_empty() {
        return Ok(false); // already fully patched
    }

    // Snapshot only from a 100% pristine file (no inexigible literal yet).
    if scan.status == GateStatus::Unpatched
        && scan.new_count == 0
        && !scan.literal_offsets.is_empty()
    {
        ensure_macos_writable(path);
        refresh_backup(path, BAK_EXT).map_err(|e| format!("backup error: {}", e))?;
    }

    ensure_macos_writable(path);
    apply_checked_patches(path, &patches).map_err(|e| format!("write error: {}", e))?;
    resign_macos_binary(path);
    drop_cached(path);
    Ok(true)
}

pub fn restore_agy(path: &Path) -> Result<bool, String> {
    if !path.is_file() {
        return Err(format!("target is not a file: {}", path.display()));
    }
    // Downgrade protection: already clean => nothing to restore.
    if literal::get_status(path) != GateStatus::Patched {
        return Ok(false);
    }
    if ensure_regular_not_symlink(path).is_err() {
        return Err("Refusing to restore symlink".into());
    }

    ensure_macos_writable(path);
    let restored = literal::restore_literal_patch(path, BAK_EXT)?;
    if restored {
        resign_macos_binary(path);
        drop_cached(path);
    }
    Ok(restored)
}

pub fn set_update_lock(path: &Path, lock: bool) -> Result<bool, String> {
    if !path.is_file() {
        return Err(format!("agy binary not found: {}", path.display()));
    }
    ensure_regular_not_symlink(path)
        .map_err(|e| format!("refusing target {}: {}", path.display(), e))?;

    let (from, to): (&[u8], &[u8]) = if lock {
        (UPDATER_URL, DISABLED_URL)
    } else {
        (DISABLED_URL, UPDATER_URL)
    };

    let found_off = literal::with_file_bytes(path, |data| {
        Ok(memchr::memmem::find(data, from))
    })?;

    if let Some(off) = found_off {
        ensure_macos_writable(path);
        apply_checked_patches(path, &[(off, from, to)])
            .map_err(|e| format!("write update lock failed: {}", e))?;
        resign_macos_binary(path);
        drop_cached(path);
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Adds glob-like candidate patterns (`agy/bin`, `agy/*/bin`, `agy*/agy`)
/// under a root directory, matching the reference discovery behavior.
fn push_agy_glob_candidates(root: &Path, exe: &str, candidates: &mut Vec<PathBuf>) {
    if !root.is_dir() {
        return;
    }
    candidates.push(root.join("agy").join("bin").join(exe));
    candidates.push(root.join("antigravity-cli").join("bin").join(exe));
    candidates.push(root.join("antigravity").join("bin").join(exe));

    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            // Check the name first so unrelated entries never hit stat/read_dir.
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy();
            let is_exact = name.eq_ignore_ascii_case("agy")
                || name.eq_ignore_ascii_case("antigravity-cli")
                || name.eq_ignore_ascii_case("antigravity");
            let is_prefixed = crate::targets::starts_with_ascii_ignore_case(&name, "agy")
                || crate::targets::starts_with_ascii_ignore_case(&name, "antigravity");
            if !is_exact && !is_prefixed {
                continue;
            }
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let p = entry.path();
            if is_exact {
                if let Ok(sub) = fs::read_dir(&p) {
                    for sub_entry in sub.flatten() {
                        if !sub_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                            continue;
                        }
                        let sp = sub_entry.path();
                        candidates.push(sp.join("bin").join(exe));
                        candidates.push(sp.join(exe));
                    }
                }
            }
            if is_prefixed {
                candidates.push(p.join(exe));
                candidates.push(p.join("bin").join(exe));
            }
        }
    }
}

fn push_agy_root_env(root: &Path, exe: &str, candidates: &mut Vec<PathBuf>) {
    push_agy_glob_candidates(root, exe, candidates);
    let programs = root.join("Programs");
    if programs.is_dir() {
        push_agy_glob_candidates(&programs, exe, candidates);
    }
}

pub fn find_agy_binary() -> Option<PathBuf> {
    let mut homes = Vec::new();
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            homes.push(PathBuf::from(h));
        }
    }
    if let Ok(u) = std::env::var("USERPROFILE") {
        if !u.is_empty() {
            let p = PathBuf::from(u);
            if !homes.contains(&p) {
                homes.push(p);
            }
        }
    }

    let mut candidates = Vec::new();

    if let Ok(prefix) = std::env::var("PREFIX") {
        if !prefix.is_empty() {
            let p = Path::new(&prefix);
            candidates.push(p.join("bin/agy"));
            candidates.push(p.join("bin/antigravity"));
            push_agy_glob_candidates(&p.join("share"), "agy", &mut candidates);
            push_agy_glob_candidates(&p.join("lib"), "agy", &mut candidates);
        }
    }

    candidates.push(PathBuf::from("/data/data/com.termux/files/usr/bin/agy"));
    candidates.push(PathBuf::from("/data/data/com.termux/files/usr/bin/antigravity"));
    candidates.push(PathBuf::from("/root/.local/bin/agy"));
    candidates.push(PathBuf::from("/workspace/bin/agy"));
    candidates.push(PathBuf::from("/workspace/agy"));

    for h in &homes {
        candidates.push(h.join(".local/bin/agy"));
        candidates.push(h.join(".local/bin/agy.exe"));
        candidates.push(h.join(".local/bin/antigravity"));
        candidates.push(h.join(".local/bin/antigravity.exe"));
        candidates.push(h.join("bin/agy"));
        candidates.push(h.join("bin/agy.exe"));
        candidates.push(h.join("bin/antigravity"));
        candidates.push(h.join("bin/antigravity.exe"));
        // .gemini paths
        candidates.push(h.join(".gemini/antigravity-cli/bin/agy.exe"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/agy"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/antigravity.exe"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/antigravity"));
        candidates.push(h.join(".gemini/antigravity-cli/agy.exe"));
        candidates.push(h.join(".gemini/antigravity-cli/agy"));
        candidates.push(h.join(".gemini/bin/agy.exe"));
        candidates.push(h.join(".gemini/bin/agy"));
        candidates.push(h.join(".gemini/bin/antigravity.exe"));
        candidates.push(h.join(".gemini/bin/antigravity"));
        // cargo bin
        candidates.push(h.join(".cargo/bin/agy.exe"));
        candidates.push(h.join(".cargo/bin/agy"));
        // scoop in user home
        push_agy_glob_candidates(&h.join("scoop/apps"), "agy.exe", &mut candidates);
        candidates.push(h.join("scoop/shims/agy.exe"));
        candidates.push(h.join("scoop/apps/antigravity-cli/current/agy.exe"));
        candidates.push(h.join("scoop/apps/agy/current/agy.exe"));
        push_agy_glob_candidates(&h.join("AppData/Local/scoop/apps"), "agy.exe", &mut candidates);
        candidates.push(h.join("AppData/Local/scoop/shims/agy.exe"));
        candidates.push(h.join("AppData/Local/scoop/apps/antigravity-cli/current/agy.exe"));
        candidates.push(h.join("AppData/Local/scoop/apps/agy/current/agy.exe"));
        // npm in user profile
        candidates.push(h.join("AppData/Roaming/npm/agy.exe"));
        candidates.push(h.join("AppData/Roaming/npm/agy"));
        candidates.push(h.join("AppData/Local/Programs/agy/bin/agy.exe"));
        candidates.push(h.join("AppData/Local/Programs/agy/agy.exe"));
        candidates.push(h.join("AppData/Local/Programs/antigravity-cli/bin/agy.exe"));
        candidates.push(h.join("AppData/Local/Programs/antigravity-cli/agy.exe"));
    }

    candidates.push(PathBuf::from("/usr/local/bin/agy"));
    candidates.push(PathBuf::from("/usr/bin/agy"));
    candidates.push(PathBuf::from("/opt/antigravity/bin/agy"));
    candidates.push(PathBuf::from("/opt/antigravity/agy"));
    candidates.push(PathBuf::from("./agy"));
    candidates.push(PathBuf::from("./agy.exe"));
    candidates.push(PathBuf::from("./antigravity"));
    candidates.push(PathBuf::from("./antigravity.exe"));

    // CARGO_HOME
    if let Ok(cargo_home) = std::env::var("CARGO_HOME") {
        let ch = Path::new(&cargo_home);
        candidates.push(ch.join("bin/agy.exe"));
        candidates.push(ch.join("bin/agy"));
    }

    // SCOOP
    if let Some(scoop_dir) = crate::targets::env_any(&["SCOOP"]) {
        let sc = Path::new(&scoop_dir);
        push_agy_glob_candidates(&sc.join("apps"), "agy.exe", &mut candidates);
        candidates.push(sc.join("shims/agy.exe"));
        candidates.push(sc.join("apps/antigravity-cli/current/agy.exe"));
        candidates.push(sc.join("apps/agy/current/agy.exe"));
    }

    // Chocolatey
    if let Ok(choco_dir) = std::env::var("ChocolateyInstall") {
        let ch = Path::new(&choco_dir);
        candidates.push(ch.join("bin/agy.exe"));
        candidates.push(ch.join("lib/antigravity-cli/tools/agy.exe"));
        candidates.push(ch.join("lib/agy/tools/agy.exe"));
    }
    if let Some(prog_data) = crate::targets::env_any(&["ProgramData", "PROGRAMDATA"]) {
        let pd = Path::new(&prog_data);
        push_agy_glob_candidates(pd, "agy.exe", &mut candidates);
        candidates.push(pd.join("chocolatey/bin/agy.exe"));
        candidates.push(pd.join("Chocolatey/bin/agy.exe"));
        candidates.push(pd.join("chocolatey/lib/antigravity-cli/tools/agy.exe"));
        candidates.push(pd.join("chocolatey/lib/agy/tools/agy.exe"));
    }
    #[cfg(target_os = "windows")]
    {
        candidates.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\agy.exe"));
        candidates.push(PathBuf::from(r"C:\Chocolatey\bin\agy.exe"));
    }

    // Windows LOCALAPPDATA
    if let Some(local_app_data) =
        crate::targets::env_any(&["LOCALAPPDATA", "LocalAppData"])
    {
        let lad = Path::new(&local_app_data);
        push_agy_root_env(lad, "agy.exe", &mut candidates);
        candidates.push(lad.join("Programs/agy/bin/agy.exe"));
        candidates.push(lad.join("Programs/agy/agy.exe"));
        candidates.push(lad.join("Programs/antigravity-cli/bin/agy.exe"));
        candidates.push(lad.join("Programs/antigravity-cli/agy.exe"));
        candidates.push(lad.join("Programs/Antigravity/bin/agy.exe"));
        candidates.push(lad.join("Programs/Antigravity/agy.exe"));
        candidates.push(lad.join("agy/bin/agy.exe"));
        candidates.push(lad.join("agy/agy.exe"));
        candidates.push(lad.join("antigravity-cli/bin/agy.exe"));
        candidates.push(lad.join("antigravity-cli/agy.exe"));
        candidates.push(lad.join("Antigravity/bin/agy.exe"));
        candidates.push(lad.join("npm/agy.exe"));
        candidates.push(lad.join("npm/agy"));
        candidates.push(lad.join("scoop/shims/agy.exe"));
        candidates.push(lad.join("scoop/apps/antigravity-cli/current/agy.exe"));
        candidates.push(lad.join("scoop/apps/agy/current/agy.exe"));
    }

    // Windows APPDATA (Roaming)
    if let Some(app_data) = crate::targets::env_any(&["APPDATA", "AppData"]) {
        let ad = Path::new(&app_data);
        push_agy_root_env(ad, "agy.exe", &mut candidates);
        candidates.push(ad.join("npm/agy.exe"));
        candidates.push(ad.join("npm/agy"));
        candidates.push(ad.join("npm/node_modules/@google/antigravity-cli/bin/agy.exe"));
        candidates.push(ad.join("npm/node_modules/antigravity-cli/bin/agy.exe"));
        candidates.push(ad.join("agy/bin/agy.exe"));
        candidates.push(ad.join("agy/agy.exe"));
        candidates.push(ad.join("antigravity-cli/bin/agy.exe"));
    }

    // Windows ProgramFiles / ProgramFiles(x86) / ProgramW6432
    let mut pf_dirs = Vec::new();
    if let Some(prog_files) = crate::targets::env_any(&["ProgramFiles", "PROGRAMFILES"]) {
        pf_dirs.push(PathBuf::from(prog_files));
    }
    if let Some(prog_files_x86) =
        crate::targets::env_any(&["ProgramFiles(x86)", "PROGRAMFILES(X86)"])
    {
        pf_dirs.push(PathBuf::from(prog_files_x86));
    }
    if let Ok(prog_w6432) = std::env::var("ProgramW6432") {
        pf_dirs.push(PathBuf::from(prog_w6432));
    }

    for pf in pf_dirs {
        push_agy_root_env(&pf, "agy.exe", &mut candidates);
        candidates.push(pf.join("agy/bin/agy.exe"));
        candidates.push(pf.join("agy/agy.exe"));
        candidates.push(pf.join("antigravity-cli/bin/agy.exe"));
        candidates.push(pf.join("antigravity-cli/agy.exe"));
        candidates.push(pf.join("Antigravity/bin/agy.exe"));
        candidates.push(pf.join("Antigravity/agy.exe"));
        candidates.push(pf.join("nodejs/agy.exe"));
        candidates.push(pf.join("nodejs/agy"));
    }

    // Search PATH with split_paths
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join("agy.exe"));
            candidates.push(dir.join("agy"));
            candidates.push(dir.join("antigravity.exe"));
            candidates.push(dir.join("antigravity"));
        }
    }

    super::select_best_binary(candidates)
}

/// Resolves a user-supplied path to a CLI binary (file, directory, or one of
/// its `bin/` / version subdirectories). Mirrors `resolve_agy_path`.
pub fn resolve_agy_path(raw_path: &str) -> Option<PathBuf> {
    let cleaned = crate::targets::clean_path_input(raw_path);
    if cleaned.is_empty() {
        return None;
    }
    let resolved = crate::targets::expand_user_path(&cleaned);

    if resolved.is_file() {
        return Some(resolved);
    }

    if resolved.is_dir() {
        let names: &[&str] = if cfg!(windows) {
            &["agy.exe", "antigravity.exe"]
        } else {
            &["agy", "antigravity"]
        };
        let mut hits = Vec::new();
        for name in names {
            let direct = resolved.join(name);
            if direct.is_file() {
                hits.push(direct);
            }
            let bin = resolved.join("bin").join(name);
            if bin.is_file() {
                hits.push(bin);
            }
            if let Ok(entries) = fs::read_dir(&resolved) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        let cand = p.join(name);
                        if cand.is_file() {
                            hits.push(cand);
                        }
                        let cand_bin = p.join("bin").join(name);
                        if cand_bin.is_file() {
                            hits.push(cand_bin);
                        }
                    }
                }
            }
        }
        if !hits.is_empty() {
            hits.sort_by(|a, b| {
                let ta = a
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                let tb = b
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                tb.cmp(&ta)
            });
            return hits.into_iter().next();
        }
    }

    None
}
