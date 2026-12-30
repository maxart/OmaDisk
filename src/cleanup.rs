//! The Collector retains the exact scan the user reviewed. Deletion never
//! walks a freshly enumerated directory, nor does it follow a pathname link.
use crate::disk::home;
use crate::scan::{Id, Kind, NOFOLLOW, READDIR, ROOT, STAT, Stamp, Tree};
use rustix::fs::{self, AtFlags, Mode, OFlags, ResolveFlags};
use std::collections::HashMap;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

mod secure;
mod trash;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    #[default]
    Delete,
    Secure,
    Trash,
}

impl Action {
    pub const ALL: [Self; 3] = [Self::Delete, Self::Secure, Self::Trash];
    pub fn label(self) -> &'static str {
        match self {
            Self::Delete => "Delete",
            Self::Secure => "Delete securely",
            Self::Trash => "Move to Trash",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Secure => "secure",
            Self::Trash => "trash",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub tree: Arc<Tree>,
    pub id: Id,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default)]
pub struct Collector {
    pub items: Vec<Candidate>,
}

fn protected(path: &Path) -> bool {
    let home = home();
    if path.parent().is_none() || home.starts_with(path) || !path.is_absolute() {
        return true;
    }
    if [
        "/bin", "/dev", "/etc", "/lib", "/lib64", "/proc", "/sbin", "/sys", "/usr", "/boot",
        "/root",
    ]
    .iter()
    .any(|p| path.starts_with(p))
        || (path.starts_with("/run") && !path.starts_with("/run/media"))
        || (path.starts_with("/var") && !path.starts_with("/var/tmp"))
        || path.iter().any(|p| p == ".snapshots")
    {
        return true;
    }
    [
        "/home",
        "/mnt",
        "/media",
        "/opt",
        "/srv",
        "/tmp",
        "/var/tmp",
        "/run/media",
    ]
    .iter()
    .any(|p| path == Path::new(p))
        || [".ssh", ".gnupg", ".config", ".local", ".local/share"]
            .iter()
            .any(|p| path == home.join(p))
}

pub fn eligible(tree: &Tree, id: Id) -> Result<(), &'static str> {
    if id == ROOT {
        return Err("The scanned folder is protected.");
    }
    let node = tree.node(id);
    if node.incomplete() {
        return Err("Some entries could not be scanned. Choose an accessible item.");
    }
    if node.protected() || protected(&tree.path(id)) {
        return Err("Protected location, mount or special file. Choose an item inside.");
    }
    Ok(())
}

impl Collector {
    pub fn add(&mut self, tree: Arc<Tree>, id: Id) -> Result<(), &'static str> {
        eligible(&tree, id)?;
        let path = tree.path(id);
        if self.items.iter().any(|item| path.starts_with(&item.path)) {
            return Err("Already in the Collector.");
        }
        self.items.retain(|item| !item.path.starts_with(&path));
        self.items.push(Candidate { tree, id, path });
        self.items
            .sort_by_key(|item| std::cmp::Reverse(item.tree.node(item.id).bytes));
        Ok(())
    }

    pub fn total(&self) -> u64 {
        self.items
            .iter()
            .fold(0u64, |n, c| n.saturating_add(c.tree.node(c.id).bytes))
    }

    pub fn index(&self, path: &Path) -> Option<usize> {
        self.items.iter().position(|i| i.path == path)
    }
}

#[derive(Default, Debug)]
pub struct Removal {
    pub action: Action,
    pub bytes_planned: AtomicU64,
    pub bytes_written: AtomicU64,
    pub modifying: AtomicBool,
    pub stopped: AtomicBool,
    pub checked: AtomicU64,
    pub removed: AtomicU64,
}

impl Removal {
    fn check(&self) -> io::Result<()> {
        if self.stopped.load(Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Stopped"));
        }
        Ok(())
    }
}

fn changed() -> io::Error {
    io::Error::other("An item changed since the scan. Rescan before deleting.")
}

fn stamp(fd: impl AsFd) -> io::Result<Stamp> {
    Ok(Stamp::from_stat(&fs::statx(
        fd,
        c"",
        AtFlags::EMPTY_PATH,
        STAT,
    )?))
}

