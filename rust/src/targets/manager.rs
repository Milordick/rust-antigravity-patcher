//! Antigravity 2.0 (language_server) binary patcher and discovery.
//!
//! Patch gate (ported from the reference Python patcher / ag-unblock-rs):
//! replace every 10-byte protobuf literal `ineligible` with `inexigible`.
//! Works on any architecture (x86-64 / ARM64) and preserves file size.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::core::atomic::ensure_regular_not_symlink;
use crate::core::cache::{drop_cached, get_cached, put_cached};
use crate::core::gate::GateStatus;
use crate::core::literal;
use crate::core::macos::{ensure_macos_writable, resign_macos_binary};

pub const BAK_EXT: &str = ".agybak";
pub const MIN_ANTIGRAVITY_VERSION: &str = "2.15.0";
const CACHE_METHOD: &str = "literal";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionStatus {
    Ok,
    TooOld,
    NotFound,
    ParseError,
}

#[derive(Debug, Clone)]
pub struct ManagerStatus {
    pub exists: bool,
    pub is_patched: bool,
    pub desc: Option<String>,
    pub file_size: u64,
    pub version: Option<String>,
}

pub fn check_manager_status(path: &Path) -> ManagerStatus {
    if !path.is_file() {
        return ManagerStatus {
            exists: false,
            is_patched: false,
            desc: None,
            file_size: 0,
            version: None,
        };
    }

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => {
            return ManagerStatus {
                exists: true,
                is_patched: false,
                desc: None,
                file_size: 0,
                version: None,
            }
        }
    };
    let sz = meta.len();

    // Check cache (only entries produced by the literal-gate scanner).
    if let Some(val) = get_cached(path) {
        if let Some(arr) = val.as_array() {
            if arr.len() >= 3 && arr.get(2).and_then(|v| v.as_str()) == Some(CACHE_METHOD) {
                let state = arr[0].as_str().unwrap_or("");
                let desc = arr[1].as_str().map(|s| s.to_string());
                let version = arr.get(3).and_then(|v| v.as_str()).map(|s| s.to_string());
                return ManagerStatus {
                    exists: true,
                    is_patched: state == "patched",
                    desc,
                    file_size: sz,
                    version,
                };
            }
        }
    }

    let status = literal::get_status(path);
    let desc = if status == GateStatus::Unknown {
        None
    } else {
        Some(literal::GATE_DESC.to_string())
    };
    let version = get_antigravity_version(path);

    let state_str = status.as_str();
    put_cached(
        path,
        serde_json::json!([state_str, desc, CACHE_METHOD, version]),
    );

    ManagerStatus {
        exists: true,
        is_patched: status == GateStatus::Patched,
        desc,
        file_size: sz,
        version,
    }
}

pub fn apply_manager_patch(path: &Path) -> Result<bool, String> {
    if !path.is_file() {
        return Err(format!("manager binary not found: {}", path.display()));
    }
    ensure_regular_not_symlink(path)
        .map_err(|e| format!("refusing target {}: {}", path.display(), e))?;

    ensure_macos_writable(path);
    let changed = literal::apply_literal_patch(path, BAK_EXT)?;
    if changed {
        resign_macos_binary(path);
        drop_cached(path);
    }
    Ok(changed)
}

pub fn restore_manager(path: &Path) -> Result<bool, String> {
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

// ---------------------------------------------------------------------------
// app.asar version detection

pub fn find_asar_relative_to_manager(manager_path: &Path) -> Option<PathBuf> {
    let subpaths = [
        "resources/app.asar",
        "resources/app1.asar",
        "app.asar",
        "app1.asar",
        "Contents/Resources/app.asar",
        "Contents/Resources/app1.asar",
        "Contents/resources/app.asar",
        "Contents/resources/app1.asar",
    ];
    let mut parent = manager_path.parent().map(|p| p.to_path_buf());
    for _ in 0..4 {
        let Some(dir) = parent else { break };
        for sub in &subpaths {
            let p = dir.join(sub);
            if p.is_file() {
                return Some(p);
            }
        }
        parent = dir.parent().map(|p| p.to_path_buf());
    }
    None
}

/// Reads `version` from `package.json` embedded in an Electron `app.asar`.
pub fn read_package_json_from_asar(asar_path: &Path) -> Option<String> {
    let mut f = File::open(asar_path).ok()?;
    let mut header = [0u8; 16];
    f.read_exact(&mut header).ok()?;
    let header_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as u64;
    let json_size = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as u64;
    if json_size == 0 || json_size > 64 * 1024 * 1024 {
        return None;
    }
    let mut json_bytes = vec![0u8; json_size as usize];
    f.read_exact(&mut json_bytes).ok()?;
    let header_val: serde_json::Value = serde_json::from_slice(&json_bytes).ok()?;
    let pkg_entry = header_val.get("files")?.get("package.json")?;
    let offset = pkg_entry
        .get("offset")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| v.as_u64())
        })?;
    let size = pkg_entry.get("size")?.as_u64()?;
    if size > 16 * 1024 * 1024 {
        return None;
    }
    let payload_offset = 8u64.checked_add(header_size)?;
    f.seek(SeekFrom::Start(payload_offset.checked_add(offset)?))
        .ok()?;
    let mut data = vec![0u8; size as usize];
    f.read_exact(&mut data).ok()?;
    let pkg_val: serde_json::Value = serde_json::from_slice(&data).ok()?;
    pkg_val
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

