#[cfg(not(feature = "system-test"))]
use super::{canonical_data_path_static, per_user_data_path_static, TEST_IMPORT_SOURCES};
use super::{
    import_shared_data_into_per_user, per_user_data_path_from, DataFileWrite, DATA_FILE_NAME,
    PRE_SHARED_IMPORT_BACKUP,
};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SHARED_DATA: &[u8] = br#"{"blocklists":[],"activeBlocks":[],"settings":{"origin":"shared"}}"#;
const PER_USER_DATA: &[u8] =
    br#"{"blocklists":[],"activeBlocks":[],"settings":{"origin":"per-user"}}"#;

fn temp_root(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("redd-block-import-{label}-{nanos}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Set an explicit mtime so the newer/older rule is exercised
/// deterministically instead of by sleeping past a filesystem's
/// timestamp granularity.
fn age(path: &Path, secs: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    let when = SystemTime::now() - Duration::from_secs(secs);
    file.set_times(fs::FileTimes::new().set_modified(when))
        .unwrap();
}

fn write_shared(dir: &Path, contents: &[u8]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(DATA_FILE_NAME);
    fs::write(&path, contents).unwrap();
    path
}

#[test]
fn imports_shared_data_when_per_user_is_missing() {
    let root = temp_root("missing");
    let shared = root.join("ProgramData");
    let src = write_shared(&shared, SHARED_DATA);
    let dest = root.join("per-user").join(DATA_FILE_NAME);

    assert!(import_shared_data_into_per_user(&dest, std::slice::from_ref(&shared)).unwrap());

    assert_eq!(fs::read(&dest).unwrap(), SHARED_DATA);
    // Copy, never move: the other accounts on this machine still need it.
    assert!(src.exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn does_not_clobber_newer_per_user_data() {
    let root = temp_root("newer");
    let shared = root.join("ProgramData");
    let src = write_shared(&shared, SHARED_DATA);
    let dest_dir = root.join("per-user");
    fs::create_dir_all(&dest_dir).unwrap();
    let dest = dest_dir.join(DATA_FILE_NAME);
    fs::write(&dest, PER_USER_DATA).unwrap();
    age(&src, 60);

    assert!(!import_shared_data_into_per_user(&dest, &[shared]).unwrap());

    assert_eq!(fs::read(&dest).unwrap(), PER_USER_DATA);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn imports_over_a_stale_per_user_file() {
    // The pre-v3 per-user -> shared migration copied without deleting, so
    // an upgrading Windows account can hold a per-user file frozen at
    // migration time next to the shared file it has been editing since.
    // Preferring the stale local copy would silently revert the blocklist.
    let root = temp_root("stale");
    let shared = root.join("ProgramData");
    write_shared(&shared, SHARED_DATA);
    let dest_dir = root.join("per-user");
    fs::create_dir_all(&dest_dir).unwrap();
    let dest = dest_dir.join(DATA_FILE_NAME);
    fs::write(&dest, PER_USER_DATA).unwrap();
    age(&dest, 60);

    assert!(import_shared_data_into_per_user(&dest, &[shared]).unwrap());

    assert_eq!(fs::read(&dest).unwrap(), SHARED_DATA);
    assert_eq!(
        fs::read(dest_dir.join(PRE_SHARED_IMPORT_BACKUP)).unwrap(),
        PER_USER_DATA
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_newer_shared_data_unreadable_by_the_app() {
    for invalid in [
        b"{".as_slice(),
        br#"{"blocklists":{},"activeBlocks":[],"settings":{}}"#,
    ] {
        let root = temp_root("invalid");
        let shared = root.join("ProgramData");
        let src = write_shared(&shared, invalid);
        let dest_dir = root.join("per-user");
        let dest = write_shared(&dest_dir, PER_USER_DATA);
        age(&dest, 60);

        assert!(!import_shared_data_into_per_user(&dest, &[shared]).unwrap());

        assert_eq!(fs::read(&dest).unwrap(), PER_USER_DATA);
        assert_eq!(fs::read(&src).unwrap(), invalid);
        assert!(!dest_dir.join(PRE_SHARED_IMPORT_BACKUP).exists());
        let _ = fs::remove_dir_all(root);
    }
}

#[test]
fn invalid_shared_only_store_reports_an_error() {
    let root = temp_root("invalid-shared-only");
    let shared = root.join("ProgramData");
    write_shared(
        &shared,
        br#"{"blocklists":null,"activeBlocks":[],"settings":{}}"#,
    );
    let dest = root.join("per-user").join(DATA_FILE_NAME);

    let error = import_shared_data_into_per_user(&dest, &[shared]).unwrap_err();

    assert!(error.contains("Invalid legacy data"), "{error}");
    assert!(!dest.exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn failed_backup_leaves_the_per_user_store_in_place() {
    let root = temp_root("failed-backup");
    let shared = root.join("ProgramData");
    write_shared(&shared, SHARED_DATA);
    let dest_dir = root.join("per-user");
    let dest = write_shared(&dest_dir, PER_USER_DATA);
    age(&dest, 60);
    fs::create_dir(dest_dir.join(PRE_SHARED_IMPORT_BACKUP)).unwrap();

    let error = import_shared_data_into_per_user(&dest, &[shared]).unwrap_err();

    assert!(error.contains("Could not back up"), "{error}");
    assert_eq!(fs::read(&dest).unwrap(), PER_USER_DATA);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn import_waits_for_a_concurrent_save_then_keeps_the_newer_data() {
    use std::sync::mpsc;

    let root = temp_root("concurrent-save");
    let shared = root.join("ProgramData");
    write_shared(&shared, SHARED_DATA);
    let dest_dir = root.join("per-user");
    let dest = write_shared(&dest_dir, PER_USER_DATA);
    age(&dest, 60);

    let transaction = DataFileWrite::lock(&dest).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let import_dest = dest.clone();
    let importer = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let imported = import_shared_data_into_per_user(&import_dest, &[shared]);
        result_tx.send(imported).unwrap();
    });

    started_rx.recv().unwrap();
    let while_locked = result_rx.recv_timeout(Duration::from_millis(100));
    transaction.write(PER_USER_DATA).unwrap();
    drop(transaction);
    importer.join().unwrap();

    assert!(matches!(while_locked, Err(mpsc::RecvTimeoutError::Timeout)));
    assert!(!result_rx.recv().unwrap().unwrap());
    assert_eq!(fs::read(&dest).unwrap(), PER_USER_DATA);
    assert!(!dest_dir.join(PRE_SHARED_IMPORT_BACKUP).exists());
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn import_atomically_replaces_destination_without_copying_shared_permissions() {
    let root = temp_root("atomic");
    let shared = root.join("shared");
    let src = write_shared(&shared, SHARED_DATA);
    fs::set_permissions(&src, fs::Permissions::from_mode(0o777)).unwrap();

    let dest_dir = root.join("per-user");
    fs::create_dir_all(&dest_dir).unwrap();
    let dest = dest_dir.join(DATA_FILE_NAME);
    fs::write(&dest, PER_USER_DATA).unwrap();
    age(&dest, 60);
    let original_inode = fs::metadata(&dest).unwrap().ino();

    assert!(import_shared_data_into_per_user(&dest, &[shared]).unwrap());

    let imported = fs::metadata(&dest).unwrap();
    assert_ne!(
        imported.ino(),
        original_inode,
        "atomic replacement must swap in a new file"
    );
    assert_eq!(
        imported.permissions().mode() & 0o111,
        0,
        "import must not copy executable/shared source permissions"
    );
    assert_eq!(fs::read(&dest).unwrap(), SHARED_DATA);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn prefers_the_first_shared_dir_that_has_the_file() {
    // Primary first, then the rebranded legacy ProgramData folders.
    let root = temp_root("order");
    let primary = root.join("Digital Habits Blocker");
    let legacy = root.join("ReDD Blocker");
    write_shared(&primary, SHARED_DATA);
    write_shared(&legacy, PER_USER_DATA);
    let dest = root.join("per-user").join(DATA_FILE_NAME);

    assert!(import_shared_data_into_per_user(&dest, &[primary, legacy]).unwrap());

    assert_eq!(fs::read(&dest).unwrap(), SHARED_DATA);
    let _ = fs::remove_dir_all(root);
}

fn write_asset(shared_dir: &Path, relative: &str, contents: &[u8]) -> PathBuf {
    let path = shared_dir.join("overlay-assets").join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, contents).unwrap();
    path
}

#[test]
fn imports_overlay_assets_beside_the_data_file() {
    // Schedule start-overlay media lives in `overlay-assets/` next to the
    // data file, and the data file only stores relative paths into it. A
    // data file imported without the folder points at pictures and voice
    // clips that were left behind.
    let root = temp_root("assets");
    let shared = root.join("ProgramData");
    write_shared(&shared, SHARED_DATA);
    let asset = write_asset(&shared, "bl-1/img-1.png", b"png");
    let dest_dir = root.join("per-user");
    let dest = dest_dir.join(DATA_FILE_NAME);

    assert!(import_shared_data_into_per_user(&dest, std::slice::from_ref(&shared)).unwrap());

    let copied = dest_dir
        .join("overlay-assets")
        .join("bl-1")
        .join("img-1.png");
    assert_eq!(fs::read(&copied).unwrap(), b"png");
    // Copy, never move: the other accounts on this machine still need it.
    assert!(asset.exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn merges_overlay_assets_left_behind_in_older_shared_dirs() {
    // The pre-3.x rebrand copy-forward moved redd-block-data.json into the
    // current ProgramData folder but never its overlay-assets, so the media a
    // schedule references can sit one product name back from the file. Take
    // the folder from every source; the first source wins per file.
    let root = temp_root("assets-legacy");
    let primary = root.join("Digital Habits Blocker");
    let legacy = root.join("ReDD Block");
    write_shared(&primary, SHARED_DATA);
    write_shared(&legacy, PER_USER_DATA);
    write_asset(&primary, "bl-2/new.png", b"new");
    write_asset(&legacy, "global/voice.webm", b"webm");
    write_asset(&primary, "bl-1/same.png", b"primary-wins");
    write_asset(&legacy, "bl-1/same.png", b"legacy-loses");
    let dest_dir = root.join("per-user");
    let dest = dest_dir.join(DATA_FILE_NAME);

    assert!(import_shared_data_into_per_user(&dest, &[primary, legacy]).unwrap());

    assert_eq!(fs::read(&dest).unwrap(), SHARED_DATA);
    let assets = dest_dir.join("overlay-assets");
    assert_eq!(fs::read(assets.join("bl-2/new.png")).unwrap(), b"new");
    assert_eq!(fs::read(assets.join("global/voice.webm")).unwrap(), b"webm");
    assert_eq!(
        fs::read(assets.join("bl-1/same.png")).unwrap(),
        b"primary-wins"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn skipped_import_leaves_overlay_assets_alone() {
    // Newer per-user data is kept, so its media is already where the app
    // looks; nothing from the shared side should appear beside it.
    let root = temp_root("assets-skip");
    let shared = root.join("ProgramData");
    let src = write_shared(&shared, SHARED_DATA);
    write_asset(&shared, "bl-1/img.png", b"png");
    let dest_dir = root.join("per-user");
    fs::create_dir_all(&dest_dir).unwrap();
    let dest = dest_dir.join(DATA_FILE_NAME);
    fs::write(&dest, PER_USER_DATA).unwrap();
    age(&src, 60);

    assert!(!import_shared_data_into_per_user(&dest, &[shared]).unwrap());

    assert!(!dest_dir.join("overlay-assets").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn no_shared_data_creates_nothing() {
    let root = temp_root("absent");
    let dest = root.join("per-user").join(DATA_FILE_NAME);

    assert!(!import_shared_data_into_per_user(&dest, &[root.join("ProgramData")]).unwrap());

    assert!(!dest.exists());
    assert!(!dest.parent().unwrap().exists());
    let _ = fs::remove_dir_all(root);
}

#[cfg(not(feature = "system-test"))]
#[test]
fn resolver_never_returns_a_machine_wide_path() {
    // The regression guard for the shared-storage resolver: there is one
    // branch now, so two accounts can never select the same file.
    //
    // The resolver also triggers the once-per-process import. Point it at
    // nothing: this test must not copy the ProgramData file the developer's
    // machine happens to have into their real per-user store.
    *TEST_IMPORT_SOURCES.lock().unwrap() = Some(Vec::new());
    assert_eq!(canonical_data_path_static(), per_user_data_path_static());
}

#[test]
fn per_user_fallback_is_native_to_the_platform() {
    // Reachable whenever dirs::data_dir() returns None. It used to hand
    // back a macOS-shaped ~/Library path on every platform.
    let home = PathBuf::from("/testhome");
    let path = per_user_data_path_from(None, Some(home.clone()));

    assert!(path.starts_with(&home), "fallback must stay under $HOME");
    assert!(path.ends_with(DATA_FILE_NAME));

    let shape = path.to_string_lossy().replace('\\', "/");
    #[cfg(target_os = "macos")]
    assert!(
        shape.contains("Library/Application Support/com.reddblock"),
        "macOS fallback should be an Application Support path: {shape}"
    );
    #[cfg(not(target_os = "macos"))]
    assert!(
        !shape.contains("Library/Application Support"),
        "non-macOS fallback must not be macOS-shaped: {shape}"
    );
}

#[test]
fn explicit_recovery_archives_exact_bytes_and_restores_a_valid_backup() {
    let root = temp_root("recovery");
    let path = root.join(DATA_FILE_NAME);
    let invalid = b"\xffbroken";
    fs::write(&path, invalid).unwrap();
    fs::write(root.join(PRE_SHARED_IMPORT_BACKUP), PER_USER_DATA).unwrap();
    let archived = super::recover_invalid_store(&path, Default::default).unwrap();
    assert_eq!(fs::read(archived).unwrap(), invalid);
    assert_eq!(fs::read(&path).unwrap(), PER_USER_DATA);
    assert!(super::recover_invalid_store(&path, Default::default).is_err());
    assert_eq!(fs::read(&path).unwrap(), PER_USER_DATA);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recovery_without_backup_preserves_legacy_source_and_creates_readable_data() {
    let root = temp_root("legacy-recovery");
    let path = root.join(DATA_FILE_NAME);
    let legacy = root.join("old.json");
    fs::write(&legacy, b"{}").unwrap();
    let archived = super::recover_invalid_store(&path, || (vec![legacy.clone()], vec![])).unwrap();
    assert_eq!(fs::read(archived).unwrap(), b"{}");
    assert_eq!(fs::read(legacy).unwrap(), b"{}");
    assert!(super::read_saved_data(&path).unwrap().blocklists.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn corrupt_shared_import_does_not_hide_a_valid_older_account_store() {
    let root = temp_root("mixed-recovery");
    let path = root.join(DATA_FILE_NAME);
    let shared = root.join("shared.json");
    let account = root.join("account.json");
    fs::write(&shared, b"{}").unwrap();
    fs::write(&account, PER_USER_DATA).unwrap();
    super::recover_invalid_store(&path, || (vec![shared.clone()], vec![account.clone()])).unwrap();
    assert_eq!(fs::read(path).unwrap(), PER_USER_DATA);
    assert_eq!(fs::read(shared).unwrap(), b"{}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recovery_restores_the_imported_rules_and_keeps_them_on_restart() {
    let root = temp_root("recover-imported");
    let shared_dir = root.join("shared");
    let account = root.join("account");
    let path = write_shared(&account, PER_USER_DATA);
    age(&path, 120);
    let rules = br#"{"blocklists":[{"id":"focus","name":"Focus","websites":["example.org"]}],"activeBlocks":[],"settings":{}}"#;
    let shared = write_shared(&shared_dir, rules);
    assert!(import_shared_data_into_per_user(&path, std::slice::from_ref(&shared_dir)).unwrap());
    assert_eq!(fs::read(&path).unwrap(), rules);
    assert_eq!(
        fs::read(account.join(PRE_SHARED_IMPORT_BACKUP)).unwrap(),
        PER_USER_DATA
    );

    // Another account can change the machine-wide file after our import.
    fs::write(&shared, SHARED_DATA).unwrap();
    fs::write(&path, b"damaged").unwrap();
    let archive = super::recover_invalid_store(&path, || (vec![shared.clone()], vec![])).unwrap();
    assert_eq!(fs::read(archive).unwrap(), b"damaged");
    assert_eq!(fs::read(shared).unwrap(), SHARED_DATA);
    assert!(!import_shared_data_into_per_user(&path, &[shared_dir]).unwrap());
    assert_eq!(fs::read(path).unwrap(), rules);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recovery_after_an_older_import_prefers_its_source_to_the_pre_import_backup() {
    let root = temp_root("recover-older-import");
    let path = write_shared(&root, b"damaged");
    let shared = write_shared(&root.join("shared"), SHARED_DATA);
    fs::write(root.join(PRE_SHARED_IMPORT_BACKUP), PER_USER_DATA).unwrap();

    super::recover_invalid_store(&path, || (vec![shared], vec![])).unwrap();
    assert_eq!(fs::read(path).unwrap(), SHARED_DATA);
    fs::remove_dir_all(root).unwrap();
}
