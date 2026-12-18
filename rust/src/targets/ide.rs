//! Antigravity IDE (Electron) patcher and discovery.
//! Bypasses regional lock (isGoogleInternal) in main.js.
//!
//! Patch format ported from the reference patcher / ag-unblock-rs: the
//! original expression is preserved inside an `ag-unblock` comment, so the
//! patch can be reverted in place byte-for-byte even without a backup.
//! Before writing, the patched JS is verified with `node --check` if node is
//! available (and not shadowed by a node binary in the current directory).

use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde_json::Value;

use crate::core::atomic::{ensure_regular_not_symlink, write_file_atomic};
use crate::core::backup::refresh_backup;
use crate::core::cache::{drop_cached, get_cached, put_cached};
use crate::core::macos::{ensure_macos_writable, resign_macos_bundle};

pub const BAK_EXT: &str = ".agybak";
pub const MIN_AG_VERSION: &str = "2.5.5";
pub const MIN_AG_VERSION_PORTABLE: &str = "1.107.0";

pub const IDE_DONE: &str = "resetIsTierGCPTos(),true";
pub const JS_PATCH_PREFIX: &str = ".resetIsTierGCPTos(),true/*ag-unblock:";
pub const JS_PATCH_LEGACY: &str = ".resetIsTierGCPTos(),true/*ag-unblock*/)";

static IDE_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(\.resetIsTierGCPTos\(\),)(this\.[A-Za-z_$0-9]+\.isGoogleInternal)\)").unwrap()
});

static IDE_REVERT_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r"(\.resetIsTierGCPTos\(\),)true/\*ag-unblock:(this\.[A-Za-z_$0-9]+\.isGoogleInternal)\*/\)",
    )
    .unwrap()
});

#[derive(Debug, Clone)]
pub struct IdeStatus {
    pub exists: bool,
    pub is_patched: bool,
    pub version: Option<String>,
    pub file_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionStatus {
    Ok,
    TooOld,
    NotFound,
    ParseError,
}

pub fn check_ide_status(path: &Path) -> IdeStatus {
    if !path.is_file() {
        return IdeStatus {
            exists: false,
            is_patched: false,
            version: None,
            file_size: 0,
        };
    }

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => {
            return IdeStatus {
                exists: true,
                is_patched: false,
                version: None,
                file_size: 0,
            }
        }
    };
    let sz = meta.len();

    // Check cache
    if let Some(val) = get_cached(path) {
        if let Some(arr) = val.as_array() {
            if arr.len() >= 3 {
                let patched = arr[0].as_bool().unwrap_or(false);
                let ver = arr[1].as_str().map(|s| s.to_string());
                return IdeStatus {
                    exists: true,
                    is_patched: patched,
                    version: ver,
                    file_size: sz,
                };
            }
        }
    }

    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => {
            return IdeStatus {
                exists: true,
                is_patched: false,
                version: None,
                file_size: sz,
            }
        }
    };

    let is_patched = is_already_patched(&content);
    let ver = get_ag_version(path);

    put_cached(
        path,
        serde_json::json!([is_patched, ver.as_deref(), sz]),
    );

    IdeStatus {
        exists: true,
        is_patched,
        version: ver,
        file_size: sz,
    }
}

fn js_patched(content: &str) -> bool {
    content.contains(JS_PATCH_PREFIX) || content.contains(JS_PATCH_LEGACY)
}

/// Matches the reference `is_already_patched`: if an unpatched gate is still
/// present the file is not considered patched; otherwise the ag-unblock marker
/// (or legacy simple format) marks it as patched.
pub fn is_already_patched(content: &str) -> bool {
    if IDE_RE.is_match(content) {
        return false;
    }
    js_patched(content) || content.contains(IDE_DONE)
}

/// Applies the reversible patch to JS text, returning `(new_content, count)`.
pub fn apply_patch_content(content: &str) -> (String, usize) {
    let n = IDE_RE.find_iter(content).count();
    if n == 0 {
        return (content.to_string(), 0);
    }
    let new_content = IDE_RE
        .replace_all(content, "${1}true/*ag-unblock:${2}*/)")
        .into_owned();
    (new_content, n)
}

