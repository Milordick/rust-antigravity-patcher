//! Classic terminal menu interface (100% feature-compatible with Python CLI).

use std::io::{self, Write};
use std::path::Path;
use crate::core::hash::{file_sha256_cached, file_sha256_if_cached, format_short_hash};
use crate::targets::ide::{
    apply_ide_patch, check_ide_status, resolve_ide_path, restore_ide,
};
use crate::targets::manager::{
    apply_manager_patch, check_manager_status, resolve_manager_path,
    restore_manager,
};
use crate::targets::agy::{
    apply_agy_patch, check_agy_status, resolve_agy_path, restore_agy,
};
use crate::targets::vscode::{
    apply_vscode_patch, check_vscode_status, resolve_extension_path, restore_vscode,
};
use crate::update::CURRENT_VERSION;

// ANSI color codes
pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
pub const DIM: &str = "\x1b[2m";
pub const CYAN: &str = "\x1b[36m";
pub const GREEN: &str = "\x1b[32m";
pub const YELLOW: &str = "\x1b[33m";
pub const RED: &str = "\x1b[31m";
pub const WHITE: &str = "\x1b[37m";

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn print_banner() {
    let (cols, _) = crossterm::terminal::size().unwrap_or((80, 24));
    let ver_label = format!("v{} │", CURRENT_VERSION);
    let ver_label_full = format!("v{} ║", CURRENT_VERSION);
    if cols < 52 {
        println!();
        println!("  {CYAN}┌────────────────────────────────────────┐{RESET}");
        println!("  {CYAN}│{RESET} {BOLD}{WHITE}Agyptch{RESET}                    {CYAN}{ver_label}{RESET}");
        println!("  {CYAN}│{RESET} Region bypass for Antigravity         {CYAN}│{RESET}");
        println!("  {CYAN}├────────────────────────────────────────┤{RESET}");
        println!("  {CYAN}│{RESET} Coshick (Author) • AvenCores (Upstream){CYAN}│{RESET}");
        println!("  {CYAN}└────────────────────────────────────────┘{RESET}");
        println!();
        return;
    }

    println!();
    println!("  {CYAN}╔═══════════════════════════════════════════════╗{RESET}");
    println!("  {CYAN}║{RESET}  {BOLD}{WHITE}Agyptch{RESET}          {CYAN}{ver_label_full}{RESET}");
    println!("  {CYAN}║{RESET}  Region bypass for Antigravity                {CYAN}║{RESET}");
    println!("  {CYAN}║{RESET}  Clean • Ultra-fast • Native binary           {CYAN}║{RESET}");
    println!("  {CYAN}╟───────────────────────────────────────────────╢{RESET}");
    println!("  {CYAN}║{RESET}  Author      Coshick                          {CYAN}║{RESET}");
    println!("  {CYAN}║{RESET}  Upstream    AvenCores                        {CYAN}║{RESET}");
    println!("  {CYAN}║{RESET}  GitLab      gitlab.com/avencores             {CYAN}║{RESET}");
    println!("  {CYAN}║{RESET}  SourceForge open-antigravity-patcher         {CYAN}║{RESET}");
    println!("  {CYAN}╚═══════════════════════════════════════════════╝{RESET}");
    println!();
}

pub fn print_section(title: &str) {
    let (cols, _) = crossterm::terminal::size().unwrap_or((80, 24));
    let line_len = (cols as usize).saturating_sub(title.len() + 6).min(42).max(2);
    println!("  {CYAN}─ {title} {}{RESET}", "─".repeat(line_len));
}

pub fn print_row(num: &str, title: &str, desc: &str, col: &str) {
    let (cols, _) = crossterm::terminal::size().unwrap_or((80, 24));
    if cols < 65 {
        println!("  {col}[{num}]{RESET} {BOLD}{title}{RESET}");
        if !desc.is_empty() {
            println!("      {DIM}{desc}{RESET}");
        }
    } else {
        println!("  {col}[{num}]{RESET}  {BOLD}{title:<28}{RESET}  {DIM}{desc}{RESET}");
    }
}

