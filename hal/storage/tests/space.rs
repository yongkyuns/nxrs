//! Mounted-volume queries must work without an application profile.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]

#[test]
fn queries_native_volume_and_rejects_invalid_path() {
    let space = storage::space(&std::env::temp_dir()).unwrap();
    assert!(space.total > 0);
    assert!(space.available <= space.total);
    let error = storage::space(std::path::Path::new("invalid\0path")).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}