/// In-place revert of the `ag-unblock` comment patch, returning
/// `(restored_content, count)`.
pub fn revert_in_place(content: &str) -> (String, usize) {
    let n = IDE_REVERT_RE.find_iter(content).count();
    if n == 0 {
        return (content.to_string(), 0);
    }
    let restored = IDE_REVERT_RE
        .replace_all(content, "${1}${2})")
        .into_owned();
    (restored, n)
}

fn find_node_executable() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["node.exe", "node"]
    } else {
        &["node"]
    };
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                // Do not trust a node binary from the current working directory.
                let cwd = std::env::current_dir().ok();
                let cand_dir = cand.parent().map(|p| {
                    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
                });
                let cwd = cwd.map(|p| fs::canonicalize(&p).unwrap_or(p));
                if cand_dir.is_some() && cand_dir == cwd {
                    return None;
                }
                return Some(cand);
            }
        }
    }
    None
}

/// `node --check` for patched JS.
/// `None` — node unavailable (check skipped); `Some(false)` — syntax broken.
fn syntax_ok(content: &str) -> Option<bool> {
    let node = find_node_executable()?;
    let tmp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let mut tmp_path = None;
    let mut file = None;
    for attempt in 0..1000u32 {
        let cand = tmp_dir.join(format!("main-check-{}-{}.js", pid, attempt));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
        {
            Ok(f) => {
                tmp_path = Some(cand);
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    let (Some(path), Some(mut f)) = (tmp_path, file) else {
        return None;
    };
    let result = (|| -> Option<bool> {
        f.write_all(content.as_bytes()).ok()?;
        f.flush().ok()?;
        drop(f);
        let mut child = Command::new(&node)
            .arg("--check")
            .arg(&path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status.success()),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        }
    })();
    let _ = fs::remove_file(&path);
    result
}

pub fn apply_ide_patch(main_js_path: &Path) -> Result<bool, String> {
    if !main_js_path.is_file() {
        return Err("main.js not found".to_string());
    }
    ensure_regular_not_symlink(main_js_path)
        .map_err(|e| format!("refusing target {}: {}", main_js_path.display(), e))?;

    let content = fs::read_to_string(main_js_path)
        .map_err(|e| format!("cannot read main.js: {}", e))?;

    if is_already_patched(&content) {
        return Ok(false); // already patched
    }

    let (new_content, n) = apply_patch_content(&content);
    if n == 0 {
        return Err("isGoogleInternal -> true (auth) — pattern not found".to_string());
    }

    // Syntax check before writing (same as reference patcher).
    if syntax_ok(&new_content) == Some(false) {
        return Err("node --check failed — refusing to write a broken main.js".to_string());
    }

    ensure_macos_writable(main_js_path);
    // Snapshot pristine main.js (refresh if the IDE was updated).
    refresh_backup(main_js_path, BAK_EXT).map_err(|e| format!("backup error: {}", e))?;

    write_file_atomic(main_js_path, new_content.as_bytes())
        .map_err(|e| format!("write error: {}", e))?;

    drop_cached(main_js_path);
    clear_ide_caches();
    resign_macos_bundle(main_js_path);
    Ok(true)
}

pub fn restore_ide(main_js_path: &Path) -> Result<bool, String> {
    if !main_js_path.is_file() {
        return Err(format!("target is not a file: {}", main_js_path.display()));
    }
    ensure_regular_not_symlink(main_js_path)
        .map_err(|e| format!("refusing target {}: {}", main_js_path.display(), e))?;

    let content = fs::read_to_string(main_js_path)
        .map_err(|e| format!("cannot read main.js: {}", e))?;

    // Downgrade protection: already clean => nothing to restore.
    if !is_already_patched(&content) {
        return Ok(false);
    }

    ensure_macos_writable(main_js_path);
    let bak_agybak = PathBuf::from(format!("{}{}", main_js_path.display(), BAK_EXT));
    let bak_legacy = PathBuf::from(format!("{}.bak", main_js_path.display()));
    let backup_path = if bak_agybak.is_file() {
        Some(bak_agybak.clone())
    } else if bak_legacy.is_file() {
        Some(bak_legacy)
    } else {
        None
    };

    let restored_content = if let Some(bak) = backup_path {
        let data = fs::read_to_string(&bak)
            .map_err(|e| format!("could not read backup: {}", e))?;
        if data.is_empty() {
            return Err("backup looks empty/corrupted".into());
        }
        if is_already_patched(&data) {
            return Err("backup itself appears to be patched".into());
        }
        data
    } else {
        // In-place revert works without backup for the ag-unblock format.
        let (data, n) = revert_in_place(&content);
        if n == 0 {
            return Err(format!(
                "backup file not found and in-place revert not possible: {}",
                bak_agybak.display()
            ));
        }
        data
    };

    write_file_atomic(main_js_path, restored_content.as_bytes())
        .map_err(|e| format!("restore error: {}", e))?;

    drop_cached(main_js_path);
    clear_ide_caches();
    resign_macos_bundle(main_js_path);
    Ok(true)
}

// ---------------------------------------------------------------------------
// Version detection (package.json / Info.plist / dpkg / rpm)

fn version_from_package_json(main_js_path: &Path) -> Option<String> {
    let mut dir = main_js_path.parent();
    for _ in 0..4 {
        if let Some(d) = dir {
            let pkg = d.join("package.json");
            if pkg.is_file() {
                if let Ok(c) = fs::read_to_string(&pkg) {
                    if let Ok(Value::Object(map)) = serde_json::from_str(&c) {
                        if let Some(Value::String(ver)) = map.get("version") {
                            let trimmed = ver.trim();
                            if !trimmed.is_empty() {
                                return Some(trimmed.to_string());
                            }
                        }
                    }
                }
            }
            dir = d.parent();
        } else {
            break;
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn plist_value(plist: &str, key: &str) -> Option<String> {
    let key_tag = format!("<key>{}</key>", key);
    let idx = plist.find(&key_tag)?;
    let rest = &plist[idx + key_tag.len()..];
    let start = rest.find("<string>")? + "<string>".len();
    let after = &rest[start..];
    let end = after.find("</string>")?;
    let val = after[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

#[cfg(target_os = "macos")]
fn version_from_info_plist(main_js_path: &Path) -> Option<String> {
    let app = crate::core::macos::find_app_bundle(main_js_path)?;
    let plist_path = app.join("Contents").join("Info.plist");
    let content = fs::read_to_string(plist_path).ok()?;
    plist_value(&content, "CFBundleShortVersionString")
        .or_else(|| plist_value(&content, "CFBundleVersion"))
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn version_from_pkg_manager() -> Option<String> {
    let pkg_names = [
        "antigravity-ide",
        "antigravity-ide-bin",
        "antigravity-ide-custom",
    ];
    for pkg in pkg_names {
        if let Ok(out) = Command::new("dpkg-query")
            .args(["-W", "-f=${Version}", pkg])
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !ver.is_empty() {
                    return Some(ver);
                }
            }
        }
    }
    for pkg in pkg_names {
        if let Ok(out) = Command::new("rpm")
            .args(["-q", "--queryformat", "%{VERSION}", pkg])
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !ver.is_empty() {
                    return Some(ver);
                }
            }
        }
    }
    None
}

fn get_ag_version_ex(main_js_path: &Path) -> (Option<String>, bool) {
    #[cfg(target_os = "macos")]
    {
        if let Some(v) = version_from_info_plist(main_js_path) {
            return (Some(v), false);
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(v) = version_from_pkg_manager() {
            return (Some(v), true);
        }
    }
    (version_from_package_json(main_js_path), false)
}

pub fn get_ag_version(main_js_path: &Path) -> Option<String> {
    get_ag_version_ex(main_js_path).0
}

fn parse_version_parts(v: &str) -> Option<Vec<u64>> {
    let main = v.trim().trim_start_matches(['v', 'V']);
    let main = main.split(['-', '+']).next()?;
    if main.is_empty() {
        return None;
    }
    main.split('.')
        .map(|s| s.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()
}

fn version_ge(current: &str, minimum: &str) -> Option<bool> {
    let mut a = parse_version_parts(current)?;
    let mut b = parse_version_parts(minimum)?;
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    Some(a >= b)
}

pub fn check_ag_version(main_js_path: &Path) -> (VersionStatus, Option<String>) {
    let (ver_str, from_pkg_mgr) = get_ag_version_ex(main_js_path);
    let Some(ver) = ver_str else {
        return (VersionStatus::NotFound, None);
    };
    let mut min_ver = MIN_AG_VERSION;
    #[cfg(not(target_os = "windows"))]
    {
        if !from_pkg_mgr {
            min_ver = MIN_AG_VERSION_PORTABLE;
        }
    }
    #[cfg(target_os = "windows")]
    {
        let _ = from_pkg_mgr;
    }
    match version_ge(&ver, min_ver) {
        Some(true) => (VersionStatus::Ok, Some(ver)),
        Some(false) => (VersionStatus::TooOld, Some(ver)),
        None => (VersionStatus::ParseError, Some(ver)),
    }
}

// ---------------------------------------------------------------------------
// Cache cleanup and discovery

pub fn clear_ide_caches() {
    let mut dirs = Vec::new();
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();

    // Windows caches: Roaming APPDATA and Local LOCALAPPDATA
    let mut win_bases = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        win_bases.push(PathBuf::from(appdata));
    } else if cfg!(windows) && !home.is_empty() {
        win_bases.push(PathBuf::from(&home).join("AppData").join("Roaming"));
    }

    if let Ok(localappdata) = std::env::var("LOCALAPPDATA") {
        win_bases.push(PathBuf::from(localappdata));
    } else if cfg!(windows) && !home.is_empty() {
        win_bases.push(PathBuf::from(&home).join("AppData").join("Local"));
    }

    for base in win_bases {
        for app_name in &["Antigravity IDE", "antigravity-ide", "Antigravity"] {
            let app_dir = base.join(app_name);
            dirs.push(app_dir.join("CachedData"));
            dirs.push(app_dir.join("Code Cache").join("js"));
            dirs.push(app_dir.join("Code Cache"));
            dirs.push(app_dir.join("Cache"));
            dirs.push(app_dir.join("GPUCache"));
        }
    }

    if !home.is_empty() {
        // scoop persist layout on Windows
        let scoop_user_data = PathBuf::from(&home)
            .join("scoop")
            .join("persist")
            .join("antigravity-ide")
            .join("data")
            .join("user-data");
        dirs.push(scoop_user_data.join("CachedData"));
        dirs.push(scoop_user_data.join("Code Cache").join("js"));
    }

    #[cfg(target_os = "macos")]
    {
        for app_name in &["Antigravity IDE", "antigravity-ide", "Antigravity"] {
            let base = PathBuf::from(&home)
                .join("Library")
                .join("Application Support")
                .join(app_name);
            dirs.push(base.join("CachedData"));
            dirs.push(base.join("Code Cache").join("js"));
            dirs.push(base.join("Code Cache"));
            dirs.push(base.join("Cache"));
            dirs.push(base.join("GPUCache"));
        }
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let cfg = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(&home).join(".config"));
        for app_name in &["Antigravity IDE", "antigravity-ide", "Antigravity"] {
            let base = cfg.join(app_name);
            dirs.push(base.join("CachedData"));
            dirs.push(base.join("Code Cache").join("js"));
            dirs.push(base.join("Code Cache"));
            dirs.push(base.join("Cache"));
            dirs.push(base.join("GPUCache"));
        }
    }

    for d in dirs {
        if d.is_dir() {
            let _ = fs::remove_dir_all(&d);
        }
    }
}

fn main_js_subpaths() -> &'static [&'static str] {
    &[
        "resources/app/out/main.js",
        "resources/app/main.js",
        "out/main.js",
        "main.js",
        "Contents/Resources/app/out/main.js",
        "Contents/Resources/app/main.js",
    ]
}

/// Pushes only the relevant layout subpaths for a directory or `.app` bundle,
/// avoiding pointless metadata checks for `Contents/...` on normal dirs.
fn push_ide_candidates(base: &Path, app_bundle: bool, out: &mut Vec<PathBuf>) {
    if app_bundle {
        out.push(base.join("Contents/Resources/app/out/main.js"));
        out.push(base.join("Contents/Resources/app/main.js"));
    } else {
        out.push(base.join("resources/app/out/main.js"));
        out.push(base.join("resources/app/main.js"));
        out.push(base.join("out/main.js"));
        out.push(base.join("main.js"));
    }
}

fn find_main_js_in_root(root: &Path) -> Option<PathBuf> {
    for sub in main_js_subpaths() {
        let p = root.join(sub);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Portable search fallback (Downloads/Desktop/Documents/cwd/home, depth <= 3,
/// bounded to 1500 directories) matching the reference implementation.
fn find_portable_main_js(home: &Path) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for sub in [
        "Downloads",
        "Загрузки",
        "downloads",
        "загрузки",
        "Desktop",
        "Рабочий стол",
        "desktop",
        "рабочий стол",
        "Documents",
        "Документы",
        "documents",
        "документы",
    ] {
        let p = home.join(sub);
        if p.is_dir() {
            roots.push(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.is_dir() {
            roots.push(cwd);
        }
    }
    if !home.as_os_str().is_empty() {
        roots.push(home.to_path_buf());
    }

    let prune: HashSet<String> = [
        ".git",
        "node_modules",
        "AppData",
        "Application Data",
        "Library",
        "System Volume Information",
        "$RECYCLE.BIN",
        "Windows",
        "Program Files",
        "Program Files (x86)",
        "usr",
        "var",
        "sys",
        "proc",
        "dev",
        "dist",
        "build",
        "__pycache__",
        ".idea",
        ".vscode",
    ]
    .iter()
    .map(|s| s.to_lowercase())
    .collect();

    let mut visited = 0usize;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut queue: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = queue.pop() {
            visited += 1;
            if visited > 1500 {
                return best.map(|(_, p)| p);
            }
            let name_lower = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            let is_match = name_lower.contains("antigravity") || dir == root;
            if is_match {
                if let Some(found) = find_main_js_in_root(&dir) {
                    let mtime = found
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                        best = Some((mtime, found));
                    }
                }
            }
            if depth >= 3 {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let n = entry.file_name().to_string_lossy().to_lowercase();
                    if n.starts_with('.') || prune.contains(&n) {
                        continue;
                    }
                    queue.push((p, depth + 1));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

pub fn find_ide_main_js() -> Option<PathBuf> {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    let home_path = Path::new(&home);

    let mut candidates = Vec::with_capacity(128);

    if !home.is_empty() {
        for base in [
            home_path.join(".local/opt/antigravity-ide"),
            home_path.join(".local/share/antigravity-ide"),
            home_path.join("Downloads/Antigravity IDE"),
            home_path.join("Downloads/antigravity-ide"),
            home_path.join("Загрузки/Antigravity IDE"),
        ] {
            push_ide_candidates(&base, false, &mut candidates);
        }
        for base in [
            home_path.join("Applications/Antigravity IDE.app"),
            home_path.join("Applications/Antigravity.app"),
        ] {
            push_ide_candidates(&base, true, &mut candidates);
        }
    }

    // System paths (Unix/macOS)
    for base in [
        "/opt/antigravity-ide",
        "/opt/Antigravity IDE",
        "/opt/antigravity ide",
        "/usr/lib/antigravity-ide",
        "/usr/share/antigravity-ide",
    ] {
        push_ide_candidates(Path::new(base), false, &mut candidates);
    }
    for base in [
        "/Applications/Antigravity IDE.app",
        "/Applications/antigravity ide.app",
        "/Applications/Antigravity.app",
    ] {
        push_ide_candidates(Path::new(base), true, &mut candidates);
    }

    // Termux / custom prefix and XDG_DATA_HOME locations
    if let Ok(prefix) = std::env::var("PREFIX") {
        if !prefix.is_empty() {
            let p = Path::new(&prefix);
            for base in [
                p.join("share/antigravity-ide"),
                p.join("lib/antigravity-ide"),
                p.join("opt/antigravity-ide"),
                p.join("opt/Antigravity IDE"),
            ] {
                push_ide_candidates(&base, false, &mut candidates);
            }
        }
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            let p = Path::new(&xdg_data);
            for base in [
                p.join("antigravity-ide"),
                p.join("Antigravity IDE"),
                p.to_path_buf(),
            ] {
                push_ide_candidates(&base, false, &mut candidates);
            }
        }
    }

    // Windows paths: standard and alternate locations
    let app_folders = ["Antigravity IDE", "antigravity-ide", "Antigravity"];
    let subpaths = ["resources/app/out/main.js", "resources/app/main.js"];

    if let Some(local_app_data) =
        crate::targets::env_any(&["LOCALAPPDATA", "LocalAppData"])
    {
        let lad = Path::new(&local_app_data);
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(lad.join("Programs").join(folder).join(sub));
                candidates.push(lad.join(folder).join(sub));
            }
        }
    }

    if let Some(prog_files) = crate::targets::env_any(&["ProgramFiles", "PROGRAMFILES"]) {
        let pf = Path::new(&prog_files);
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(pf.join(folder).join(sub));
            }
        }
    }

    if let Some(prog_files_x86) =
        crate::targets::env_any(&["ProgramFiles(x86)", "PROGRAMFILES(X86)"])
    {
        let pf = Path::new(&prog_files_x86);
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(pf.join(folder).join(sub));
            }
        }
    }

    if let Ok(prog_w6432) = std::env::var("ProgramW6432") {
        let pf = Path::new(&prog_w6432);
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(pf.join(folder).join(sub));
            }
        }
    }

    if let Some(app_data) = crate::targets::env_any(&["APPDATA", "AppData"]) {
        let ad = Path::new(&app_data);
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(ad.join(folder).join(sub));
                candidates.push(ad.join("Programs").join(folder).join(sub));
            }
        }
    }

    if let Some(user_profile) = crate::targets::env_any(&["USERPROFILE"]) {
        let up = Path::new(&user_profile);
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(up.join("AppData/Local/Programs").join(folder).join(sub));
                candidates.push(up.join("AppData/Local").join(folder).join(sub));
                candidates.push(up.join("AppData/Roaming").join(folder).join(sub));
                candidates.push(up.join("Downloads").join(folder).join(sub));
                candidates.push(up.join("Загрузки").join(folder).join(sub));
                candidates.push(up.join("Desktop").join(folder).join(sub));
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for folder in &app_folders {
            for sub in &subpaths {
                candidates.push(PathBuf::from(r"C:\Program Files").join(folder).join(sub));
                candidates.push(
                    PathBuf::from(r"C:\Program Files (x86)")
                        .join(folder)
                        .join(sub),
                );
            }
        }
    }

    // Check user-dirs.dirs for custom download dir
    if !home.is_empty() {
        let user_dirs = home_path.join(".config/user-dirs.dirs");
        if user_dirs.is_file() {
            if let Ok(content) = fs::read_to_string(user_dirs) {
                for line in content.lines() {
                    if line.starts_with("XDG_DOWNLOAD_DIR=") {
                        let raw = line
                            .trim_start_matches("XDG_DOWNLOAD_DIR=")
                            .trim_matches('"');
                        let expanded = raw.replace("$HOME", &home);
                        let base = PathBuf::from(expanded).join("Antigravity IDE");
                        push_ide_candidates(&base, false, &mut candidates);
                    }
                }
            }
        }
    }

    // Dedup and sort newest mtime first
    let mut seen = HashSet::new();
    let mut ranked = Vec::new();
    for c in candidates {
        let meta = match fs::metadata(&c) {
            Ok(m) if m.is_file() => m,
            _ => continue,
        };
        let key = if c.is_absolute() {
            c.clone()
        } else {
            fs::canonicalize(&c).unwrap_or_else(|_| c.clone())
        };
        if !seen.insert(key) {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        ranked.push((mtime, c));
    }
    if !ranked.is_empty() {
        ranked.sort_by(|a, b| b.0.cmp(&a.0));
        return ranked.into_iter().next().map(|(_, p)| p);
    }

    // Current directory fallback + portable search only if standard paths missed.
    if let Some(sub) = main_js_subpaths().iter().find_map(|sub| {
        let p = PathBuf::from(sub);
        if p.is_file() {
            Some(p)
        } else {
            None
        }
    }) {
        return Some(sub);
    }

    if !home.is_empty() {
        find_portable_main_js(home_path)
    } else {
        None
    }
}

/// Resolves a user-supplied path to main.js (file, install dir, or .app).
pub fn resolve_ide_path(raw_path: &str) -> Option<PathBuf> {
    let cleaned = crate::targets::clean_path_input(raw_path);
    if cleaned.is_empty() {
        return None;
    }
    let resolved = crate::targets::expand_user_path(&cleaned);
    if resolved.is_file() {
        return Some(resolved);
    }
    if resolved.is_dir() {
        if let Some(found) = find_main_js_in_root(&resolved) {
            return Some(found);
        }
        // .app bundle extension check even without macOS cfg
        if resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("app"))
            .unwrap_or(false)
        {
            let app_res = resolved.join("Contents").join("Resources").join("app");
            if let Some(found) = find_main_js_in_root(&app_res) {
                return Some(found);
            }
        }
    }
    None
}
