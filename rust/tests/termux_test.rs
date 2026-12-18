use std::fs;
use std::path::PathBuf;

use open_ag_patcher::core::literal;
use open_ag_patcher::targets::agy::{
    apply_agy_patch, check_agy_status, is_android_aarch64, restore_agy,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "test_termux_agy_{}_{}",
        tag,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_android_arm64_elf(size: usize) -> Vec<u8> {
    let mut data = vec![0u8; size];
    data[0..4].copy_from_slice(b"\x7fELF");
    data[4] = 2; // 64-bit
    data[5] = 1; // little endian
    data[6] = 1; // ELF version
    data[18..20].copy_from_slice(&0xB7u16.to_le_bytes()); // EM_AARCH64
    // Android markers checked by is_android_aarch64 (within first 64KB)
    let marker = b".note.android.ident\0/system/bin/linker64\0Android";
    data[64..64 + marker.len()].copy_from_slice(marker);
    data
}

#[test]
fn test_termux_android_aarch64_literal_patch_lifecycle() {
    let dir = temp_dir("lifecycle");
    let agy_bin = dir.join("agy");

    let mut data = make_android_arm64_elf(4096);
    let a = b"prefix ineligible middle ineligible suffix";
    data[1000..1000 + a.len()].copy_from_slice(a);
    let original = data.clone();
    fs::write(&agy_bin, &data).unwrap();

    let bytes = fs::read(&agy_bin).unwrap();
    assert!(
        is_android_aarch64(&bytes),
        "must be detected as android aarch64"
    );

    // 1. Initial status
    let st0 = check_agy_status(&agy_bin);
    assert!(st0.exists, "must exist");
    assert!(st0.is_android, "must be android");
    assert!(!st0.is_patched, "must be unpatched initially");

    // 2. Apply literal patch (same method on Termux as on desktop)
    let patched_res = apply_agy_patch(&agy_bin);
    assert_eq!(patched_res, Ok(true), "first patch must succeed");

    // 3. Verify literal replacement and invariant size
    let patched_data = fs::read(&agy_bin).unwrap();
    assert_eq!(patched_data.len(), original.len());
    assert_eq!(
        &patched_data[1000..1000 + a.len()],
        b"prefix inexigible middle inexigible suffix"
    );
    assert_eq!(literal::count_subslice(&patched_data, literal::OLD), 0);
    assert_eq!(literal::count_subslice(&patched_data, literal::NEW), 2);
    assert!(
        is_android_aarch64(&patched_data),
        "still android aarch64 after patch"
    );

    // 4. Status is now patched
    let st1 = check_agy_status(&agy_bin);
    assert!(st1.is_patched, "must be patched now");

    // 5. Second apply is idempotent
    assert_eq!(
        apply_agy_patch(&agy_bin),
        Ok(false),
        "second patch must report already patched"
    );

    // 6. Restore from backup
    let restore_res = restore_agy(&agy_bin);
    assert_eq!(restore_res, Ok(true), "restore must succeed");
    assert_eq!(fs::read(&agy_bin).unwrap(), original);
    let st_restored = check_agy_status(&agy_bin);
    assert!(!st_restored.is_patched, "must be unpatched after restore");
    assert!(st_restored.is_android);

    // 7. Restore in-place without backup (Android also supports byte-exact revert)
    assert_eq!(apply_agy_patch(&agy_bin), Ok(true));
    fs::remove_file(dir.join("agy.agybak")).unwrap();
    assert_eq!(restore_agy(&agy_bin), Ok(true));
    assert_eq!(fs::read(&agy_bin).unwrap(), original);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_termux_unknown_literal_refused() {
    let dir = temp_dir("unknown");
    let agy_bin = dir.join("agy");
    let data = make_android_arm64_elf(1024);
    fs::write(&agy_bin, &data).unwrap();
    let st = check_agy_status(&agy_bin);
    assert!(st.exists);
    assert!(st.is_android);
    assert!(!st.is_patched);
    assert!(apply_agy_patch(&agy_bin).is_err());
    assert_eq!(fs::read(&agy_bin).unwrap(), data);
    let _ = fs::remove_dir_all(&dir);
}
