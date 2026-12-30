//! These are genuine local reflinks. Use the workspace's filesystem since
//! /tmp is typically tmpfs on Omarchy and cannot hold reflink fixtures.
use omadisk::scan::{self, Progress, ROOT};
use std::{fs::File, os::unix::fs::FileExt, os::unix::fs::MetadataExt};

#[test]
fn full_clones_count_once_but_partial_clones_and_equal_content_do_not() {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = temp.path();
    // An overlay can pass FICLONE through to its backing store, but the
    // application only inspects shared extents on Btrfs and XFS themselves.
    let mount = omadisk::disk::Mount::at(path).unwrap();
    if !matches!(mount.kind.as_str(), "btrfs" | "xfs") {
        let progress = Progress {
            look_for_clones: true,
            ..Default::default()
        };
        assert!(scan::scan(path, false, &progress).unwrap().clones.is_none());
        return;
    }
    let original = path.join("a");
    let a = File::create_new(&original).unwrap();
    let block = vec![0x5d; 128 * 1024];
    // A sparse file with more extents than one FIEMAP output page.
    let plain = File::create_new(path.join("e")).unwrap();
    for i in 0..65 {
        let offset = 262144 * i;
        a.write_all_at(&block, offset).unwrap();
        plain.write_all_at(&block, offset).unwrap();
    }
    a.sync_all().unwrap();
    plain.sync_all().unwrap();
    for name in ["b", "c", "d"] {
        let f = File::create_new(path.join(name)).unwrap();
        if let Err(e) = rustix::fs::ioctl_ficlone(&f, &a) {
            if matches!(e, rustix::io::Errno::OPNOTSUPP | rustix::io::Errno::NOTTY) {
                eprintln!("Reflinks unavailable on this test volume");
                return;
            }
            panic!("Could not create a test reflink: {e}");
        }
        if name == "d" {
            f.write_all_at(&[0x13; 4096], 32 * 262144).unwrap();
        }
        f.sync_all().unwrap();
    }
    std::fs::hard_link(&original, path.join("f")).unwrap();
    let fast = scan::scan(path, false, &Progress::default()).unwrap();
    let p = Progress {
        look_for_clones: true,
        ..Default::default()
    };
    let detailed = scan::scan(path, false, &p).unwrap();
    assert!(fast.clones.is_none());
    assert_eq!(detailed.hardlinks, 1);
    let report = detailed.clones.as_ref().expect("Btrfs or XFS");
    let id = |name: &str| detailed.find(&path.join(name)).unwrap();
    assert_eq!(report.owners.len(), 2, "{report:?}");
    assert_eq!(report.skipped, 0);
    assert_eq!(detailed.node(id("f")).bytes, 0);
    for name in ["b", "c"] {
        assert_eq!(detailed.clone_owner(id(name)), Some(id("a")));
        assert_eq!(detailed.node(id(name)).bytes, 0);
    }
    for name in ["a", "d", "e"] {
        assert_eq!(
            detailed.node(id(name)).bytes,
            path.join(name).metadata().unwrap().blocks() * 512
        );
    }
    assert_eq!(
        detailed.node(ROOT).bytes + report.bytes,
        fast.node(ROOT).bytes
    );
    assert_eq!(report.bytes, 2 * a.metadata().unwrap().blocks() * 512);
    let logical = scan::scan(path, true, &p).unwrap();
    assert!(logical.clones.is_none());
    assert_eq!(
        logical.node(id_for(&logical, "b")).bytes,
        a.metadata().unwrap().len()
    );
    fn id_for(tree: &scan::Tree, name: &str) -> u32 {
        tree.find(&tree.path.join(name)).unwrap()
    }
}
