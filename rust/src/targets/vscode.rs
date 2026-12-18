//! VS Code Extension patcher and discovery.
//! 1. Patches `extension.js` to skip binary re-downloads and keep the channel
//!    locked. Supports both the legacy unminified extension and the modern
//!    minified bundle (1.13.0+), resolving minified identifiers dynamically.
//! 2. Patches the standalone `~/.gemini/bin/antigravity` binary via the
//!    literal gate.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use regex::Regex;

use crate::core::atomic::{ensure_regular_not_symlink, write_file_atomic};
use crate::core::backup::{refresh_backup, restore_backup};
use crate::core::cache::{drop_cached, get_cached, put_cached};

pub const BAK_EXT: &str = ".vscodebak";

pub const PART1_ANCHOR: &str =
    "outputChannel.appendLine('[INSTALL] Checking Antigravity releases...');";

pub const PART1_INJECT: &str = concat!(
    "{const __primary=options.targetPathOverride||getInstalledTargetPath();",
    "const __candidates=[__primary,",
    "(0,path_1.join)((0,path_1.dirname)(__primary),'antigravity'+((0,path_1.extname)(__primary)||''))];",
    "for(const __p of __candidates){if(__p&&await pathExists(__p)){",
    "outputChannel.appendLine('[INSTALL] Existing binary found at '+__p+'. ",
    "Skipping version check and re-download.');return __p;}}}"
);

pub const PART2_REPLACEMENT: &str = "const isChannelChanged = false;";
pub const MODERN_CHANNEL_LOG: &str = "Release channel change detected";
pub const MODERN_MARKER: &str = "__AG_SKIP_REDOWNLOAD__";

static PART1_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r#"(outputChannel\s*\.\s*appendLine\s*\(\s*(?:'\[INSTALL\]\s*Checking Antigravity releases[^']*'|"\[INSTALL\]\s*Checking Antigravity releases[^"]*")\s*\)\s*;?)"#,
    )
    .unwrap()
});

static PART2_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r#"const\s+isChannelChanged\s*=\s*manifestFetched\s*&&\s*lastInstalledUrl\s*!==\s*releaseBaseUrl\s*;"#,
    )
    .unwrap()
});

static PART2_DONE_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r#"const\s+isChannelChanged\s*=\s*false\s*;"#).unwrap()
});

static MODERN_ANCHOR_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r#"([A-Za-z_$][A-Za-z0-9_$]*)\s*\.\s*appendLine\s*\(\s*(?:'\[INSTALL\]\s*Checking Antigravity releases[^']*'|"\[INSTALL\]\s*Checking Antigravity releases[^"]*")\s*\)\s*;?"#,
    )
    .unwrap()
});

static MODERN_PATHVAR_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r#"let\s+([A-Za-z_$][A-Za-z0-9_$]*)=([A-Za-z_$][A-Za-z0-9_$]*)!=null\?([A-Za-z_$][A-Za-z0-9_$]*):Ac\(\)"#,
    )
    .unwrap()
});

static MODERN_FS_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r#"var\s+([A-Za-z_$][A-Za-z0-9_$]*)=\(typeof require==="function"\?require:function\(\)\{return\{\}\}\)\("fs"\)"#,
    )
    .unwrap()
});

static MODERN_CHANNEL_LET_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"let\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*([^;]{1,100});").unwrap()
});

#[derive(Debug, Clone)]
pub struct VscodeStatus {
    pub exists: bool,
    pub is_patched: bool,
    pub file_size: u64,
}

pub fn check_vscode_status(path: &Path) -> VscodeStatus {
    if !path.is_file() {
        return VscodeStatus {
            exists: false,
            is_patched: false,
            file_size: 0,
        };
    }

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => {
            return VscodeStatus {
                exists: true,
                is_patched: false,
                file_size: 0,
            }
        }
    };
    let sz = meta.len();

    if let Some(val) = get_cached(path) {
        if let Some(arr) = val.as_array() {
            if !arr.is_empty() {
                let patched = arr[0].as_bool().unwrap_or(false);
                return VscodeStatus {
                    exists: true,
                    is_patched: patched,
                    file_size: sz,
                };
            }
        }
    }

    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => {
            return VscodeStatus {
                exists: true,
                is_patched: false,
                file_size: sz,
            }
        }
    };

    let is_patched = is_already_patched(&content);
    put_cached(path, serde_json::json!([is_patched, sz]));

    VscodeStatus {
        exists: true,
        is_patched,
        file_size: sz,
    }
}