pub fn print_target_info(
    ide_path: Option<&Path>,
    mgr_path: Option<&Path>,
    agy_path: Option<&Path>,
    vs_path: Option<&Path>,
    vagy_path: Option<&Path>,
) {
    // 1. IDE
    print_section("ANTIGRAVITY IDE");
    println!("      Target:  {}", ide_path.map(|p| p.display().to_string()).unwrap_or_else(|| "Not found".into()));
    if let Some(p) = ide_path {
        let st = check_ide_status(p);
        if st.exists {
            let sha = file_sha256_if_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "not-cached".into());
            println!("      Status:  {GREEN}found{RESET}");
            println!("      Patch:   {}", if st.is_patched { format!("{YELLOW}already patched{RESET}") } else { format!("{GREEN}not patched{RESET}") });
            println!("      Version: {}", st.version.as_deref().unwrap_or("not detected"));
            println!("      Size:    {}", format_bytes(st.file_size));
            println!("      SHA-256: {CYAN}{sha}{RESET}");
        } else {
            println!("      Status:  {RED}not found{RESET}");
        }
    } else {
        println!("      Status:  {RED}not found{RESET}");
    }
    println!();

    // 2. Manager
    print_section("ANTIGRAVITY 2.0");
    println!("      Target:  {}", mgr_path.map(|p| p.display().to_string()).unwrap_or_else(|| "Not found".into()));
    if let Some(p) = mgr_path {
        let st = check_manager_status(p);
        if st.exists {
            let sha = file_sha256_if_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "not-cached".into());
            println!("      Status:  {GREEN}found{RESET}");
            println!("      Patch:   {}", if st.is_patched { format!("{YELLOW}already patched{RESET}") } else { format!("{GREEN}not patched{RESET}") });
            println!("      Version: {}", st.version.as_deref().unwrap_or("not detected"));
            println!("      Size:    {}", format_bytes(st.file_size));
            println!("      SHA-256: {CYAN}{sha}{RESET}");
        } else {
            println!("      Status:  {YELLOW}not found{RESET}");
        }
    } else {
        println!("      Status:  {YELLOW}not found{RESET}");
    }
    println!();

    // 3. CLI
    print_section("ANTIGRAVITY CLI");
    println!("      Target:  {}", agy_path.map(|p| p.display().to_string()).unwrap_or_else(|| "Not found".into()));
    if let Some(p) = agy_path {
        let st = check_agy_status(p);
        if st.exists {
            let sha = file_sha256_if_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "not-cached".into());
            println!("      Status:  {GREEN}found{RESET}");
            println!("      Patch:   {}", if st.is_patched { format!("{YELLOW}already patched{RESET}") } else { format!("{GREEN}not patched{RESET}") });
            println!("      Size:    {}", format_bytes(st.file_size));
            println!("      SHA-256: {CYAN}{sha}{RESET}");
        } else {
            println!("      Status:  {YELLOW}not found{RESET}");
        }
    } else {
        println!("      Status:  {YELLOW}not found{RESET}");
    }
    println!();

    // 4. VS Code
    print_section("ANTIGRAVITY VS CODE EXTENSION");
    println!("      Target:  {}", vs_path.map(|p| p.display().to_string()).unwrap_or_else(|| "Not found".into()));
    if let Some(p) = vs_path {
        let st = check_vscode_status(p);
        if st.exists {
            let sha = file_sha256_if_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "not-cached".into());
            println!("      Status:  {GREEN}found{RESET}");
            println!("      Patch:   {}", if st.is_patched { format!("{YELLOW}already patched{RESET}") } else { format!("{GREEN}not patched{RESET}") });
            println!("      Size:    {}", format_bytes(st.file_size));
            println!("      SHA-256: {CYAN}{sha}{RESET}");
        } else {
            println!("      Status:  {YELLOW}not found{RESET}");
        }
    } else {
        println!("      Status:  {YELLOW}not found{RESET}");
    }
    if let Some(p) = vagy_path {
        let st = check_agy_status(p);
        let sha = file_sha256_if_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "not-cached".into());
        println!("      AGY Bin: {}", p.display());
        println!("      Status:  {}", if st.is_patched { format!("{YELLOW}already patched{RESET}") } else { format!("{GREEN}found{RESET}") });
        println!("      SHA-256: {CYAN}{sha}{RESET}");
    }
    println!();
}

