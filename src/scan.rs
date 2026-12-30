//! Parallel, metadata-only disk snapshots. IDs index compact flat arenas.
//! Nodes are appended after their parents, so one reverse pass computes
//! totals without recursive reductions or a lock per directory entry.
use crate::disk::{Mount, Space, display_name, title};
use rayon::prelude::*;
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, RawDir, ResolveFlags, Statx, StatxFlags};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

mod access;
mod clones;
pub use clones::Clones;

pub type Id = u32;
pub const ROOT: Id = 0;
const BATCH: usize = 2048;

fn index_full() -> io::Error {
    io::Error::other("Scan index full. Choose a smaller folder.")
}

// The address space of a 32-bit process can fill before we run out of IDs.
// Reserve the large arenas fallibly instead of aborting the whole application.
fn arena<T>(len: usize) -> io::Result<Vec<T>> {
    let mut entries = Vec::new();
    entries.try_reserve_exact(len).map_err(|_| index_full())?;
    Ok(entries)
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Kind {
    Directory,
    #[default]
    File,
    Symlink,
    Special,
    Restricted,
    Mount,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub inode: u64,
    pub changed: i64,
    pub dev: u32,
    pub mount: u32,
}

impl Stamp {
    pub fn from_stat(st: &Statx) -> Self {
        Self {
            inode: st.stx_ino,
            changed: st
                .stx_ctime
                .tv_sec
                .wrapping_mul(1_000_000_000)
                .wrapping_add(i64::from(st.stx_ctime.tv_nsec)),
            dev: fs::makedev(st.stx_dev_major, st.stx_dev_minor) as u32,
            mount: st.stx_mnt_id as u32,
        }
    }

    pub fn same_object(self, other: Self) -> bool {
        self.inode == other.inode && self.dev == other.dev && self.mount == other.mount
    }
}

const INCOMPLETE: u8 = 1;
const MULTIPLE: u8 = 2;
const DUPLICATE: u8 = 4;
const BOUNDARY: u8 = 8;
const PROTECTED: u8 = 16;
const CHILD_INCOMPLETE: u8 = 32;
const CHILD_PROTECTED: u8 = 64;
const ELEVATED: u8 = 128;

#[derive(Clone, Copy, Default, Debug)]
pub struct Node {
    pub stamp: Stamp,
    pub bytes: u64,
    pub parent: Id,
    pub files: u32,
    start: u32,
    count: u32,
    name: u32,
    len: u16,
    pub kind: Kind,
    flags: u8,
}

impl Node {
    pub fn dir(&self) -> bool {
        self.kind == Kind::Directory
    }

    pub fn incomplete(&self) -> bool {
        self.flags & (INCOMPLETE | CHILD_INCOMPLETE) != 0
    }

    pub fn unreadable(&self) -> bool {
        self.flags & INCOMPLETE != 0
    }
    pub fn duplicate(&self) -> bool {
        self.flags & DUPLICATE != 0
    }

    pub fn hard_linked(&self) -> bool {
        self.flags & MULTIPLE != 0
    }

    pub fn read_only(&self) -> bool {
        self.flags & ELEVATED != 0
    }
    pub fn protected(&self) -> bool {
        self.flags
            & (INCOMPLETE | BOUNDARY | PROTECTED | CHILD_INCOMPLETE | CHILD_PROTECTED | ELEVATED)
            != 0
    }

    fn from_stat(s: &Statx, parent: Id, apparent: bool) -> Self {
        let mut flags = 0;
        let kind = match FileType::from_raw_mode(u32::from(s.stx_mode)) {
            FileType::Directory => Kind::Directory,
            FileType::RegularFile => Kind::File,
            FileType::Symlink => Kind::Symlink,
            _ => Kind::Special,
        };
        if kind != Kind::Directory && s.stx_nlink > 1 {
            flags |= MULTIPLE;
        }
        if kind == Kind::Special
            || s.stx_attributes
                .intersects(fs::StatxAttributes::IMMUTABLE | fs::StatxAttributes::APPEND)
        {
            flags |= PROTECTED;
        }
        let bytes = if apparent {
            if kind == Kind::Directory {
                0
            } else {
                s.stx_size
            }
        } else {
            s.stx_blocks.saturating_mul(512)
        };
        Self {
            stamp: Stamp::from_stat(s),
            bytes,
            parent,
            kind,
            flags,
            files: u32::from(kind != Kind::Directory),
            ..Self::default()
        }
    }
}

#[derive(Debug, Default)]
pub struct Tree {
    pub path: PathBuf,
    pub label: String,
    pub space: Option<Space>,
    pub is_volume: bool,
    pub apparent: bool,
    pub elapsed: Duration,
    pub issues: u64,
    pub admin_count: u64,
    pub omitted_mounts: u64,
    pub hardlinks: u64,
    pub clones: Option<Clones>,
    nodes: Vec<Node>,
    names: Vec<u8>,
    order: Vec<Id>,
}

impl Tree {
    #[inline]
    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id as usize]
    }

    #[inline]
    pub fn children(&self, id: Id) -> &[Id] {
        let n = self.node(id);
        &self.order[n.start as usize..(n.start + n.count) as usize]
    }

    pub fn count(&self) -> usize {
        self.nodes.len()
    }

    pub fn memory(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>()
            + self.names.capacity()
            + self.order.capacity() * size_of::<Id>()
    }

    pub fn name(&self, id: Id) -> &OsStr {
        let n = self.node(id);
        OsStr::from_bytes(&self.names[n.name as usize..n.name as usize + n.len as usize])
    }

    pub fn label(&self, id: Id) -> String {
        if id == ROOT {
            self.label.clone()
        } else {
            display_name(self.name(id))
        }
    }

    pub fn chain(&self, mut id: Id) -> Vec<Id> {
        let mut v = vec![id];
        while id != ROOT {
            id = self.node(id).parent;
            v.push(id);
        }
        v.reverse();
        v
    }

    pub fn under(&self, mut id: Id, ancestor: Id) -> bool {
        while id > ancestor {
            id = self.node(id).parent;
        }
        id == ancestor
    }

    pub fn path(&self, id: Id) -> PathBuf {
        let mut path = self.path.clone();
        for i in self.chain(id).into_iter().skip(1) {
            path.push(self.name(i));
        }
        path
    }

    pub fn find(&self, path: &Path) -> Option<Id> {
        let mut id = ROOT;
        for part in path.strip_prefix(&self.path).ok()?.iter() {
            id = *self.children(id).iter().find(|&&i| self.name(i) == part)?;
        }
        Some(id)
    }

    pub fn clone_owner(&self, id: Id) -> Option<Id> {
        self.clones.as_ref()?.owners.get(&id).copied()
    }

    pub fn exceeds_volume_usage(&self) -> bool {
        self.is_volume
            && !self.apparent
            && self.space.is_some_and(|s| self.node(ROOT).bytes > s.used())
    }

    pub fn hidden(&self) -> u64 {
        if self.is_volume && !self.apparent {
            self.space
                .map_or(0, |s| s.used().saturating_sub(self.node(ROOT).bytes))
        } else {
            0
        }
    }

    // Recover this entry's own contribution before rebuilding aggregate
    // statistics. Descendant flags must not linger after a partial refresh.
    fn standalone(&self, id: Id) -> Node {
        let mut n = *self.node(id);
        if n.dir() {
            for &child in self.children(id) {
                n.bytes = n.bytes.saturating_sub(self.node(child).bytes);
            }
            n.files = 0;
        }
        n.flags &= !(CHILD_INCOMPLETE | CHILD_PROTECTED | DUPLICATE);
        n.start = 0;
        n.count = 0;
        n
    }

    pub fn rescan(&self, id: Id, progress: &Progress) -> io::Result<Self> {
        let start = Instant::now();
        if id as usize >= self.count() || !self.node(id).dir() || self.node(id).read_only() {
            return Err(io::Error::other("Select a real folder to refresh."));
        }
        // Reflink owners can change anywhere on the volume. Recheck the
        // whole source when entering or leaving full-clone accounting.
        if id == ROOT || self.clones.is_some() || progress.look_for_clones {
            return scan(&self.path, self.apparent, progress);
        }
        let path = self.path(id);
        let fresh = scan(&path, self.apparent, progress)?;
        if fresh.path != path || !fresh.node(ROOT).stamp.same_object(self.node(id).stamp) {
            return Err(io::Error::other("This folder moved. Rescan the disk."));
        }
        progress.check()?;
        // A replacement snapshot is prepared off the UI thread. The previous
        // arena remains immutable for the Collector and in-flight previews.
        // Parent IDs always precede child IDs, even for parallel scans.
        let mut ids = arena(self.count())?;
        let mut kept = 0usize;
        let mut names = 0usize;
        let mut links = HashMap::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if i & 16383 == 0 {
                progress.check()?;
            }
            if n.hard_linked() && !n.duplicate() {
                links.insert((n.stamp.dev, n.stamp.inode), n.bytes);
            }
            if n.parent == id || (i > 0 && ids[n.parent as usize] == Id::MAX) {
                ids.push(Id::MAX);
            } else {
                ids.push(kept as Id);
                kept += 1;
                names += n.len as usize;
            }
        }
        let count = kept + fresh.count() - 1;
        let name_len = names + fresh.names.len();
        if count > Id::MAX as usize || name_len > u32::MAX as usize {
            return Err(index_full());
        }
        for n in &fresh.nodes {
            if n.hard_linked() && !n.duplicate() {
                links.insert((n.stamp.dev, n.stamp.inode), n.bytes);
            }
        }
        let mut result = Self {
            path: self.path.clone(),
            label: self.label.clone(),
            is_volume: self.is_volume,
            space: fresh.space,
            apparent: self.apparent,
            nodes: arena(count)?,
            names: arena(name_len)?,
            ..Self::default()
        };
        let mut append = |mut n: Node, name: &[u8]| {
            if n.hard_linked()
                && let Some(bytes) = links.get(&(n.stamp.dev, n.stamp.inode))
            {
                n.bytes = *bytes;
            }
            result.issues += u64::from(n.incomplete());
            result.omitted_mounts += u64::from(n.kind == Kind::Mount);
            n.name = result.names.len() as u32;
            n.len = name.len() as u16;
            result.names.extend_from_slice(name);
            result.nodes.push(n);
        };
        for (i, &remapped) in ids.iter().enumerate() {
            if i & 16383 == 0 {
                progress.check()?;
            }
            if remapped == Id::MAX {
                continue;
            }
            let old = self.node(i as Id);
            let mut n = if i == id as usize {
                let mut n = fresh.standalone(ROOT);
                n.flags |= old.flags & BOUNDARY;
                n
            } else {
                self.standalone(i as Id)
            };
            n.parent = ids[old.parent as usize];
            append(n, self.name(i as Id).as_bytes());
        }
        for i in 1..fresh.count() {
            if i & 16383 == 0 {
                progress.check()?;
            }
            let mut n = fresh.standalone(i as Id);
            n.parent = if n.parent == ROOT {
                ids[id as usize]
            } else {
                (kept - 1 + n.parent as usize) as Id
            };
            append(n, fresh.name(i as Id).as_bytes());
        }
        drop(links);
        drop(ids);
        drop(fresh);
        pool().install(|| result.finish(progress))?;
        result.elapsed = start.elapsed();
        Ok(result)
    }

    fn finish(&mut self, progress: &Progress) -> io::Result<()> {
        let mut links = HashMap::new();
        for i in 0..self.nodes.len() {
            if i & 16383 == 0 {
                progress.check()?;
            }
            let n = &self.nodes[i];
            self.admin_count += u64::from(n.read_only());
            if n.hard_linked() {
                // Choose the same name regardless of worker scheduling.
                let id = i as Id;
                let key = (n.stamp.dev, n.stamp.inode);
                if let Some(&previous) = links.get(&key) {
                    let earlier = if n.parent == self.node(previous).parent {
                        self.name(id) < self.name(previous)
                    } else {
                        self.path(id) < self.path(previous)
                    };
                    let duplicate = if earlier {
                        links.insert(key, id);
                        previous
                    } else {
                        id
                    };
                    let node = &mut self.nodes[duplicate as usize];
                    node.flags |= DUPLICATE;
                    node.bytes = 0;
                    self.hardlinks += 1;
                } else {
                    links.insert(key, id);
                }
            }
        }
        drop(links);
        if self.clones.is_some() {
            clones::account(self, progress)?;
        }
        for i in (1..self.nodes.len()).rev() {
            // A selected ancestor must never recursively remove Snapper's
            // snapshot store, even if it is a regular directory here.
            if self.nodes[i].dir() && self.nodes[i].len == 10 && self.name(i as Id) == ".snapshots"
            {
                self.nodes[i].flags |= PROTECTED;
            }
            let n = self.nodes[i];
            let parent = &mut self.nodes[n.parent as usize];
            parent.bytes = parent.bytes.saturating_add(n.bytes);
            parent.count += 1;
            parent.files = parent.files.saturating_add(n.files);
            if n.incomplete() {
                parent.flags |= CHILD_INCOMPLETE;
            }
            if n.protected() {
                parent.flags |= CHILD_PROTECTED;
            }
        }
        let child_count = self.nodes.len() - 1;
        self.order
            .try_reserve_exact(child_count)
            .map_err(|_| index_full())?;
        self.order.resize(child_count, 0);
        let mut offset = 0;
        for n in &mut self.nodes {
            n.start = offset;
            offset += n.count;
            n.count = 0;
        }
        for i in 1..self.nodes.len() {
            let pid = self.nodes[i].parent;
            let parent = &mut self.nodes[pid as usize];
            self.order[(parent.start + parent.count) as usize] = i as Id;
            parent.count += 1;
        }
        let nodes = &self.nodes;
        let names = &self.names;
        let key = |i: Id| {
            let n = &nodes[i as usize];
            (
                std::cmp::Reverse(n.bytes),
                &names[n.name as usize..n.name as usize + n.len as usize],
            )
        };
        for (i, n) in nodes.iter().enumerate() {
            if i & 16383 == 0 {
                progress.check()?;
            }
            if n.count < 2 {
                continue;
            }
            let range = &mut self.order[n.start as usize..(n.start + n.count) as usize];
            if range.len() >= 32_768 {
                range.par_sort_unstable_by_key(|&i| key(i));
            } else {
                range.sort_unstable_by_key(|&i| key(i));
            }
        }
        Ok(())
    }
}

