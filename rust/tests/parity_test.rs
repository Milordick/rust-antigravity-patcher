use open_ag_patcher::core::literal;
use open_ag_patcher::targets::ide::{
    apply_ide_patch, check_ide_status, find_ide_main_js, is_already_patched, restore_ide, BAK_EXT,
};
use open_ag_patcher::targets::manager::{
    apply_manager_patch, check_antigravity_version, check_manager_status, find_manager_binary,
    restore_manager, VersionStatus,
};
use open_ag_patcher::targets::agy::{
    apply_agy_patch, check_agy_status, find_agy_binary, resolve_agy_path, restore_agy,
    set_update_lock, DISABLED_URL, UPDATER_URL,
};
use open_ag_patcher::targets::ide::{check_ag_version, resolve_ide_path, VersionStatus as IdeVersionStatus};
use open_ag_patcher::targets::manager::resolve_manager_path;
use open_ag_patcher::targets::vscode::{
    apply_vscode_patch, check_vscode_status, is_already_patched as vsc_is_patched, resolve_extension_path,
    restore_vscode, MODERN_MARKER, PART1_INJECT, PART2_REPLACEMENT,
};
use std::fs;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let tmp = std::env::temp_dir().join(format!(
        "agy_parity_{}_{}_{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    tmp
}

fn make_asar(package_json: &str) -> Vec<u8> {
    let json = format!(
        "{{\"files\":{{\"package.json\":{{\"size\":{},\"offset\":\"0\"}}}}}}",
        package_json.len()
    );
    let json_bytes = json.as_bytes();
    let json_size = json_bytes.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&(json_size + 8).to_le_bytes());
    out.extend_from_slice(&(json_size + 4).to_le_bytes());
    out.extend_from_slice(&json_size.to_le_bytes());
    out.extend_from_slice(json_bytes);
    out.extend_from_slice(package_json.as_bytes());
    out
}

#[test]
fn test_safe_read_only_discovery() {
    // Safely query host targets WITHOUT mutating any system binaries!
    let ide_path = find_ide_main_js();
    if let Some(ref p) = ide_path {
        let st = check_ide_status(p);
        assert!(st.exists);
        assert!(st.file_size > 0);
    }

    let mgr_path = find_manager_binary();
    if let Some(ref p) = mgr_path {
        let st = check_manager_status(p);
        assert!(st.exists);
        assert!(st.file_size > 0);
    }

    let agy_path = find_agy_binary();
    if let Some(ref p) = agy_path {
        let st = check_agy_status(p);
        assert!(st.exists);
        assert!(st.file_size > 0);
    }
}