pub fn run_cli() {
    let discovered = crate::targets::discover_all();
    let mut ide_path = discovered.ide;
    let mut mgr_path = discovered.manager;
    let mut agy_path = discovered.agy;
    let mut vs_path = discovered.vscode;
    let mut vagy_path = discovered.vscode_agy;

    loop {
        print!("{esc}[2J{esc}[1;1H", esc = 27 as char);
        print_banner();
        print_target_info(
            ide_path.as_deref(),
            mgr_path.as_deref(),
            agy_path.as_deref(),
            vs_path.as_deref(),
            vagy_path.as_deref(),
        );

        print_section("PATCH");
        print_row("1", "Antigravity IDE patch", "bypass region lock (isGoogleInternal)", GREEN);
        print_row("2", "Antigravity 2.0 patch", "patch language_server binary", GREEN);
        print_row("3", "Antigravity CLI (agy) patch", "unlock agy tool", GREEN);
        print_row("4", "Antigravity VS Code Patch", "patch extension.js + agy binary", GREEN);

        print_section("RESTORE");
        print_row("5", "Antigravity IDE", "from backup", YELLOW);
        print_row("6", "Antigravity 2.0", "from backup", YELLOW);
        print_row("7", "Antigravity CLI", "from backup", YELLOW);
        print_row("8", "Antigravity VS Code extension", "from backup", YELLOW);

        print_section("TOOLS");
        print_row("9", "Check and install update", "auto-update from GitHub", CYAN);
        print_row("10", "Open GitHub repository", "source & updates", CYAN);
        print_row("11", "Select custom path", "override auto-detected target", CYAN);
        print_row("12", "About program", "information & author links", CYAN);

        println!();
        print_row("0", "Exit", "quit the patcher", RED);
        println!("  {DIM}─────────────────────────────────────────────────{RESET}");
        println!("  {DIM}Tip: patches are reversible — use RESTORE any time.{RESET}");
        print!("\n  {CYAN}{BOLD}Select option > {RESET}");
        let _ = io::stdout().flush();

        let mut input = String::new();
        if io::stdin().read_line(&mut input).is_err() {
            break;
        }
        let choice = input.trim();
        if choice == "0" {
            println!("\n  [i] Exiting...");
            break;
        }

        match choice {
            "1" => {
                if let Some(ref p) = ide_path {
                    let before = file_sha256_cached(p);
                    match apply_ide_patch(p) {
                        Ok(true) => {
                            let after = file_sha256_cached(p);
                            println!("\n  {GREEN}[+] Antigravity IDE successfully patched!{RESET}");
                            if let (Some(b), Some(a)) = (before, after) {
                                println!("      SHA-256: {CYAN}{} -> {}{RESET}", format_short_hash(&b), format_short_hash(&a));
                            }
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] Antigravity IDE is already patched.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error patching IDE: {e}{RESET}"),
                    }
                } else {
                    println!("\n  {RED}[!] IDE path not found.{RESET}");
                }
                pause();
            }
            "2" => {
                if let Some(ref p) = mgr_path {
                    let before = file_sha256_cached(p);
                    match apply_manager_patch(p) {
                        Ok(true) => {
                            let after = file_sha256_cached(p);
                            println!("\n  {GREEN}[+] Antigravity 2.0 successfully patched!{RESET}");
                            if let (Some(b), Some(a)) = (before, after) {
                                println!("      SHA-256: {CYAN}{} -> {}{RESET}", format_short_hash(&b), format_short_hash(&a));
                            }
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] Antigravity 2.0 is already patched.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error patching 2.0: {e}{RESET}"),
                    }
                } else {
                    println!("\n  {RED}[!] Antigravity 2.0 path not found.{RESET}");
                }
                pause();
            }
            "3" => {
                if let Some(ref p) = agy_path {
                    let before = file_sha256_cached(p);
                    match apply_agy_patch(p) {
                        Ok(true) => {
                            let after = file_sha256_cached(p);
                            println!("\n  {GREEN}[+] Antigravity CLI successfully patched!{RESET}");
                            if let (Some(b), Some(a)) = (before, after) {
                                println!("      SHA-256: {CYAN}{} -> {}{RESET}", format_short_hash(&b), format_short_hash(&a));
                            }
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] Antigravity CLI is already patched.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error patching CLI: {e}{RESET}"),
                    }
                } else {
                    println!("\n  {RED}[!] Antigravity CLI path not found.{RESET}");
                }
                pause();
            }
            "4" => {
                if let Some(ref p) = vs_path {
                    let before = file_sha256_cached(p);
                    match apply_vscode_patch(p) {
                        Ok(true) => {
                            let after = file_sha256_cached(p);
                            println!("\n  {GREEN}[+] VS Code extension successfully patched!{RESET}");
                            if let (Some(b), Some(a)) = (before, after) {
                                println!("      SHA-256: {CYAN}{} -> {}{RESET}", format_short_hash(&b), format_short_hash(&a));
                            }
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] VS Code extension is already patched.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error patching VS Code extension: {e}{RESET}"),
                    }
                }
                if let Some(ref p) = vagy_path {
                    let before = file_sha256_cached(p);
                    match apply_agy_patch(p) {
                        Ok(true) => {
                            let after = file_sha256_cached(p);
                            println!("  {GREEN}[+] VS Code agy binary successfully patched!{RESET}");
                            if let (Some(b), Some(a)) = (before, after) {
                                println!("      SHA-256: {CYAN}{} -> {}{RESET}", format_short_hash(&b), format_short_hash(&a));
                            }
                        }
                        Ok(false) => println!("  {YELLOW}[*] VS Code agy binary is already patched.{RESET}"),
                        Err(e) => println!("  {RED}[!] Error patching VS Code agy binary: {e}{RESET}"),
                    }
                }
                pause();
            }
            "5" => {
                if let Some(ref p) = ide_path {
                    match restore_ide(p) {
                        Ok(true) => {
                            let cur = file_sha256_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "none".into());
                            println!("\n  {GREEN}[+] IDE restored from backup!{RESET}");
                            println!("      SHA-256: {CYAN}{cur}{RESET}");
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] No backup found for IDE.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error restoring IDE: {e}{RESET}"),
                    }
                }
                pause();
            }
            "6" => {
                if let Some(ref p) = mgr_path {
                    match restore_manager(p) {
                        Ok(true) => {
                            let cur = file_sha256_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "none".into());
                            println!("\n  {GREEN}[+] Antigravity 2.0 restored from backup!{RESET}");
                            println!("      SHA-256: {CYAN}{cur}{RESET}");
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] No backup found for Antigravity 2.0.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error restoring 2.0: {e}{RESET}"),
                    }
                }
                pause();
            }
            "7" => {
                if let Some(ref p) = agy_path {
                    match restore_agy(p) {
                        Ok(true) => {
                            let cur = file_sha256_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "none".into());
                            println!("\n  {GREEN}[+] Antigravity CLI restored from backup!{RESET}");
                            println!("      SHA-256: {CYAN}{cur}{RESET}");
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] No backup found for Antigravity CLI.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error restoring CLI: {e}{RESET}"),
                    }
                }
                pause();
            }
            "8" => {
                if let Some(ref p) = vs_path {
                    match restore_vscode(p) {
                        Ok(true) => {
                            let cur = file_sha256_cached(p).map(|h| format_short_hash(&h)).unwrap_or_else(|| "none".into());
                            println!("\n  {GREEN}[+] VS Code extension restored from backup!{RESET}");
                            println!("      SHA-256: {CYAN}{cur}{RESET}");
                        }
                        Ok(false) => println!("\n  {YELLOW}[*] No backup found for VS Code extension.{RESET}"),
                        Err(e) => println!("\n  {RED}[!] Error restoring VS Code extension: {e}{RESET}"),
                    }
                }
                pause();
            }
            "9" => {
                println!("\n  [*] Checking and downloading latest release from GitHub...");
                match crate::update::perform_self_update(None) {
                    Ok(msg) => println!("  {GREEN}[+] {msg}{RESET}"),
                    Err(e) => println!("  {RED}[!] {e}{RESET}"),
                }
                pause();
            }
            "10" => {
                crate::update::open_in_browser(crate::update::RELEASES_URL);
                println!("\n  {GREEN}[+] Opening releases page in browser...{RESET}");
                pause();
            }
            "11" => {
                println!();
                println!("  {CYAN}Куда указать свой путь?{RESET}");
                print_row("1", "Antigravity IDE", "main.js или папка установки", GREEN);
                print_row("2", "Antigravity 2.0", "language_server или папка", GREEN);
                print_row("3", "Antigravity CLI", "agy или папка", GREEN);
                print_row("4", "VS Code extension", "extension.js или папка расширения", GREEN);
                print_row("5", "VS Code binary", "~/.gemini/bin/antigravity", GREEN);
                print_row("0", "Cancel", "", RED);
                print!("\n  {CYAN}{BOLD}Select target > {RESET}");
                let _ = io::stdout().flush();
                let mut sub = String::new();
                if io::stdin().read_line(&mut sub).is_err() {
                    continue;
                }
                let sub = sub.trim();
                if sub == "0" || sub.is_empty() {
                    pause();
                    continue;
                }
                print!("\n  {CYAN}{BOLD}Path > {RESET}");
                let _ = io::stdout().flush();
                let mut raw = String::new();
                if io::stdin().read_line(&mut raw).is_err() {
                    continue;
                }
                let raw = raw.trim();
                let resolved = match sub {
                    "1" => resolve_ide_path(raw),
                    "2" => resolve_manager_path(raw),
                    "3" | "5" => resolve_agy_path(raw),
                    "4" => resolve_extension_path(raw),
                    _ => None,
                };
                match (sub, resolved) {
                    ("1", Some(p)) => {
                        ide_path = Some(p.clone());
                        println!("  {GREEN}[+] IDE path: {}{RESET}", p.display());
                    }
                    ("2", Some(p)) => {
                        mgr_path = Some(p.clone());
                        println!("  {GREEN}[+] Manager path: {}{RESET}", p.display());
                    }
                    ("3", Some(p)) => {
                        agy_path = Some(p.clone());
                        println!("  {GREEN}[+] CLI path: {}{RESET}", p.display());
                    }
                    ("4", Some(p)) => {
                        vs_path = Some(p.clone());
                        println!("  {GREEN}[+] VS Code extension path: {}{RESET}", p.display());
                    }
                    ("5", Some(p)) => {
                        vagy_path = Some(p.clone());
                        println!("  {GREEN}[+] VS Code binary path: {}{RESET}", p.display());
                    }
                    ("1" | "2" | "3" | "4" | "5", None) => {
                        println!("  {RED}[!] Не удалось разрешить путь: {}{RESET}", raw);
                    }
                    _ => {}
                }
                pause();
            }
            "12" => {
                println!();
                println!("  {CYAN}• Program:     Agyptch{RESET}");
                println!("  {CYAN}• Version:     {CURRENT_VERSION}{RESET}");
                println!("  {CYAN}• Author:      Coshick{RESET}");
                println!("  {CYAN}• GitHub:      https://github.com/Milordick/rust-antigravity-patcher{RESET}");
                println!("  {CYAN}• Upstream:    AvenCores (original Python patcher){RESET}");
                println!("  {CYAN}• GitLab:      https://gitlab.com/avencores/open-antigravity-patcher{RESET}");
                println!("  {CYAN}• SourceForge: https://sourceforge.net/projects/open-antigravity-patcher/{RESET}");
                pause();
            }
            _ => {}
        }
    }
}

fn pause() {
    print!("\n  {DIM}Press Enter to return to menu...{RESET}");
    let _ = io::stdout().flush();
    let mut buf = String::new();
    let _ = io::stdin().read_line(&mut buf);
}