pub fn get_antigravity_version(manager_path: &Path) -> Option<String> {
    let asar = find_asar_relative_to_manager(manager_path)?;
    read_package_json_from_asar(&asar)
}

fn parse_version(v: &str) -> Option<Vec<u64>> {
    let main = v.trim().trim_start_matches(['v', 'V']);
    let main = main.split(['-', '+']).next()?;
    if main.is_empty() {
        return None;
    }
    let parts: Vec<u64> = main
        .split('.')
        .map(|s| s.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some(parts)
}

pub fn version_ge(current: &str, minimum: &str) -> Option<bool> {
    let mut a = parse_version(current)?;
    let mut b = parse_version(minimum)?;
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    Some(a >= b)
}

pub fn check_antigravity_version(asar_path: &Path) -> (VersionStatus, Option<String>) {
    let Some(ver_str) = read_package_json_from_asar(asar_path) else {
        return (VersionStatus::NotFound, None);
    };
    match version_ge(&ver_str, MIN_ANTIGRAVITY_VERSION) {
        Some(true) => (VersionStatus::Ok, Some(ver_str)),
        Some(false) => (VersionStatus::TooOld, Some(ver_str)),
        None => (VersionStatus::ParseError, Some(ver_str)),
    }
}

// ---------------------------------------------------------------------------
// Discovery

fn language_server_name() -> &'static str {
    if cfg!(windows) {
        "language_server.exe"
    } else {
        "language_server"
    }
}

fn add_language_server_files(dir: &Path, candidates: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with("language_server")
                && !name.ends_with(".agybak")
                && !name.ends_with(".bak")
                && p.is_file()
            {
                candidates.push(p);
            }
        }
    }
}

fn push_manager_layout(base: &Path, candidates: &mut Vec<PathBuf>) {
    let exe = language_server_name();
    candidates.push(base.join("resources/bin").join(exe));
    candidates.push(base.join("resources/bin/language_server"));
    candidates.push(base.join("Contents/Resources/bin").join(exe));
    candidates.push(base.join("Contents/resources/bin").join(exe));
    candidates.push(base.join("Contents/Resources/bin/language_server"));
    candidates.push(base.join("Contents/resources/bin/language_server"));
    add_language_server_files(&base.join("resources/bin"), candidates);
    add_language_server_files(&base.join("resources/app/extensions/antigravity/bin"), candidates);
    add_language_server_files(&base.join("extensions/antigravity/bin"), candidates);
    add_language_server_files(&base.join("bin"), candidates);
}

/// Scans `root` and its `*ntigravity*` children for Antigravity layouts:
/// `resources/bin/language_server`, macOS `.app/Contents/Resources/bin/...`,
/// and IDE `resources/app/extensions/antigravity/bin/language_server*`.
fn push_manager_root_candidates(root: &Path, candidates: &mut Vec<PathBuf>) {
    if !root.is_dir() {
        return;
    }
    let direct = root.join("resources/bin").join(language_server_name());
    if direct.is_file() {
        candidates.push(direct);
    }

    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            // Filter by name first: avoids stat() on every unrelated entry in
            // large roots like /usr/share (no lowercase allocation either).
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !crate::targets::contains_ascii_ignore_case(&name_str, "ntigravity") {
                continue;
            }
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let p = entry.path();
            push_manager_layout(&p, candidates);
            // One extra level for layouts like <root>/Antigravity/<sub>/resources/bin.
            if let Ok(children) = fs::read_dir(&p) {
                for child in children.flatten() {
                    if !child.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        continue;
                    }
                    let cs = child.path().join("resources/bin").join(language_server_name());
                    if cs.is_file() {
                        candidates.push(cs);
                    }
                }
            }
        }
    }
}

pub fn find_manager_binary() -> Option<PathBuf> {
    let ide_main = crate::targets::ide::find_ide_main_js();
    find_manager_binary_with_ide(ide_main.as_deref())
}