#[test]
fn test_isolated_ide_patch_and_restore_lifecycle() {
    let tmp_dir = temp_dir("ide");
    let main_js = tmp_dir.join("main.js");

    let original_content = r#"
        function setup() { console.log("booting"); }
        async function confirm(t) {
          if (this._cloudCodeMainService.resetIsTierGCPTos(),this._productService.isGoogleInternal) { return true; }
        }
        function run() { return true; }
    "#;
    fs::write(&main_js, original_content).unwrap();

    // 1. Initial status: unpatched
    let st_initial = check_ide_status(&main_js);
    assert!(st_initial.exists);
    assert!(!st_initial.is_patched);
    assert!(!is_already_patched(original_content));

    // 2. Apply patch in isolation
    let patched = apply_ide_patch(&main_js).expect("IDE patch failed on isolated temp file");
    assert!(patched);

    let patched_content = fs::read_to_string(&main_js).unwrap();
    assert!(patched_content.contains(
        ".resetIsTierGCPTos(),true/*ag-unblock:this._productService.isGoogleInternal*/)"
    ));
    assert!(is_already_patched(&patched_content));

    // 3. Status after patch: must be patched
    let st_patched = check_ide_status(&main_js);
    assert!(st_patched.is_patched);

    // 4. Verify backup was created with standardized .agybak extension
    let bak_file = tmp_dir.join(format!("main.js{}", BAK_EXT));
    assert!(bak_file.exists());
    let bak_content = fs::read_to_string(&bak_file).unwrap();
    assert_eq!(bak_content, original_content);

    // 5. Applying again returns Ok(false) (already patched)
    let re_patched = apply_ide_patch(&main_js).unwrap();
    assert!(!re_patched);

    // 6. In-place revert without backup is byte-exact
    let (reverted, n) = open_ag_patcher::targets::ide::revert_in_place(&patched_content);
    assert_eq!(n, 1);
    assert_eq!(reverted, original_content);
    fs::remove_file(&bak_file).unwrap();
    let restored_in_place = restore_ide(&main_js).expect("In-place restore failed");
    assert!(restored_in_place);
    assert_eq!(fs::read_to_string(&main_js).unwrap(), original_content);
    assert!(!check_ide_status(&main_js).is_patched);

    // 7. Patch again and restore from backup
    assert!(apply_ide_patch(&main_js).unwrap());
    assert!(restore_ide(&main_js).unwrap());
    assert_eq!(fs::read_to_string(&main_js).unwrap(), original_content);

    // 8. Downgrade protection: clean file is not overwritten by stale backup
    fs::write(&main_js, "// updated clean install\n").unwrap();
    assert!(!restore_ide(&main_js).unwrap());
    assert_eq!(fs::read_to_string(&main_js).unwrap(), "// updated clean install\n");

    // 9. Legacy patch format detection
    assert!(is_already_patched("resetIsTierGCPTos(),true"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_arm64_literal_and_update_lock_lifecycle() {
    let tmp_dir = temp_dir("agy_arm64");
    let agy_bin = tmp_dir.join("agy");

    // Construct valid ELF 64-bit ARM64 stub (Linux glibc) with literal + URL.
    let mut data = vec![0u8; 2048];
    data[0..4].copy_from_slice(b"\x7fELF");
    data[4] = 2; // 64-bit
    data[5] = 1; // little endian
    data[18] = 0xB7; // ARM64 machine code
    data[19] = 0x00;

    let lit_pos = 100usize;
    let prefix = b"foo ineligible bar ineligibleTiers baz";
    data[lit_pos..lit_pos + prefix.len()].copy_from_slice(prefix);

    let url_pos = 400usize;
    data[url_pos..url_pos + UPDATER_URL.len()].copy_from_slice(UPDATER_URL);

    fs::write(&agy_bin, &data).unwrap();
    let original = data.clone();

    // 1. Check initial status
    let st0 = check_agy_status(&agy_bin);
    assert!(st0.exists);
    assert!(!st0.is_patched);

    // 2. Apply patch
    let res = apply_agy_patch(&agy_bin).expect("ARM64/literal patch failed");
    assert!(res);

    // 3. Status must now be patched
    let st1 = check_agy_status(&agy_bin);
    assert!(st1.is_patched, "Must be patched after applying patch");

    // Verify both literal occurrences replaced, size unchanged, URL intact
    let patched_data = fs::read(&agy_bin).unwrap();
    assert_eq!(patched_data.len(), original.len());
    assert_eq!(
        &patched_data[lit_pos..lit_pos + prefix.len()],
        b"foo inexigible bar inexigibleTiers baz"
    );
    assert_eq!(literal::count_subslice(&patched_data, literal::OLD), 0);
    assert_eq!(literal::count_subslice(&patched_data, literal::NEW), 2);
    assert_eq!(&patched_data[url_pos..url_pos + UPDATER_URL.len()], UPDATER_URL);

    // Idempotent second apply
    assert!(!apply_agy_patch(&agy_bin).unwrap());

    // 4. Test Update Lock
    assert!(set_update_lock(&agy_bin, true).unwrap());
    let locked_data = fs::read(&agy_bin).unwrap();
    assert_eq!(&locked_data[url_pos..url_pos + DISABLED_URL.len()], DISABLED_URL);
    assert_eq!(literal::count_subslice(&locked_data, literal::OLD), 0);
    assert!(set_update_lock(&agy_bin, false).unwrap());
    let unlocked = fs::read(&agy_bin).unwrap();
    assert_eq!(&unlocked[url_pos..url_pos + UPDATER_URL.len()], UPDATER_URL);

    // 5. Restore from backup
    assert!(restore_agy(&agy_bin).unwrap());
    assert_eq!(fs::read(&agy_bin).unwrap(), original);
    assert!(!check_agy_status(&agy_bin).is_patched);

    // 6. Restore in-place without backup
    assert!(apply_agy_patch(&agy_bin).unwrap());
    let bak = tmp_dir.join("agy.agybak");
    assert!(bak.exists());
    fs::remove_file(&bak).unwrap();
    assert!(restore_agy(&agy_bin).unwrap());
    assert_eq!(fs::read(&agy_bin).unwrap(), original);

    // 7. Downgrade protection for clean file
    assert!(!restore_agy(&agy_bin).unwrap());

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_agy_unknown_literal_and_partial_patch() {
    let tmp_dir = temp_dir("agy_unknown");
    let agy_bin = tmp_dir.join("agy");
    fs::write(&agy_bin, b"no literals here").unwrap();
    assert!(apply_agy_patch(&agy_bin).is_err());
    assert_eq!(fs::read(&agy_bin).unwrap(), b"no literals here");
    assert!(!check_agy_status(&agy_bin).is_patched);

    // Partially patched: one OLD + one NEW -> unpatched; patch remaining OLD,
    // and do NOT create/overwrite backup from a partially patched file.
    let partial = b"xxineligibleyyinexigiblezz".to_vec();
    fs::write(&agy_bin, &partial).unwrap();
    assert!(!check_agy_status(&agy_bin).is_patched);
    assert!(apply_agy_patch(&agy_bin).unwrap());
    let after = fs::read(&agy_bin).unwrap();
    assert_eq!(after, b"xxinexigibleyyinexigiblezz".to_vec());
    assert!(!tmp_dir.join("agy.agybak").exists());
    assert!(check_agy_status(&agy_bin).is_patched);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_manager_literal_asar_version_and_restore() {
    let tmp_dir = temp_dir("manager");
    let bin_dir = tmp_dir.join("resources").join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let bin = bin_dir.join("language_server");
    let original = b"\x7fELF\x02\x01\x01\x00ineligible--ineligible".to_vec();
    fs::write(&bin, &original).unwrap();

    // Synthetic app.asar with package.json
    let pkg = r#"{"name":"antigravity","version":"2.41.1"}"#;
    let asar = tmp_dir.join("resources").join("app.asar");
    fs::write(&asar, make_asar(pkg)).unwrap();

    let st0 = check_manager_status(&bin);
    assert!(st0.exists);
    assert!(!st0.is_patched);
    assert_eq!(st0.version.as_deref(), Some("2.41.1"));
    assert_eq!(check_antigravity_version(&asar).0, VersionStatus::Ok);

    assert!(apply_manager_patch(&bin).unwrap());
    let after = fs::read(&bin).unwrap();
    assert_eq!(after, b"\x7fELF\x02\x01\x01\x00inexigible--inexigible".to_vec());
    assert_eq!(after.len(), original.len());
    let st1 = check_manager_status(&bin);
    assert!(st1.is_patched);
    assert_eq!(st1.desc.as_deref(), Some(literal::GATE_DESC));
    assert!(!apply_manager_patch(&bin).unwrap());

    // Backup created from pristine file
    let bak = tmp_dir.join("resources/bin/language_server.agybak");
    assert!(bak.exists());
    assert_eq!(fs::read(&bak).unwrap(), original);

    // Restore
    assert!(restore_manager(&bin).unwrap());
    assert_eq!(fs::read(&bin).unwrap(), original);
    assert!(!check_manager_status(&bin).is_patched);

    // In-place restore without backup
    assert!(apply_manager_patch(&bin).unwrap());
    fs::remove_file(&bak).unwrap();
    assert!(restore_manager(&bin).unwrap());
    assert_eq!(fs::read(&bin).unwrap(), original);

    // Version statuses
    let old_asar = tmp_dir.join("old.asar");
    fs::write(&old_asar, make_asar(r#"{"version":"2.14.9"}"#)).unwrap();
    assert_eq!(check_antigravity_version(&old_asar).0, VersionStatus::TooOld);
    let bad_asar = tmp_dir.join("bad.asar");
    fs::write(&bad_asar, make_asar(r#"{"version":"abc"}"#)).unwrap();
    assert_eq!(check_antigravity_version(&bad_asar).0, VersionStatus::ParseError);
    let missing_asar = tmp_dir.join("missing.asar");
    fs::write(&missing_asar, make_asar(r#"{"name":"x"}"#)).unwrap();
    assert_eq!(check_antigravity_version(&missing_asar).0, VersionStatus::NotFound);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_vscode_legacy_patch_and_restore() {
    let tmp_dir = temp_dir("vscode_legacy");
    let ext = tmp_dir.join("extension.js");
    let original = concat!(
        "const outputChannel={appendLine:(s)=>{}};\n",
        "function install(){ outputChannel.appendLine('[INSTALL] Checking Antigravity releases...');\n",
        "const isChannelChanged = manifestFetched && lastInstalledUrl !== releaseBaseUrl;\n",
        "if(isChannelChanged){download();}\n}\n"
    );
    fs::write(&ext, original).unwrap();

    let st0 = check_vscode_status(&ext);
    assert!(st0.exists);
    assert!(!st0.is_patched);
    assert!(apply_vscode_patch(&ext).unwrap());
    let patched = fs::read_to_string(&ext).unwrap();
    assert!(patched.contains(PART1_INJECT));
    assert!(patched.contains(PART2_REPLACEMENT));
    assert!(vsc_is_patched(&patched));
    assert!(check_vscode_status(&ext).is_patched);
    assert!(!apply_vscode_patch(&ext).unwrap());

    let bak = tmp_dir.join("extension.js.vscodebak");
    assert!(bak.exists());
    assert_eq!(fs::read_to_string(&bak).unwrap(), original);

    assert!(restore_vscode(&ext).unwrap());
    assert_eq!(fs::read_to_string(&ext).unwrap(), original);
    assert!(!vsc_is_patched(&fs::read_to_string(&ext).unwrap()));

    // Downgrade protection: clean updated extension must not be overwritten.
    fs::write(&ext, "// updated extension without patch anchors\n").unwrap();
    let _ = restore_vscode(&ext);
    assert_eq!(
        fs::read_to_string(&ext).unwrap(),
        "// updated extension without patch anchors\n"
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_vscode_modern_minified_patch() {
    let tmp_dir = temp_dir("vscode_modern");
    let ext = tmp_dir.join("extension.js");
    let original = concat!(
        r#"var na=(typeof require==="function"?require:function(){return{}})("fs");"#,
        "\n",
        r#"function f(t){m.appendLine("[INSTALL] Checking Antigravity releases...");"#,
        "let la=t!=null?t:Ac();",
        "let fg=db&&$c&&a&&!Rl&&!d;",
        r#"fg&&(m.appendLine("[INSTALL] Release channel change detected, checking download"),download());"#,
        "}\n"
    );
    fs::write(&ext, original).unwrap();

    assert!(apply_vscode_patch(&ext).unwrap());
    let patched = fs::read_to_string(&ext).unwrap();
    assert!(patched.contains(MODERN_MARKER));
    assert!(patched.contains(".appendLine(\"[INSTALL] Checking Antigravity releases...\");{/*__AG_SKIP_REDOWNLOAD__*/const __p=la;"));
    assert!(patched.contains("na.existsSync(__p)"));
    assert!(patched.contains("m.appendLine(\"[INSTALL] Existing binary found at \"+__p+'. Skipping version check and re-download.');return{installPath:__p,fellBackToExisting:!1};}"));
    assert!(patched.contains("let fg=!1;fg&&("));
    assert!(vsc_is_patched(&patched));
    assert!(!apply_vscode_patch(&ext).unwrap());

    // Restore (in-place backup path)
    let bak = tmp_dir.join("extension.js.vscodebak");
    assert!(bak.exists());
    assert!(restore_vscode(&ext).unwrap());
    assert_eq!(fs::read_to_string(&ext).unwrap(), original);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_vscode_unsupported_patterns_error() {
    let tmp_dir = temp_dir("vscode_bad");
    let ext = tmp_dir.join("extension.js");
    fs::write(&ext, "console.log('nothing relevant');\n").unwrap();
    let err = apply_vscode_patch(&ext).unwrap_err();
    assert!(err.contains("patterns not found") || err.contains("unsupported"));
    assert!(!tmp_dir.join("extension.js.vscodebak").exists());
    let _ = fs::remove_dir_all(&tmp_dir);
}

#[cfg(unix)]
#[test]
fn test_literal_gate_refuses_symlink() {
    use std::os::unix::fs::symlink;
    let tmp_dir = temp_dir("symlink");
    let real = tmp_dir.join("real_agy");
    let link = tmp_dir.join("link_agy");
    fs::write(&real, b"ineligible").unwrap();
    symlink(&real, &link).unwrap();

    assert!(apply_agy_patch(&link).is_err());
    assert_eq!(fs::read(&real).unwrap(), b"ineligible");

    // Manager must also refuse
    let mgr_link = tmp_dir.join("language_server");
    symlink(&real, &mgr_link).unwrap();
    assert!(apply_manager_patch(&mgr_link).is_err());
    assert_eq!(fs::read(&real).unwrap(), b"ineligible");

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_resolve_custom_paths_and_ide_version() {
    let tmp = temp_dir("resolve");
    let ide_dir = tmp.join("Antigravity IDE");
    let main_js = ide_dir.join("resources/app/out/main.js");
    fs::create_dir_all(main_js.parent().unwrap()).unwrap();
    fs::write(&main_js, "// main").unwrap();
    fs::write(
        ide_dir.join("resources/app/package.json"),
        r#"{"version":"2.10.0"}"#,
    )
    .unwrap();
    assert_eq!(
        resolve_ide_path(ide_dir.to_str().unwrap()),
        Some(main_js.clone())
    );
    let (status, ver) = check_ag_version(&main_js);
    assert_eq!(status, IdeVersionStatus::Ok);
    assert_eq!(ver.as_deref(), Some("2.10.0"));

    fs::write(
        ide_dir.join("resources/app/package.json"),
        r#"{"version":"1.0.0"}"#,
    )
    .unwrap();
    assert_eq!(check_ag_version(&main_js).0, IdeVersionStatus::TooOld);

    let mgr_dir = tmp.join("Antigravity");
    let mgr = mgr_dir.join("resources/bin/language_server");
    fs::create_dir_all(mgr.parent().unwrap()).unwrap();
    fs::write(&mgr, b"dummy").unwrap();
    assert_eq!(resolve_manager_path(mgr_dir.to_str().unwrap()), Some(mgr));

    let agy_dir = tmp.join("agy_install");
    let agy_name = if cfg!(windows) { "bin/agy.exe" } else { "bin/agy" };
    let agy = agy_dir.join(agy_name);
    fs::create_dir_all(agy.parent().unwrap()).unwrap();
    fs::write(&agy, b"dummy").unwrap();
    assert_eq!(resolve_agy_path(agy_dir.to_str().unwrap()), Some(agy));

    let ext_root = tmp.join("extensions");
    let ext = ext_root.join("google.google-antigravity-1.14.0/extension.js");
    fs::create_dir_all(ext.parent().unwrap()).unwrap();
    fs::write(&ext, "// ext").unwrap();
    assert_eq!(
        resolve_extension_path(ext_root.to_str().unwrap()),
        Some(ext.clone())
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_literal_offsets_and_replace_roundtrip() {
    let original = b"foo ineligible bar ineligibleTiers baz";
    assert_eq!(literal::count_subslice(original, literal::OLD), 2);
    assert_eq!(literal::offsets_of(original, literal::OLD), vec![4, 19]);
    let mut data = original.to_vec();
    assert_eq!(literal::replace_subslice(&mut data, literal::OLD, literal::NEW).unwrap(), 2);
    assert_eq!(data, b"foo inexigible bar inexigibleTiers baz".to_vec());
    assert_eq!(literal::replace_subslice(&mut data, literal::NEW, literal::OLD).unwrap(), 2);
    assert_eq!(data, original.to_vec());
}
