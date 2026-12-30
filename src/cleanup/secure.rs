//! Best-effort per-file overwriting. Never claims to sanitize the device,
//! snapshots, a remapped flash block, the journal or another replica.
use super::*;
use rustix::fs::{FileType, FlockOperation, SeekFrom};
use std::{ffi::OsStr, fs::File, os::unix::fs::FileExt};

pub(super) struct Overwrite<'a> {
    buffer: Vec<u8>,
    cow: bool,
    progress: &'a Removal,
}

fn data_ranges(
    file: &File,
    len: u64,
    mut visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    // Never turn a sparse multi-terabyte image into a dense file. If a
    // filesystem cannot enumerate data ranges, fail without unlinking.
    let mut cursor = 0;
    while cursor < len {
        let begin = match fs::seek(file, SeekFrom::Data(cursor)) {
            Ok(pos) => pos,
            Err(rustix::io::Errno::NXIO) => break,
            Err(_) => {
                return Err(io::Error::other(
                    "This disk cannot report data ranges for overwriting.",
                ));
            }
        };
        let end = fs::seek(file, SeekFrom::Hole(begin))?.min(len);
        if begin < cursor || end <= begin {
            return Err(changed());
        }
        visit(begin, end)?;
        cursor = end;
    }
    Ok(())
}

impl<'a> Overwrite<'a> {
    pub(super) fn new(item: &Candidate, progress: &'a Removal) -> io::Result<Self> {
        let mount = crate::disk::Mount::at(&item.path)
            .ok_or_else(|| io::Error::other("Could not identify the local filesystem."))?;
        if mount.remote() || mount.read_only {
            return Err(io::Error::other(
                "Secure deletion requires a writable local filesystem.",
            ));
        }
        Ok(Self {
            buffer: vec![],
            cow: matches!(
                mount.kind.as_str(),
                "btrfs" | "zfs" | "bcachefs" | "overlay" | "xfs" | "tmpfs"
            ),
            progress,
        })
    }

    pub(super) fn file(
        &mut self,
        parent: &OwnedFd,
        name: &OsStr,
        expected: Stamp,
        commit: bool,
    ) -> io::Result<()> {
        let fd = fs::openat2(
            parent,
            name,
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH | ResolveFlags::NO_XDEV,
        )?;
        let file = File::from(fd);
        fs::flock(&file, FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| io::Error::other("A file is in use or cannot be locked."))?;
        let info = fs::statx(&file, c"", AtFlags::EMPTY_PATH, STAT)?;
        if Stamp::from_stat(&info) != expected
            || FileType::from_raw_mode(info.stx_mode.into()) != FileType::RegularFile
        {
            return Err(changed());
        }
        if info.stx_nlink != 1 {
            return Err(io::Error::other(
                "A file has hard links. Overwriting would change the other copies.",
            ));
        }
        let len = info.stx_size;
        let mut payload = 0u64;
        data_ranges(&file, len, |begin, end| {
            payload += end - begin;
            self.progress.check()
        })?;
        if self.cow && payload > 0 {
            // New extents may have to coexist with all old ones until sync.
            let stat = fs::fstatvfs(&file)?;
            if stat.f_bavail.saturating_mul(stat.f_frsize) < payload.saturating_add(4 * 1024 * 1024)
            {
                return Err(io::Error::other(
                    "Insufficient free space for a copy-on-write overwrite.",
                ));
            }
        }
        if !commit {
            self.progress.bytes_planned.fetch_add(payload, Relaxed);
            return Ok(());
        }
        self.progress.check()?;
        if stamp(&file)? != expected {
            return Err(changed());
        }
        if self.buffer.is_empty() {
            self.buffer.resize(256 * 1024, 0);
        }
        // Finish a file already in progress before honoring Stop. A partial
        // overwrite is destructive even if the pathname still exists.
        let mut written = 0;
        data_ranges(&file, len, |mut offset, end| {
            while offset < end {
                let n = (end - offset).min(self.buffer.len() as u64) as usize;
                let block = &mut self.buffer[..n];
                getrandom::fill(block).map_err(|_| io::Error::other("Random data unavailable."))?;
                self.progress.modifying.store(true, Relaxed);
                file.write_all_at(block, offset)?;
                offset += n as u64;
                written += n as u64;
                self.progress.bytes_written.fetch_add(n as u64, Relaxed);
            }
            Ok(())
        })?;
        if written != payload {
            return Err(changed());
        }
        file.sync_all()?;
        let after = fs::statx(&file, c"", AtFlags::EMPTY_PATH, STAT)?;
        if !expected.same_object(Stamp::from_stat(&after))
            || after.stx_nlink != 1
            || after.stx_size != len
            || Stamp::from_stat(&after)
                != Stamp::from_stat(&fs::statx(parent, name, NOFOLLOW, STAT)?)
        {
            return Err(changed());
        }
        fs::unlinkat(parent, name, AtFlags::empty())?;
        self.progress.removed.fetch_add(1, Relaxed);
        self.progress.modifying.store(false, Relaxed);
        Ok(())
    }
}