fn parent_fd(item: &Candidate) -> io::Result<OwnedFd> {
    eligible(&item.tree, item.id).map_err(io::Error::other)?;
    if item.path != item.tree.path(item.id) {
        return Err(changed());
    }
    let parent = item.path.parent().ok_or_else(changed)?;
    let fd = fs::openat2(
        fs::CWD,
        parent,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    if !stamp(&fd)?.same_object(item.tree.node(item.tree.node(item.id).parent).stamp) {
        return Err(changed());
    }
    Ok(fd)
}

// A file can be writable even when its directory forbids unlinking it.
// Check directory permissions for the whole batch before overwriting data.
// Sticky directories add a per-child ownership check.
fn restrict_unlink(dir: &OwnedFd) -> io::Result<bool> {
    fs::accessat(
        dir,
        c".",
        fs::Access::WRITE_OK | fs::Access::EXEC_OK,
        AtFlags::EACCESS,
    )?;
    let st = fs::statx(dir, c"", AtFlags::EMPTY_PATH, STAT)?;
    if st
        .stx_attributes
        .intersects(fs::StatxAttributes::IMMUTABLE | fs::StatxAttributes::APPEND)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "This folder does not allow removal.",
        ));
    }
    let uid = rustix::process::geteuid().as_raw();
    Ok(st.stx_mode & 0o1000 != 0 && uid != 0 && st.stx_uid != uid)
}

struct Frame {
    fd: OwnedFd,
    id: Id,
    next: usize,
    sticky: bool,
}

type Links = HashMap<(u32, u64), i64>;