/// Same as `find_manager_binary`, but reuses an already-discovered IDE
/// `main.js` path (pass `None` when IDE discovery already ran and found none).
pub fn find_manager_binary_with_ide(ide_main_js: Option<&Path>) -> Option<PathBuf> {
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
    let home_path = homes
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));

    let mut candidates = Vec::new();

    // Termux / user-local installations
    if let Ok(prefix) = std::env::var("PREFIX") {
        if !prefix.is_empty() {
            let p = Path::new(&prefix);
            candidates.push(p.join("bin/language_server"));
            push_manager_root_candidates(&p.join("share"), &mut candidates);
            push_manager_root_candidates(&p.join("lib"), &mut candidates);
            push_manager_root_candidates(&p.join("opt"), &mut candidates);
        }
    }
    candidates.push(PathBuf::from("/data/data/com.termux/files/usr/bin/language_server"));

    let explicit = vec![
        home_path.join(".local/opt/antigravity/resources/bin/language_server"),
        home_path.join(".local/opt/antigravity/resources/bin/language_server_linux_arm64"),
        home_path.join(".local/opt/antigravity/resources/bin/language_server_linux_x64"),
        home_path.join(".local/opt/antigravity-ide/resources/app/extensions/antigravity/bin/language_server_linux_x64"),
        home_path.join(".local/opt/antigravity-ide/resources/app/extensions/antigravity/bin/language_server_linux_arm64"),
        home_path.join(".local/opt/antigravity-ide/resources/app/extensions/antigravity/bin/language_server"),
        home_path.join("Downloads/Antigravity IDE/resources/app/extensions/antigravity/bin/language_server_linux_x64"),
        home_path.join("Downloads/Antigravity IDE/resources/app/extensions/antigravity/bin/language_server_linux_arm64"),
        home_path.join("Загрузки/Antigravity IDE/resources/app/extensions/antigravity/bin/language_server_linux_x64"),
        PathBuf::from("/opt/antigravity-ide/resources/app/extensions/antigravity/bin/language_server_linux_x64"),
        PathBuf::from("/opt/antigravity-ide/resources/app/extensions/antigravity/bin/language_server_linux_arm64"),
        PathBuf::from("/opt/antigravity-ide/resources/app/extensions/antigravity/bin/language_server"),
        PathBuf::from("/usr/lib/antigravity-ide/resources/app/extensions/antigravity/bin/language_server_linux_x64"),
        PathBuf::from("/usr/share/antigravity-ide/resources/app/extensions/antigravity/bin/language_server_linux_x64"),
    ];
    candidates.extend(explicit);

    // Reference discovery roots (POSIX + macOS). Include ~/.local/opt for
    // user-local Antigravity installs.
    let mut roots: Vec<PathBuf> = vec![
        PathBuf::from("/opt"),
        PathBuf::from("/usr/share"),
        PathBuf::from("/usr/lib"),
        PathBuf::from("/usr/local/share"),
        PathBuf::from("/usr/local/lib"),
        PathBuf::from("/Applications"),
    ];
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            let p = Path::new(&xdg_data);
            push_manager_root_candidates(p, &mut candidates);
            push_manager_root_candidates(&p.join("opt"), &mut candidates);
        }
    }
    if let Some(prog_data) = crate::targets::env_any(&["ProgramData", "PROGRAMDATA"]) {
        push_manager_root_candidates(Path::new(&prog_data), &mut candidates);
    }
    for h in &homes {
        roots.push(h.join(".local/share"));
        roots.push(h.join(".local/opt"));
        roots.push(h.join("Applications"));
    }
    for root in &roots {
        push_manager_root_candidates(root, &mut candidates);
    }

    // Windows IDE locations: search across LOCALAPPDATA, ProgramFiles, ProgramFiles(x86), ProgramW6432, APPDATA, USERPROFILE
    let app_folders = ["Antigravity IDE", "antigravity-ide", "Antigravity"];
    let mut ide_bases = Vec::new();

    if let Some(local_app_data) =
        crate::targets::env_any(&["LOCALAPPDATA", "LocalAppData"])
    {
        let lad = Path::new(&local_app_data);
        push_manager_root_candidates(lad, &mut candidates);
        push_manager_root_candidates(&lad.join("Programs"), &mut candidates);
        for folder in &app_folders {
            ide_bases.push(lad.join("Programs").join(folder));
            ide_bases.push(lad.join(folder));
        }
    }

    if let Some(prog_files) = crate::targets::env_any(&["ProgramFiles", "PROGRAMFILES"]) {
        let pf = Path::new(&prog_files);
        push_manager_root_candidates(pf, &mut candidates);
        for folder in &app_folders {
            ide_bases.push(pf.join(folder));
        }
    }

    if let Some(prog_files_x86) =
        crate::targets::env_any(&["ProgramFiles(x86)", "PROGRAMFILES(X86)"])
    {
        let pf = Path::new(&prog_files_x86);
        push_manager_root_candidates(pf, &mut candidates);
        for folder in &app_folders {
            ide_bases.push(pf.join(folder));
        }
    }

    if let Ok(prog_w6432) = std::env::var("ProgramW6432") {
        let pf = Path::new(&prog_w6432);
        push_manager_root_candidates(pf, &mut candidates);
        for folder in &app_folders {
            ide_bases.push(pf.join(folder));
        }
    }

    if let Some(app_data) = crate::targets::env_any(&["APPDATA", "AppData"]) {
        let ad = Path::new(&app_data);
        push_manager_root_candidates(ad, &mut candidates);
        push_manager_root_candidates(&ad.join("Programs"), &mut candidates);
        for folder in &app_folders {
            ide_bases.push(ad.join(folder));
            ide_bases.push(ad.join("Programs").join(folder));
        }
    }

    if let Some(user_profile) = crate::targets::env_any(&["USERPROFILE"]) {
        let up = Path::new(&user_profile);
        for folder in &app_folders {
            ide_bases.push(up.join("AppData/Local/Programs").join(folder));
            ide_bases.push(up.join("AppData/Local").join(folder));
            ide_bases.push(up.join("AppData/Roaming").join(folder));
            ide_bases.push(up.join("Downloads").join(folder));
            ide_bases.push(up.join("Загрузки").join(folder));
        }
    }

    if let Some(scoop_dir) = crate::targets::env_any(&["SCOOP"]) {
        push_manager_root_candidates(&Path::new(&scoop_dir).join("apps"), &mut candidates);
    }
    for h in &homes {
        push_manager_root_candidates(&h.join("scoop/apps"), &mut candidates);
    }

    #[cfg(target_os = "windows")]
    {
        for folder in &app_folders {
            ide_bases.push(PathBuf::from(r"C:\Program Files").join(folder));
            ide_bases.push(PathBuf::from(r"C:\Program Files (x86)").join(folder));
        }
    }

    let bin_subpaths = [
        "resources/app/extensions/antigravity/bin",
        "resources/bin",
        "extensions/antigravity/bin",
        "bin",
    ];

    let bin_names = [
        "language_server_windows_x64.exe",
        "language_server_windows_arm64.exe",
        "language_server.exe",
        "language_server_windows_x64",
        "language_server_windows_arm64",
        "language_server_linux_arm64",
        "language_server_linux_x64",
        "language_server",
    ];

    for base in ide_bases {
        push_manager_layout(&base, &mut candidates);
        for sub in &bin_subpaths {
            let bin_dir = base.join(sub);
            for name in &bin_names {
                candidates.push(bin_dir.join(name));
            }
            add_language_server_files(&bin_dir, &mut candidates);
        }
    }

    // Check relative to IDE main.js if found (reuses caller's discovery hint)
    if let Some(main_js) = ide_main_js {
        if let Some(app_dir) = main_js.parent().and_then(|p| p.parent()) {
            let bin_dirs = [
                app_dir.join("extensions/antigravity/bin"),
                app_dir.parent().unwrap_or(app_dir).join("bin"),
                app_dir.join("bin"),
            ];
            for bin_dir in bin_dirs {
                for name in &bin_names {
                    candidates.push(bin_dir.join(name));
                }
                add_language_server_files(&bin_dir, &mut candidates);
            }
        }
    }

    // Search PATH (reference which("language_server") only needs the plain
    // platform name; include the IDE platform variants for PATH symlinks).
    let path_names: &[&str] = if cfg!(windows) {
        &[
            "language_server.exe",
            "language_server_windows_x64.exe",
            "language_server_windows_arm64.exe",
        ]
    } else {
        &[
            "language_server",
            "language_server_linux_arm64",
            "language_server_linux_x64",
        ]
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in path_names {
                candidates.push(dir.join(name));
            }
        }
    }

    super::select_best_binary(candidates)
}

/// Resolves a user-supplied path to the manager binary (file or directory).
pub fn resolve_manager_path(raw_path: &str) -> Option<PathBuf> {
    let cleaned = crate::targets::clean_path_input(raw_path);
    if cleaned.is_empty() {
        return None;
    }
    let resolved = crate::targets::expand_user_path(&cleaned);
    if resolved.is_file() {
        return Some(resolved);
    }
    if resolved.is_dir() {
        let exe = language_server_name();
        let mut checks = vec![
            resolved.join("resources/bin").join(exe),
            resolved.join("resources/bin/language_server"),
            resolved.join("Contents/Resources/bin").join(exe),
            resolved.join("Contents/resources/bin").join(exe),
            resolved.join(exe),
        ];
        let mut extra = Vec::new();
        add_language_server_files(&resolved.join("resources/app/extensions/antigravity/bin"), &mut extra);
        add_language_server_files(&resolved.join("resources/bin"), &mut extra);
        checks.extend(extra);
        for p in checks {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}