/// Returns `(start, end, name, expr)` for the modern
/// `let X=<expr>;X&&(... Release channel change detected ...)` assignment.
fn modern_channel_assignment(content: &str) -> Option<(usize, usize, String, String)> {
    let idx = content.find(MODERN_CHANNEL_LOG)?;
    let prefix = &content[..idx];
    let caps = MODERN_CHANNEL_LET_RE.captures_iter(prefix).last()?;
    let full = caps.get(0)?;
    let name_match = caps.get(1)?;
    let expr_match = caps.get(2)?;
    let name = name_match.as_str().to_string();
    let expr = expr_match.as_str().to_string();
    let after = &content[full.end()..];
    if !after.starts_with(&format!("{}&&(", name)) {
        return None;
    }
    Some((expr_match.start(), expr_match.end(), name, expr))
}

fn modern_injection(log_var: &str, path_var: &str, fs_var: Option<&str>) -> String {
    let fs = match fs_var {
        Some(v) => format!("{}.existsSync", v),
        None => "require(\"fs\").existsSync".to_string(),
    };
    let mut s = String::new();
    s.push_str("{/*");
    s.push_str(MODERN_MARKER);
    s.push_str("*/const __p=");
    s.push_str(path_var);
    s.push_str(";if(__p){try{if(");
    s.push_str(&fs);
    s.push_str("(__p)){");
    s.push_str(log_var);
    s.push_str(".appendLine(\"[INSTALL] Existing binary found at \"+__p+'. Skipping version check and re-download.');");
    s.push_str("return{installPath:__p,fellBackToExisting:!1};}");
    s.push_str("}catch{}}}");
    s
}

pub fn is_already_patched(content: &str) -> bool {
    let part1 = content.contains(PART1_INJECT) || content.contains(MODERN_MARKER);
    let part2 = if content.contains(PART2_REPLACEMENT) {
        true
    } else {
        modern_channel_assignment(content)
            .map(|(_, _, _, expr)| matches!(expr.trim(), "!1" | "false"))
            .unwrap_or(false)
    };
    part1 && part2
}

/// Applies PART 1. Status: "applied" | "already" | "not-found".
pub fn apply_part1(content: &str) -> (String, &'static str) {
    if content.contains(PART1_INJECT) || content.contains(MODERN_MARKER) {
        return (content.to_string(), "already");
    }
    // Legacy unminified format first.
    if let Some(m) = PART1_RE.find(content) {
        let insert_at = m.end();
        let mut out = String::with_capacity(content.len() + PART1_INJECT.len());
        out.push_str(&content[..insert_at]);
        out.push_str(PART1_INJECT);
        out.push_str(&content[insert_at..]);
        return (out, "applied");
    }
    if let Some(idx) = content.find(PART1_ANCHOR) {
        let insert_at = idx + PART1_ANCHOR.len();
        let mut out = String::with_capacity(content.len() + PART1_INJECT.len());
        out.push_str(&content[..insert_at]);
        out.push_str(PART1_INJECT);
        out.push_str(&content[insert_at..]);
        return (out, "applied");
    }
    // Modern minified format: read identifier names from the file itself.
    if let Some(anchors) = MODERN_ANCHOR_RE.captures(content) {
        let log_var = anchors
            .get(1)
            .map(|g| g.as_str().to_string())
            .unwrap_or_default();
        let insert_at = anchors.get(0).map(|g| g.end()).unwrap_or(0);
        let path_var = MODERN_PATHVAR_RE.captures(content).and_then(|pv| {
            let g1 = pv.get(1)?.as_str();
            let g2 = pv.get(2)?.as_str();
            let g3 = pv.get(3)?.as_str();
            if g2 == g3 {
                Some(g1.to_string())
            } else {
                None
            }
        });
        if let Some(path_var) = path_var {
            let fs_var = MODERN_FS_RE
                .captures(content)
                .and_then(|fm| fm.get(1).map(|g| g.as_str().to_string()));
            let injection = modern_injection(&log_var, &path_var, fs_var.as_deref());
            let mut out = String::with_capacity(content.len() + injection.len());
            out.push_str(&content[..insert_at]);
            out.push_str(&injection);
            out.push_str(&content[insert_at..]);
            return (out, "applied");
        }
    }
    (content.to_string(), "not-found")
}

/// Applies PART 2. Status: "applied" | "already" | "not-found".
pub fn apply_part2(content: &str) -> (String, &'static str) {
    let legacy_matches = PART2_RE.find_iter(content).count();
    if PART2_DONE_RE.is_match(content) {
        if legacy_matches > 0 {
            let new_content = PART2_RE
                .replace_all(content, PART2_REPLACEMENT)
                .into_owned();
            return (new_content, "applied");
        }
        return (content.to_string(), "already");
    }
    if legacy_matches > 0 {
        let new_content = PART2_RE
            .replace_all(content, PART2_REPLACEMENT)
            .into_owned();
        return (new_content, "applied");
    }
    // Modern minified format: let <flag>=<expr>; <flag>&&(... channel ...)
    let Some((start, end, _name, expr)) = modern_channel_assignment(content) else {
        return (content.to_string(), "not-found");
    };
    if matches!(expr.trim(), "!1" | "false") {
        return (content.to_string(), "already");
    }
    let mut new_content = String::with_capacity(content.len());
    new_content.push_str(&content[..start]);
    new_content.push_str("!1");
    new_content.push_str(&content[end..]);
    (new_content, "applied")
}