#[derive(Default, Debug)]
pub struct Progress {
    pub look_for_clones: bool,
    pub checking_clones: AtomicBool,
    pub inspected: AtomicU64,
    pub entries: AtomicU64,
    pub bytes: AtomicU64,
    pub waiting: AtomicBool,
    pub authorizing: AtomicBool,
    pub sorting: AtomicBool,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn stop(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub fn check(&self) -> io::Result<()> {
        if self.cancel.load(Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Scan stopped"));
        }
        Ok(())
    }
}

pub fn worker_count() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 12))
}

// Permit simultaneous independent scans while serializing jobs on the same
// spinning drive. The guard releases the queue on error or cancellation too.
struct DriveSlot(PathBuf);
static BUSY_DISKS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static RELEASED: std::sync::Condvar = std::sync::Condvar::new();
impl DriveSlot {
    fn acquire(path: PathBuf, progress: &Progress) -> io::Result<Self> {
        let mut jobs = BUSY_DISKS.lock().unwrap();
        while jobs.contains(&path) {
            progress.waiting.store(true, Relaxed);
            jobs = RELEASED
                .wait_timeout(jobs, Duration::from_millis(120))
                .unwrap()
                .0;
            progress.check()?;
        }
        progress.waiting.store(false, Relaxed);
        jobs.push(path.clone());
        Ok(Self(path))
    }
}
impl Drop for DriveSlot {
    fn drop(&mut self) {
        BUSY_DISKS.lock().unwrap().retain(|p| *p != self.0);
        RELEASED.notify_all();
    }
}