/// Verify first, then do a separate, revalidated post-order traversal. Holding
/// each parent descriptor pins traversal to the checked directory. If another
/// program creates a new entry, rmdir fails instead of removing that entry.
fn visit(
    item: &Candidate,
    remove: bool,
    progress: &Removal,
    links: &mut Links,
    at: &mut Id,
) -> io::Result<()> {
    let tree = &item.tree;
    let top = parent_fd(item)?;
    let sticky = restrict_unlink(&top)?;
    let mut wipe = if progress.action == Action::Secure {
        Some(secure::Overwrite::new(item, progress)?)
    } else {
        None
    };
    let mut stack: Vec<Frame> = vec![];
    let mut next = Some(item.id);
    loop {
        progress.check()?;
        if let Some(id) = next.take() {
            *at = id;
            let parent = stack.last().map_or(&top, |frame| &frame.fd);
            let node = tree.node(id);
            let name = tree.name(id);
            let mut expected = node.stamp;
            let key = (expected.dev, expected.inode);
            if node.hard_linked()
                && let Some(&changed) = links.get(&key)
            {
                expected.changed = changed;
            }
            let current = fs::statx(parent, name, NOFOLLOW, STAT)?;
            if node.protected() || expected != Stamp::from_stat(&current) {
                return Err(changed());
            }
            if stack.last().map_or(sticky, |frame| frame.sticky)
                && current.stx_uid != rustix::process::geteuid().as_raw()
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "The folder only allows the owner to remove this entry.",
                ));
            }
            if !remove {
                progress.checked.fetch_add(1, Relaxed);
            }
            match node.kind {
                Kind::Directory => {
                    let fd = fs::openat2(
                        parent,
                        name,
                        READDIR,
                        Mode::empty(),
                        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
                    )?;
                    if stamp(&fd)? != expected {
                        return Err(changed());
                    }
                    // Trash moves the selected entry as a unit. It needs no
                    // write permission inside the folder being moved.
                    let sticky = progress.action != Action::Trash
                        && !tree.children(id).is_empty()
                        && restrict_unlink(&fd)?;
                    stack.push(Frame {
                        fd,
                        id,
                        next: 0,
                        sticky,
                    });
                }
                Kind::File if progress.action == Action::Secure => {
                    wipe.as_mut()
                        .unwrap()
                        .file(parent, name, expected, remove)?;
                }
                Kind::File | Kind::Symlink => {
                    if remove {
                        // Unlinking one hard link changes the ctime of every
                        // remaining name for that inode. Record only our change.
                        let link = if node.hard_linked() {
                            let fd = fs::openat(
                                parent,
                                name,
                                OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                                Mode::empty(),
                            )?;
                            if stamp(&fd)? != expected {
                                return Err(changed());
                            }
                            Some(fd)
                        } else {
                            None
                        };
                        fs::unlinkat(parent, name, AtFlags::empty())?;
                        progress.removed.fetch_add(1, Relaxed);
                        if let Some(fd) = link {
                            links.insert(key, stamp(&fd)?.changed);
                        }
                    }
                }
                _ => return Err(changed()),
            }
        }
        while let Some(frame) = stack.last_mut() {
            progress.check()?;
            if let Some(&id) = tree.children(frame.id).get(frame.next) {
                frame.next += 1;
                next = Some(id);
                break;
            }
            let frame = stack.pop().unwrap();
            *at = frame.id;
            if remove {
                let parent = stack.last().map_or(&top, |ancestor| &ancestor.fd);
                let name = tree.name(frame.id);
                let latest = Stamp::from_stat(&fs::statx(parent, name, NOFOLLOW, STAT)?);
                if !latest.same_object(tree.node(frame.id).stamp) {
                    return Err(changed());
                }
                fs::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
                progress.removed.fetch_add(1, Relaxed);
            }
        }
        if next.is_none() {
            break;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct Failure {
    pub path: PathBuf,
    pub error: io::Error,
}

/// Prepare a complete selection off the UI thread. Failure leaves the
/// existing Collector unchanged. No content is read and no file is modified.
pub fn inspect_drops(
    paths: Vec<PathBuf>,
    apparent: bool,
    progress: &crate::scan::Progress,
) -> Result<Collector, Failure> {
    let mut staged = Collector::default();
    for path in paths {
        if protected(&path) {
            return Err(Failure {
                path,
                error: io::Error::other("Protected location. Choose an item inside."),
            });
        }
        if staged.items.iter().any(|i| path.starts_with(&i.path)) {
            continue;
        }
        let check = || -> io::Result<Arc<Tree>> {
            let tree = crate::scan::dropped(&path, apparent, progress)?;
            if tree.path(1) != path {
                return Err(changed());
            }
            Ok(Arc::new(tree))
        };
        let tree = check().map_err(|error| Failure {
            path: path.clone(),
            error,
        })?;
        staged.add(tree, 1).map_err(|error| Failure {
            path,
            error: io::Error::other(error),
        })?;
    }
    Ok(staged)
}

/// Only invoked by the UI after its cancelable countdown. A failed preflight
/// aborts the entire batch before any mutation. The delete pass stops on error.
pub fn remove_checked(collector: &Collector, progress: &Removal) -> Result<(), Failure> {
    let mut links = Links::new();
    for remove in [false, true] {
        for item in &collector.items {
            let mut at = item.id;
            let result = match (progress.action, remove) {
                (Action::Trash, true) => trash::move_one(item, progress, &mut links),
                (Action::Trash, false) => trash::check(item)
                    .and_then(|_| visit(item, false, progress, &mut links, &mut at)),
                _ => visit(item, remove, progress, &mut links, &mut at),
            };
            result.map_err(|error| Failure {
                path: item.tree.path(at),
                error,
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, scan};
    use std::fs;
    use std::os::unix::fs::symlink;

    fn snapshot(p: &Path) -> Arc<Tree> {
        Arc::new(scan(p, false, &Progress::default()).unwrap())
    }

    #[test]
    fn remove_only_collected_paths_even_when_linked() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("nested");
        fs::create_dir_all(dir.join("sub")).unwrap();
        let safe = temp.path().join("keep");
        fs::write(&safe, "live").unwrap();
        symlink(&safe, dir.join("sub/link")).unwrap();
        fs::write(dir.join("a"), "test").unwrap();
        fs::hard_link(dir.join("a"), dir.join("sub/b")).unwrap();
        let t = snapshot(temp.path());
        let mut c = Collector::default();
        assert!(c.add(t.clone(), ROOT).is_err());
        c.add(t.clone(), t.find(&dir.join("a")).unwrap()).unwrap();
        c.add(t.clone(), t.find(&dir).unwrap()).unwrap();
        assert!(c.add(t.clone(), t.find(&dir.join("sub")).unwrap()).is_err());
        assert_eq!(c.items.len(), 1);
        assert!(dir.exists());
        let r = Removal::default();
        remove_checked(&c, &r).unwrap();
        assert!(!dir.exists());
        assert_eq!(r.removed.load(Relaxed), 5);
        assert_eq!(fs::read_to_string(safe).unwrap(), "live");
    }

    #[test]
    fn changed_file_blocks_entire_preflight() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::write(&a, [1; 65536]).unwrap();
        fs::write(&b, "old").unwrap();
        let tree = snapshot(tmp.path());
        let mut c = Collector::default();
        c.add(tree.clone(), tree.find(&a).unwrap()).unwrap();
        c.add(tree.clone(), tree.find(&b).unwrap()).unwrap();
        fs::rename(&b, tmp.path().join("old")).unwrap();
        fs::write(&b, "new").unwrap();
        assert!(remove_checked(&c, &Removal::default()).is_err());
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn swapped_parent_symlink_is_never_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let before = tmp.path().join("parent");
        let after = tmp.path().join("moved");
        fs::create_dir(&before).unwrap();
        fs::write(before.join("file"), "keep").unwrap();
        let tree = snapshot(tmp.path());
        let mut c = Collector::default();
        c.add(tree.clone(), tree.find(&before.join("file")).unwrap())
            .unwrap();
        fs::rename(&before, &after).unwrap();
        symlink(&after, &before).unwrap();
        assert!(remove_checked(&c, &Removal::default()).is_err());
        assert!(after.join("file").exists());
    }

    #[test]
    fn cancelled_delete_is_inert() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("file");
        fs::write(&path, "test").unwrap();
        let t = snapshot(tmp.path());
        let mut c = Collector::default();
        c.add(t.clone(), t.find(&path).unwrap()).unwrap();
        let p = Removal::default();
        p.stopped.store(true, Relaxed);
        assert!(remove_checked(&c, &p).is_err());
        assert!(path.exists());
        assert!(protected(Path::new("/usr/bin")));
        assert!(protected(&home()));
    }
}
