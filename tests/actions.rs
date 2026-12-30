//! Exercise only fixtures in owned temporary directories. For Trash, a child
//! test process gets an isolated home and XDG data root before GIO initializes.
use omadisk::{
    cleanup::{Action, Collector, Removal, remove_checked},
    scan::{self, Progress},
};
use std::{
    fs::{self, File},
    os::unix::fs::{FileExt, symlink},
    path::Path,
    sync::{Arc, atomic::Ordering::Relaxed},
};

fn batch(root: &Path, paths: &[&str]) -> Collector {
    let t = Arc::new(scan::scan(root, false, &Progress::default()).unwrap());
    let mut c = Collector::default();
    for path in paths {
        c.add(t.clone(), t.find(&root.join(path)).unwrap()).unwrap();
    }
    c
}

fn job(action: Action) -> Removal {
    Removal {
        action,
        ..Default::default()
    }
}

fn overwrite_fixture(dir: &Path) {
    let folder = dir.join("folder");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("draft");
    let original = vec![0xa6; 700_000];
    fs::write(&file, &original).unwrap();
    let held = File::open(&file).unwrap();
    fs::write(dir.join("keep"), b"outside").unwrap();
    symlink(dir.join("keep"), folder.join("symlink")).unwrap();
    File::create(folder.join("empty")).unwrap();
    let c = batch(dir, &["folder"]);
    let progress = job(Action::Secure);
    remove_checked(&c, &progress).unwrap();
    assert!(progress.bytes_written.load(Relaxed) >= 700_000);
    assert_eq!(progress.removed.load(Relaxed), 4);
    assert!(!folder.exists());
    assert_eq!(fs::read(dir.join("keep")).unwrap(), b"outside");
    // The original inode stays readable through our private descriptor. Check
    // each region, including the last partial buffer, was overwritten.
    let mut after = vec![0; original.len()];
    held.read_exact_at(&mut after, 0).unwrap();
    for (old, new) in original.chunks(4096).zip(after.chunks(4096)) {
        assert_ne!(old, new);
    }
}

#[test]
fn secure_overwrites_data_then_unlinks_without_following_links() {
    let tmp = tempfile::tempdir().unwrap();
    overwrite_fixture(tmp.path());
    let local = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    overwrite_fixture(local.path());
}

#[test]
fn hard_link_anywhere_prevents_entire_overwrite_batch() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("first"), [41; 16_384]).unwrap();
    fs::write(p.join("last"), b"protected").unwrap();
    fs::hard_link(p.join("last"), p.join("other")).unwrap();
    let c = batch(p, &["first", "last"]);
    let progress = job(Action::Secure);
    let err = remove_checked(&c, &progress).unwrap_err();
    assert!(err.error.to_string().contains("hard links"));
    assert_eq!(progress.bytes_written.load(Relaxed), 0);
    assert_eq!(fs::read(p.join("first")).unwrap(), [41; 16_384]);
    assert_eq!(fs::read(p.join("other")).unwrap(), b"protected");
    assert_eq!(fs::read(p.join("last")).unwrap(), b"protected");
}

#[test]
fn overwrite_skips_holes() {
    let dir = tempfile::tempdir().unwrap();
    let f = File::create_new(dir.path().join("sparse")).unwrap();
    let end = 512 * 1024 * 1024;
    f.write_all_at(&[2; 4096], 0).unwrap();
    f.write_all_at(&[3; 4096], end).unwrap();
    f.sync_all().unwrap();
    let c = batch(dir.path(), &["sparse"]);
    let progress = job(Action::Secure);
    remove_checked(&c, &progress).unwrap();
    assert!((8192..1048576).contains(&progress.bytes_written.load(Relaxed)));
}

#[test]
fn move_to_trash_preserves_data_names_metadata_and_symlink_targets() {
    let tmp = tempfile::tempdir().unwrap();
    if std::env::var_os("OMADISK_TEST_PRIVATE_TRASH").is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "move_to_trash_preserves_data_names_metadata_and_symlink_targets",
                "--nocapture",
            ])
            .env("OMADISK_TEST_PRIVATE_TRASH", "1")
            .env("HOME", tmp.path())
            .env("XDG_DATA_HOME", tmp.path().join("data"))
            .env("XDG_CONFIG_HOME", tmp.path().join("config"))
            .env("GIO_USE_VFS", "local")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .status()
            .unwrap();
        assert!(child.success());
        return;
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(home.starts_with(std::env::temp_dir()));
    let work = home.join("scan");
    let data = std::path::PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
    assert_eq!(data, home.join("data"));
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(work.join("docs")).unwrap();
    fs::write(work.join("docs/note"), "still here").unwrap();
    fs::write(work.join("other"), "do not touch").unwrap();
    fs::write(work.join("space #1"), "recover").unwrap();
    symlink(work.join("other"), work.join("link")).unwrap();
    let c = batch(&work, &["docs", "space #1", "link"]);
    let progress = job(Action::Trash);
    remove_checked(&c, &progress).unwrap();
    assert_eq!(progress.removed.load(Relaxed), 3);
    let trash = data.join("Trash");
    assert_eq!(
        fs::read(trash.join("files/docs/note")).unwrap(),
        b"still here"
    );
    assert_eq!(fs::read(trash.join("files/space #1")).unwrap(), b"recover");
    assert!(trash.join("files/link").is_symlink());
    assert!(work.join("other").exists());
    let meta = fs::read_to_string(trash.join("info/space #1.trashinfo")).unwrap();
    assert!(meta.contains("Path=") && meta.contains("%20") && meta.contains("DeletionDate="));
    assert!(!work.join("docs").exists() && !work.join("space #1").exists());
    let already = batch(&trash.join("files"), &["space #1"]);
    assert!(remove_checked(&already, &job(Action::Trash)).is_err());
    assert_eq!(fs::read(trash.join("files/space #1")).unwrap(), b"recover");
}

#[test]
fn read_only_parent_blocks_the_batch_before_any_overwrite() {
    use std::os::unix::fs::PermissionsExt;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path();
    let locked = path.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::write(path.join("first"), [77; 32768]).unwrap();
    fs::write(locked.join("last"), "writable file").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let c = batch(path, &["first", "locked"]);
    let progress = job(Action::Secure);
    let result = remove_checked(&c, &progress);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    assert_eq!(progress.bytes_written.load(Relaxed), 0);
    assert_eq!(progress.removed.load(Relaxed), 0);
    assert_eq!(fs::read(path.join("first")).unwrap(), [77; 32768]);
    assert_eq!(
        fs::read_to_string(locked.join("last")).unwrap(),
        "writable file"
    );
}

#[test]
fn a_snapshot_store_also_protects_its_ancestors() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("data");
    fs::create_dir_all(folder.join(".snapshots/1")).unwrap();
    let t = Arc::new(scan::scan(tmp.path(), false, &Progress::default()).unwrap());
    let mut c = Collector::default();
    assert!(c.add(t.clone(), t.find(&folder).unwrap()).is_err());
    assert!(c.items.is_empty());
}