fn pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("oma-scan-{i}"))
            .num_threads(worker_count())
            .build()
            .expect("Cannot start scan workers")
    })
}

#[derive(Default)]
struct Batch {
    entries: Vec<Node>,
    names: Vec<u8>,
    bytes: u64,
    errors: u64,
    mounts: u64,
}

impl Batch {
    fn add(&mut self, mut n: Node, name: &[u8]) {
        n.name = self.names.len() as u32;
        n.len = name.len() as u16;
        self.bytes = self.bytes.saturating_add(n.bytes);
        self.entries.push(n);
        self.names.extend_from_slice(name);
    }
}

struct Walk<'a> {
    tree: Mutex<Tree>,
    progress: &'a Progress,
    apparent: bool,
    mounts: Vec<u64>,
    overflowing: AtomicBool,
}

pub const STAT: StatxFlags = StatxFlags::BASIC_STATS.union(StatxFlags::MNT_ID);
pub const NOFOLLOW: AtFlags = AtFlags::SYMLINK_NOFOLLOW.union(AtFlags::NO_AUTOMOUNT);
pub const READDIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);

impl Walk<'_> {
    fn flush<'s>(&'s self, scope: &rayon::Scope<'s>, path: &Path, batch: &mut Batch) {
        if batch.entries.is_empty() {
            return;
        }
        let mut tree = self.tree.lock().unwrap();
        let first = tree.nodes.len();
        if first + batch.entries.len() > Id::MAX as usize
            || tree.names.len() + batch.names.len() > u32::MAX as usize
            || tree.nodes.try_reserve(batch.entries.len()).is_err()
            || tree.names.try_reserve(batch.names.len()).is_err()
        {
            self.overflowing.store(true, Relaxed);
            self.progress.stop();
            return;
        }
        let offset = tree.names.len() as u32;
        tree.names.extend_from_slice(&batch.names);
        tree.nodes.extend_from_slice(&batch.entries);
        for n in &mut tree.nodes[first..] {
            n.name += offset;
        }
        tree.issues += batch.errors;
        tree.omitted_mounts += batch.mounts;
        drop(tree);
        self.progress
            .entries
            .fetch_add(batch.entries.len() as u64, Relaxed);
        self.progress.bytes.fetch_add(batch.bytes, Relaxed);
        for (i, n) in batch.entries.iter().enumerate() {
            if !n.dir() {
                continue;
            }
            let id = (first + i) as Id;
            let child = path.join(OsStr::from_bytes(
                &batch.names[n.name as usize..n.name as usize + n.len as usize],
            ));
            let stamp = n.stamp;
            scope.spawn(move |s| self.visit(s, child, id, stamp));
        }
        batch.entries.clear();
        batch.names.clear();
        batch.bytes = 0;
        batch.errors = 0;
        batch.mounts = 0;
    }

    fn visit<'s>(&'s self, scope: &rayon::Scope<'s>, path: PathBuf, id: Id, stamp: Stamp) {
        if self.progress.cancel.load(Relaxed) {
            return;
        }
        let failure = || {
            let mut tree = self.tree.lock().unwrap();
            tree.nodes[id as usize].flags |= INCOMPLETE;
            tree.issues += 1;
        };
        let Ok(fd) = fs::openat2(
            fs::CWD,
            path.as_path(),
            READDIR,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        ) else {
            failure();
            return;
        };
        let Ok(me) = fs::statx(&fd, c"", AtFlags::EMPTY_PATH, STAT) else {
            failure();
            return;
        };
        if !stamp.same_object(Stamp::from_stat(&me)) {
            failure();
            return;
        }
        thread_local! {
            static SCRATCH: RefCell<Batch> = RefCell::new(Batch::default());
        }
        let mut batch = SCRATCH.take();
        let mut buffer = [std::mem::MaybeUninit::uninit(); 32768];
        let mut dir = RawDir::new(&fd, &mut buffer);
        while let Some(item) = dir.next() {
            if self.progress.cancel.load(Relaxed) {
                return;
            }
            let Ok(item) = item else {
                failure();
                break;
            };
            let name = item.file_name();
            let bytes = name.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            let n = match fs::statx(&fd, name, NOFOLLOW, STAT) {
                Ok(s) => {
                    let mut n = Node::from_stat(&s, id, self.apparent);
                    if s.stx_mnt_id != me.stx_mnt_id || n.stamp.dev != stamp.dev {
                        n.flags |= BOUNDARY;
                        if s.stx_mnt_id == me.stx_mnt_id || !self.mounts.contains(&s.stx_mnt_id) {
                            n.kind = Kind::Mount;
                            n.bytes = 0;
                            n.files = 0;
                            batch.mounts += 1;
                        }
                    }
                    n
                }
                Err(_) => {
                    batch.errors += 1;
                    Node {
                        parent: id,
                        kind: Kind::Restricted,
                        flags: INCOMPLETE,
                        ..Node::default()
                    }
                }
            };
            batch.add(n, bytes);
            if batch.entries.len() == BATCH {
                self.flush(scope, &path, &mut batch);
            }
        }
        self.flush(scope, &path, &mut batch);
        if !self.overflowing.load(Relaxed) {
            SCRATCH.set(batch);
        }
    }
}

