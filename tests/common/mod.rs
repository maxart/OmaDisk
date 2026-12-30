use omadisk::{
    disk::Space,
    scan::{self, Progress, Tree},
};
use std::fs;

/// Scan sparse files so the map tests have stable sizes across filesystems.
/// Emulate a whole volume with both free and unaccounted space.
pub fn volume() -> Tree {
    let root = tempfile::tempdir().unwrap();
    for group in 1..=6 {
        let folder = root.path().join(format!("group-{group}")).join("data");
        fs::create_dir_all(&folder).unwrap();
        fs::File::create_new(folder.with_file_name("other"))
            .unwrap()
            .set_len(12_000_000)
            .unwrap();
        for i in 1..=12 {
            fs::File::create_new(folder.join(i.to_string()))
                .unwrap()
                .set_len(group * i * 1_000_000)
                .unwrap();
        }
    }
    for i in 0..4 {
        fs::write(root.path().join(format!("small-{i}")), b"small").unwrap();
    }
    let mut tree = scan::scan(root.path(), true, &Progress::default()).unwrap();
    tree.is_volume = true;
    tree.apparent = false;
    tree.label = "Omarchy".into();
    tree.space = Some(Space {
        total: 2_000_000_000,
        free: 200_000_000,
        available: 200_000_000,
    });
    tree
}