pub fn apply_vscode_patch(path: &Path) -> Result<bool, String> {
    if !path.is_file() {
        return Err(format!("extension.js not found: {}", path.display()));
    }
    ensure_regular_not_symlink(path)
        .map_err(|e| format!("refusing target {}: {}", path.display(), e))?;

    let content = fs::read_to_string(path)
        .map_err(|e| format!("cannot read extension.js: {}", e))?;

    let (after1, s1) = apply_part1(&content);
    let (after2, s2) = apply_part2(&after1);
    if s1 == "not-found" && s2 == "not-found" {
        return Err(
            "Patch patterns not found in extension.js (unsupported extension version?)".into(),
        );
    }

    if after2 == content {
        if is_already_patched(&content) {
            return Ok(false);
        }
        return Err(format!(
            "patch patterns incomplete in extension.js (part1={}, part2={})",
            s1, s2
        ));
    }

    // Snapshot pristine extension.js; refresh if extension updated.
    refresh_backup(path, BAK_EXT).map_err(|e| format!("backup error: {}", e))?;
    write_file_atomic(path, after2.as_bytes())
        .map_err(|e| format!("write error: {}", e))?;

    drop_cached(path);
    Ok(true)
}

pub fn restore_vscode(path: &Path) -> Result<bool, String> {
    let mut restored_any = false;

    if path.is_file() {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("cannot read extension.js: {}", e))?;
        // Downgrade protection: do not overwrite a fresh/updated extension
        // with a stale backup if the current file is already clean.
        if is_already_patched(&content) {
            let restored = restore_backup(path, BAK_EXT)
                .map_err(|e| format!("restore failed: {}", e))?;
            if restored {
                drop_cached(path);
                restored_any = true;
            }
        }
    }

    // Restore the gemini binary patched alongside the extension (if present).
    if let Some(gemini_bin) = find_gemini_antigravity_binary() {
        let bin_bak = format!("{}{}", gemini_bin.display(), crate::targets::agy::BAK_EXT);
        let has_bak = Path::new(&bin_bak).is_file();
        let is_patched = crate::core::literal::get_status(&gemini_bin)
            == crate::core::gate::GateStatus::Patched;
        if has_bak || is_patched {
            if let Ok(true) = crate::targets::agy::restore_agy(&gemini_bin) {
                restored_any = true;
            }
        }
    }

    Ok(restored_any)
}

// ---------------------------------------------------------------------------
// Discovery

pub fn find_extension_js() -> Option<PathBuf> {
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

    let mut roots = Vec::new();

    if let Ok(custom) = std::env::var("VSCODE_EXTENSIONS") {
        if !custom.is_empty() {
            roots.push(PathBuf::from(custom));
        }
    }

    for h in &homes {
        roots.push(h.join(".vscode/extensions"));
        roots.push(h.join(".vscode-insiders/extensions"));
        roots.push(h.join(".vscode-oss/extensions"));
        roots.push(h.join(".vscode-server/extensions"));
        roots.push(h.join(".vscode-server-insiders/extensions"));
        roots.push(h.join(".vscodium/extensions"));
        roots.push(h.join(".cursor/extensions"));
        roots.push(h.join(".windsurf/extensions"));
        // Flatpak VS Code / VSCodium / Insiders
        roots.push(h.join(".var/app/com.visualstudio.code/data/vscode/extensions"));
        roots.push(h.join(".var/app/com.visualstudio.code-insiders/data/vscode-insiders/extensions"));
        roots.push(h.join(".var/app/com.vscodium.codium/data/vscode/extensions"));
    }

    if let Some(appdata) = crate::targets::env_any(&["APPDATA", "AppData"]) {
        let ad = Path::new(&appdata);
        roots.push(ad.join(".vscode/extensions"));
        roots.push(ad.join("Code/extensions"));
        roots.push(ad.join("Code - Insiders/extensions"));
        roots.push(ad.join("VSCodium/extensions"));
    }

    if let Some(lad) = crate::targets::env_any(&["LOCALAPPDATA", "LocalAppData"]) {
        let p = Path::new(&lad);
        roots.push(p.join("Programs/Microsoft VS Code/resources/app/extensions"));
        roots.push(p.join("Programs/Microsoft VS Code Insiders/resources/app/extensions"));
        roots.push(p.join(".vscode/extensions"));
    }

    if let Some(pf) = crate::targets::env_any(&["ProgramFiles", "PROGRAMFILES"]) {
        let p = Path::new(&pf);
        roots.push(p.join("Microsoft VS Code/resources/app/extensions"));
        roots.push(p.join("Microsoft VS Code Insiders/resources/app/extensions"));
    }

    if let Some(pfx86) = crate::targets::env_any(&["ProgramFiles(x86)", "PROGRAMFILES(X86)"]) {
        let p = Path::new(&pfx86);
        roots.push(p.join("Microsoft VS Code/resources/app/extensions"));
    }

    let prefix1 = "google.google-antigravity-";
    let prefix2 = "google.antigravity-";
    let mut best_path = None;
    let mut best_mtime = SystemTime::UNIX_EPOCH;

    for root in &roots {
        let Ok(entries) = fs::read_dir(root) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.starts_with(prefix1) && !name_str.starts_with(prefix2) {
                continue;
            }
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let js_cand = entry.path().join("extension.js");
            let Ok(js_meta) = fs::metadata(&js_cand) else { continue };
            if !js_meta.is_file() {
                continue;
            }
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if mtime >= best_mtime {
                best_mtime = mtime;
                best_path = Some(js_cand);
            }
        }
    }

    best_path
}