/// Only traverse mounted subvolumes belonging to the selected disk. A
/// folder scan stays on its mount, except for transparent in-place binds.
pub fn scan(path: &Path, apparent: bool, progress: &Progress) -> io::Result<Tree> {
    scan_inner(path, apparent, progress, Scope::Folder)
}

/// Called only by an explicit per-source request from the local UI.
pub fn scan_restricted(path: &Path, apparent: bool, progress: &Progress) -> io::Result<Tree> {
    scan_inner(path, apparent, progress, Scope::Restricted)
}

/// A file manager drop into the Collector needs the parent identity and
/// exactly one entry, never a scan of its siblings. Retain a final symlink as
/// a link. Reject paths that change meaning through a symlinked parent.
pub(crate) fn dropped(path: &Path, apparent: bool, progress: &Progress) -> io::Result<Tree> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(io::Error::other("Choose a file or folder inside a disk."));
    }
    scan_inner(path, apparent, progress, Scope::Entry)
}

#[derive(PartialEq)]
enum Scope {
    Folder,
    Restricted,
    Entry,
}

fn scan_inner(path: &Path, apparent: bool, progress: &Progress, mode: Scope) -> io::Result<Tree> {
    let started = Instant::now();
    progress.check()?;
    let inspect_restricted = mode == Scope::Restricted;
    let (path, leaf) = if mode == Scope::Entry {
        (path.parent().unwrap().to_owned(), path.file_name())
    } else {
        (path.canonicalize()?, None)
    };
    let fd = fs::openat2(
        fs::CWD,
        &path,
        if mode != Scope::Folder {
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC
        } else {
            READDIR
        },
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    let stat = fs::statx(&fd, c"", AtFlags::EMPTY_PATH, STAT)?;
    let mounts = Mount::all();
    let point = mounts.iter().find(|m| m.id == stat.stx_mnt_id);
    // Remote and FUSE mounts can report zero blocks for real, nonempty
    // files. Logical sizes also avoid implying a local allocation estimate.
    let apparent = apparent || point.is_some_and(Mount::remote);
    let root = Node::from_stat(&stat, ROOT, apparent);
    if inspect_restricted && !point.is_some_and(|m| m.is_volume() && !m.remote()) {
        return Err(io::Error::other(
            "Administrator inspection is available only on local disks.",
        ));
    }
    let _slot = point
        .and_then(Mount::rotational_drive)
        .map(|disk| DriveSlot::acquire(disk, progress))
        .transpose()?;
    let is_volume = leaf.is_none()
        && point.is_some_and(|m| {
            m.path == path
                && m.is_volume()
                && !mounts
                    .iter()
                    .any(|other| other.id != m.id && other.in_place(m))
        });
    let mut allowed = vec![stat.stx_mnt_id];
    if let Some(base) = point {
        for m in &mounts {
            if m.path.starts_with(&path)
                && (base.in_place(m) || (is_volume && path == Path::new("/") && base.same_pool(m)))
            {
                allowed.push(m.id);
            }
        }
    }
    let mut tree = Tree {
        label: title(&path),
        path: path.clone(),
        is_volume,
        apparent,
        nodes: vec![root],
        clones: (progress.look_for_clones
            && leaf.is_none()
            && !apparent
            && point.is_some_and(|m| matches!(m.kind.as_str(), "btrfs" | "xfs")))
        .then(Clones::default),
        ..Tree::default()
    };
    let (start, entry) = if let Some(name) = leaf {
        let st = fs::statx(&fd, name, NOFOLLOW, STAT)?;
        let mut n = Node::from_stat(&st, ROOT, apparent);
        if st.stx_mnt_id != stat.stx_mnt_id || n.stamp.dev != root.stamp.dev {
            return Err(io::Error::other("Mount points cannot enter the Collector."));
        }
        tree.names.extend_from_slice(name.as_bytes());
        n.len = name
            .len()
            .try_into()
            .map_err(|_| io::Error::other("Name too long"))?;
        tree.nodes.push(n);
        progress.entries.fetch_add(1, Relaxed);
        (path.join(name), 1)
    } else {
        (path, ROOT)
    };
    let entry_node = *tree.node(entry);
    let walk = Walk {
        tree: Mutex::new(tree),
        progress,
        apparent,
        mounts: allowed,
        overflowing: AtomicBool::new(false),
    };
    if entry_node.dir() {
        pool().scope(|s| walk.visit(s, start, entry, entry_node.stamp));
    }
    if walk.overflowing.load(Relaxed) {
        return Err(index_full());
    }
    progress.check()?;
    let mut tree = walk.tree.into_inner().unwrap();
    if inspect_restricted {
        access::fill(&mut tree, progress)?;
    }
    progress.sorting.store(true, Relaxed);
    pool().install(|| tree.finish(progress))?;
    if leaf.is_none() {
        tree.space = Space::read(&tree.path);
    }
    tree.elapsed = started.elapsed();
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn apparent_and_allocated_match_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = root.join("sparse");
        let link = root.join("link");
        std::fs::File::create(&file)
            .unwrap()
            .set_len(1 << 34)
            .unwrap();
        symlink(root, &link).unwrap();
        std::fs::hard_link(&file, root.join(".second")).unwrap();
        let expected = [root, &file, &link]
            .iter()
            .map(|p| p.symlink_metadata().unwrap().blocks() * 512)
            .sum::<u64>();
        let physical = scan(root, false, &Progress::default()).unwrap();
        assert_eq!(physical.count(), 4);
        assert_eq!(physical.node(ROOT).bytes, expected);
        assert_eq!(physical.hardlinks, 1);
        let logical = scan(root, true, &Progress::default()).unwrap();
        assert_eq!(
            logical.node(ROOT).bytes,
            (1 << 34) + link.symlink_metadata().unwrap().len()
        );
        assert_eq!(
            logical
                .children(ROOT)
                .iter()
                .filter(|&&i| logical.node(i).duplicate())
                .count(),
            1
        );
        assert!(physical.memory() < 1024);
    }

    #[test]
    fn parallel_visits_keep_their_parent_and_non_utf8_path() {
        let tmp = tempfile::tempdir().unwrap();
        let name = OsString::from_vec(b"bad-\xff".to_vec());
        for i in 0..30 {
            let dir = tmp.path().join(i.to_string());
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join(&name), vec![0; i + 1]).unwrap();
        }
        let tree = scan(tmp.path(), true, &Progress::default()).unwrap();
        assert_eq!(tree.node(ROOT).bytes, 465);
        assert_eq!(tree.count(), 61);
        for (i, &id) in tree.children(ROOT).iter().enumerate() {
            assert_eq!(tree.node(id).bytes, 30 - i as u64);
            let p = tmp.path().join((29 - i).to_string()).join(&name);
            let f = tree.find(&p).unwrap();
            assert_eq!(tree.path(f), p);
            assert_eq!(tree.node(f).parent, id);
        }
    }

    #[test]
    fn oversized_index_returns_an_error() {
        assert_eq!(
            arena::<Node>(usize::MAX).unwrap_err().to_string(),
            index_full().to_string()
        );
    }

    #[test]
    fn limits_and_errors() {
        let p = Progress::default();
        p.stop();
        assert_eq!(
            scan(Path::new("/"), false, &p).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(scan(Path::new("/dev/null"), false, &Progress::default()).is_err());
        assert_eq!(size_of::<Node>(), 56);
    }
}
