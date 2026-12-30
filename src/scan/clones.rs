//! Optional Linux full-reflink accounting. This never reads file contents or
//! physical devices. Only matching, fully shared FIEMAP layouts qualify.
//! Mixed/uncertain layouts are left at their ordinary allocated sizes.
use super::*;
use linux_raw_sys::ioctl::*;
use rustix::{fd::OwnedFd, ioctl};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Debug, Default)]
pub struct Clones {
    /// Secondary names point at the first file in lexical path order.
    pub owners: HashMap<Id, Id>,
    pub bytes: u64,
    pub skipped: u64,
}

const BATCH_SIZE: usize = 32;

#[repr(C)]
#[derive(Default, Copy, Clone, Eq, PartialEq, Hash)]
struct Extent {
    logical: u64,
    physical: u64,
    length: u64,
    reserved64: [u64; 2],
    flags: u32,
    reserved: [u32; 3],
}

// Match the Linux UAPI linux/fiemap.h header plus inline space for the
// variable-length output. No raw pointer or kernel data leaves this module.
#[repr(C)]
#[derive(Default)]
struct Page {
    start: u64,
    length: u64,
    flags: u32,
    mapped: u32,
    count: u32,
    reserved: u32,
    extents: [Extent; BATCH_SIZE],
}
const _: () = assert!(std::mem::offset_of!(Page, extents) == 32 && size_of::<Extent>() == 56);

impl Page {
    fn read(&mut self, fd: &OwnedFd, at: u64) -> io::Result<&[Extent]> {
        self.start = at;
        self.length = u64::MAX - at;
        self.count = BATCH_SIZE as u32;
        self.mapped = 0;
        self.flags = 0;
        // SAFETY: The request carries the fixed FIEMAP opcode for this
        // architecture. Page has the UAPI layout, is fully initialized and
        // owns space for exactly count results throughout this synchronous call.
        unsafe {
            let req = ioctl::Updater::<{ FS_IOC_FIEMAP as ioctl::Opcode }, Page>::new(self);
            ioctl::ioctl(fd, req)?;
        }
        self.extents
            .get(..self.mapped as usize)
            .ok_or_else(unstable)
    }
}

fn unstable() -> io::Error {
    io::Error::other("Extent layout unavailable or changed")
}

fn inspect(tree: &Tree, id: Id) -> io::Result<(OwnedFd, u64)> {
    let fd = fs::openat2(
        fs::CWD,
        tree.path(id),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    let len = verify(tree, id, &fd)?;
    Ok((fd, len))
}

fn verify(tree: &Tree, id: Id, fd: &OwnedFd) -> io::Result<u64> {
    let st = fs::statx(fd, c"", AtFlags::EMPTY_PATH, STAT)?;
    if Stamp::from_stat(&st) != tree.node(id).stamp
        || FileType::from_raw_mode(st.stx_mode.into()) != FileType::RegularFile
    {
        return Err(unstable());
    }
    Ok(st.stx_size)
}

/// A fingerprint only groups candidates. Always compare all extent records
/// again before adjusting sizes. Memory per worker stays bounded even on
/// heavily fragmented disks. No FIEMAP_FLAG_SYNC or file content hashing.
fn signature(tree: &Tree, id: Id, p: &Progress) -> io::Result<Option<(u64, u64)>> {
    let (fd, len) = inspect(tree, id)?;
    if len == 0 {
        return Ok(None);
    }
    let mut page = Page::default();
    let mut hash = DefaultHasher::new();
    let mut at = 0;
    loop {
        p.check()?;
        let entries = page.read(&fd, at)?;
        let last = entries.last().ok_or_else(unstable)?;
        for e in entries {
            if e.flags & (FIEMAP_EXTENT_DELALLOC | FIEMAP_EXTENT_UNKNOWN) != 0 {
                return Err(unstable());
            }
            if e.flags & FIEMAP_EXTENT_SHARED == 0
                || e.physical == 0
                || e.flags & !(FIEMAP_EXTENT_LAST | FIEMAP_EXTENT_SHARED | FIEMAP_EXTENT_ENCODED)
                    != 0
            {
                return Ok(None);
            }
        }
        entries.hash(&mut hash);
        if last.flags & FIEMAP_EXTENT_LAST != 0 {
            break;
        }
        at = last
            .logical
            .checked_add(last.length)
            .filter(|end| *end > at)
            .ok_or_else(unstable)?;
    }
    Ok(Some((len, hash.finish())))
}

fn identical(tree: &Tree, a: Id, b: Id, p: &Progress) -> io::Result<bool> {
    let (fd, len) = inspect(tree, a)?;
    let (fd2, other_len) = inspect(tree, b)?;
    if len != other_len || tree.node(a).bytes != tree.node(b).bytes {
        return Ok(false);
    }
    let mut x = Page::default();
    let mut y = Page::default();
    let mut at = 0;
    loop {
        p.check()?;
        let entries = x.read(&fd, at)?;
        if entries != y.read(&fd2, at)?
            || entries.iter().any(|e| e.flags & FIEMAP_EXTENT_SHARED == 0)
        {
            return Ok(false);
        }
        let last = entries.last().ok_or_else(unstable)?;
        if last.flags & FIEMAP_EXTENT_LAST != 0 {
            break;
        }
        at = last
            .logical
            .checked_add(last.length)
            .filter(|end| *end > at)
            .ok_or_else(unstable)?;
    }
    Ok(verify(tree, a, &fd)? == len && verify(tree, b, &fd2)? == len)
}

pub(super) fn account(tree: &mut Tree, p: &Progress) -> io::Result<()> {
    p.checking_clones.store(true, Relaxed);
    let skipped = AtomicU64::new(0);
    let mut keys: Vec<_> = tree
        .nodes
        .par_iter()
        .enumerate()
        .filter_map(|(i, n)| {
            if n.kind != Kind::File || n.bytes == 0 || n.read_only() || p.cancel.load(Relaxed) {
                return None;
            }
            let result = signature(tree, i as Id, p);
            p.inspected.fetch_add(1, Relaxed);
            match result {
                Ok(key) => key.map(|k| (k, i as Id)),
                Err(_) => {
                    skipped.fetch_add(1, Relaxed);
                    None
                }
            }
        })
        .collect();
    p.check()?;
    keys.par_sort_unstable_by_key(|e| e.0);
    let mut report = Clones::default();
    for group in keys.chunk_by(|a, b| a.0 == b.0) {
        p.check()?;
        if group.len() < 2 {
            continue;
        }
        let owner = group
            .iter()
            .map(|e| e.1)
            .min_by_key(|&i| tree.path(i))
            .unwrap();
        for &(_, id) in group {
            if id == owner {
                continue;
            }
            p.check()?;
            match identical(tree, owner, id, p) {
                Ok(true) => {
                    let n = &mut tree.nodes[id as usize];
                    report.bytes = report.bytes.saturating_add(n.bytes);
                    n.bytes = 0;
                    report.owners.insert(id, owner);
                }
                Ok(false) => {}
                Err(_) => {
                    skipped.fetch_add(1, Relaxed);
                }
            }
        }
    }
    p.check()?;
    report.skipped = skipped.load(Relaxed);
    tree.clones = Some(report);
    p.checking_clones.store(false, Relaxed);
    Ok(())
}