/// Resolves a user-supplied path to extension.js (file, extension directory,
/// or extensions root directory). Mirrors `resolve_extension_path`.
pub fn resolve_extension_path(raw_path: &str) -> Option<PathBuf> {
    let cleaned = crate::targets::clean_path_input(raw_path);
    if cleaned.is_empty() {
        return None;
    }
    let resolved = crate::targets::expand_user_path(&cleaned);
    if resolved.is_file() {
        return Some(resolved);
    }
    if resolved.is_dir() {
        let direct = resolved.join("extension.js");
        if direct.is_file() {
            return Some(direct);
        }
        let mut hits = Vec::new();
        if let Ok(entries) = fs::read_dir(&resolved) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("google.google-antigravity-")
                    || name.starts_with("google.antigravity-")
                {
                    let js = entry.path().join("extension.js");
                    if js.is_file() {
                        hits.push(js);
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

pub fn find_gemini_antigravity_binary() -> Option<PathBuf> {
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

    for h in &homes {
        candidates.push(h.join(".gemini/bin/antigravity.exe"));
        candidates.push(h.join(".gemini/bin/antigravity"));
        candidates.push(h.join(".gemini/bin/agy.exe"));
        candidates.push(h.join(".gemini/bin/agy"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/antigravity.exe"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/antigravity"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/agy.exe"));
        candidates.push(h.join(".gemini/antigravity-cli/bin/agy"));
    }

    if let Ok(appdata) = std::env::var("APPDATA") {
        let ad = Path::new(&appdata);
        candidates.push(ad.join(".gemini/bin/antigravity.exe"));
        candidates.push(ad.join(".gemini/bin/antigravity"));
        candidates.push(ad.join(".gemini/bin/agy.exe"));
        candidates.push(ad.join(".gemini/bin/agy"));
        candidates.push(ad.join("antigravity/bin/antigravity.exe"));
        candidates.push(ad.join("antigravity/bin/antigravity"));
        candidates.push(ad.join("agy/bin/agy.exe"));
        candidates.push(ad.join("agy/bin/agy"));
    }

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let lad = Path::new(&local_app_data);
        candidates.push(lad.join(".gemini/bin/antigravity.exe"));
        candidates.push(lad.join(".gemini/bin/antigravity"));
        candidates.push(lad.join("Programs/antigravity/bin/antigravity.exe"));
        candidates.push(lad.join("Programs/antigravity/antigravity.exe"));
        candidates.push(lad.join("Programs/agy/bin/antigravity.exe"));
        candidates.push(lad.join("Programs/agy/bin/agy.exe"));
    }

    let mut pf_dirs = Vec::new();
    if let Ok(prog_files) = std::env::var("ProgramFiles") {
        pf_dirs.push(PathBuf::from(prog_files));
    }
    if let Ok(prog_files_x86) = std::env::var("ProgramFiles(x86)") {
        pf_dirs.push(PathBuf::from(prog_files_x86));
    }
    if let Ok(prog_w6432) = std::env::var("ProgramW6432") {
        pf_dirs.push(PathBuf::from(prog_w6432));
    }

    for pf in pf_dirs {
        candidates.push(pf.join("antigravity/bin/antigravity.exe"));
        candidates.push(pf.join("antigravity/antigravity.exe"));
        candidates.push(pf.join("agy/bin/antigravity.exe"));
        candidates.push(pf.join("agy/bin/agy.exe"));
    }

    // Search PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join("antigravity.exe"));
            candidates.push(dir.join("antigravity"));
            candidates.push(dir.join("agy.exe"));
            candidates.push(dir.join("agy"));
        }
    }

    super::select_best_binary(candidates)
}
