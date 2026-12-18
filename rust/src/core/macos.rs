//! macOS helpers ported from the reference patcher: make `.app` bundles
//! writable (remove uchg/schg flags), strip quarantine, and ad-hoc re-sign
//! after modifying main.js or a Mach-O binary. No-ops on other platforms.

use std::path::{Path, PathBuf};

/// Walks up from `path` to the nearest `.app` bundle root.
pub fn find_app_bundle(path: &Path) -> Option<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut cur: Option<&Path> = Some(abs.as_path());
    while let Some(p) = cur {
        if p.extension().and_then(|e| e.to_str()) == Some("app") {
            return Some(p.to_path_buf());
        }
        cur = p.parent();
    }
    None
}

#[cfg(target_os = "macos")]
fn run_quiet(cmd: &str, args: &[&str]) {
    let _ = std::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(target_os = "macos")]
fn remove_macos_immutable_flags(path: &Path) {
    let p = path.to_string_lossy().to_string();
    for args in [
        vec!["-R", "nouchg,noschg", p.as_str()],
        vec!["-R", "nouchg", p.as_str()],
        vec!["nouchg", p.as_str()],
    ] {
        let status = std::process::Command::new("/usr/bin/chflags")
            .args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if matches!(status, Ok(s) if s.success()) {
            break;
        }
    }
}

#[cfg(target_os = "macos")]
pub fn remove_macos_quarantine(path: &Path) {
    let p = path.to_string_lossy().to_string();
    run_quiet("/usr/bin/xattr", &["-dr", "com.apple.quarantine", &p]);
}

/// Prepares a path inside a `.app` bundle for writing.
pub fn ensure_macos_writable(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        remove_macos_immutable_flags(path);
        if let Some(app) = find_app_bundle(path) {
            if app != path {
                remove_macos_immutable_flags(&app);
                remove_macos_quarantine(&app);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

/// Ad-hoc re-signs the nearest `.app` bundle after modifying `main.js`.
pub fn resign_macos_bundle(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        if let Some(app) = find_app_bundle(path) {
            let p = app.to_string_lossy().to_string();
            run_quiet("/usr/bin/codesign", &["--force", "--deep", "--sign", "-", &p]);
            remove_macos_quarantine(&app);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

/// Ad-hoc re-signs a Mach-O binary after modifying it in place.
pub fn resign_macos_binary(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let p = real.to_string_lossy().to_string();
        run_quiet("/usr/bin/codesign", &["--force", "--sign", "-", &p]);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}
