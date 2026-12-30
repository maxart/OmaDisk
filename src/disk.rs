//! Linux mount discovery and capacity accounting.
use rustix::fs::statvfs;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default)]
pub struct Space {
    pub total: u64,
    pub free: u64,
    pub available: u64,
}

impl Space {
    pub fn read(path: &Path) -> Option<Self> {
        let stat = statvfs(path).ok()?;
        let block = stat.f_frsize;
        let total = stat.f_blocks.saturating_mul(block);
        let free = stat.f_bfree.saturating_mul(block).min(total);
        (total > 0).then_some(Self {
            total,
            free,
            available: stat.f_bavail.saturating_mul(block).min(free),
        })
    }

    pub fn used(self) -> u64 {
        self.total.saturating_sub(self.free)
    }
}

#[derive(Clone, Debug)]
pub struct Mount {
    pub id: u64,
    pub path: PathBuf,
    pub kind: String,
    pub source: String,
    pub read_only: bool,
    device: String,
    root: PathBuf,
}

fn decode(bytes: &[u8]) -> PathBuf {
    let mut s = bytes;
    let mut buf = Vec::with_capacity(s.len());
    while !s.is_empty() {
        if s.len() >= 4 && s[0] == b'\\' && s[1..4].iter().all(|v| (b'0'..=b'7').contains(v)) {
            buf.push((s[1] - b'0') * 64 + (s[2] - b'0') * 8 + (s[3] - b'0'));
            s = &s[4..];
        } else {
            buf.push(s[0]);
            s = &s[1..];
        }
    }
    OsString::from_vec(buf).into()
}

fn mount(line: &[u8]) -> Option<Mount> {
    let mut parts = line.split(|&c| c == b' ');
    let id = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    let device = std::str::from_utf8(parts.nth(1)?).ok()?.to_owned();
    let root = decode(parts.next()?);
    let path = decode(parts.next()?);
    let read_only = parts.next()?.split(|&c| c == b',').any(|v| v == b"ro");
    parts.find(|&s| s == b"-")?;
    let kind = std::str::from_utf8(parts.next()?).ok()?.to_owned();
    let source = decode(parts.next()?).to_string_lossy().into_owned();
    Some(Mount {
        id,
        path,
        kind,
        source,
        read_only,
        device,
        root,
    })
}

impl Mount {
    pub fn all() -> Vec<Self> {
        std::fs::read("/proc/self/mountinfo")
            .unwrap_or_default()
            .split(|&c| c == b'\n')
            .filter_map(mount)
            .collect()
    }

    pub fn at(path: &Path) -> Option<Self> {
        Self::all()
            .into_iter()
            .filter(|m| path.starts_with(&m.path))
            .max_by_key(|m| m.path.as_os_str().len())
    }

    /// Partition queues live on the parent disk. Use the block source for
    /// Btrfs subvolumes whose mountinfo device has a synthetic minor number.
    pub fn rotational_drive(&self) -> Option<PathBuf> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        if !self.source.starts_with("/dev/") || self.remote() {
            return None;
        }
        let stat = std::fs::metadata(&self.source).ok()?;
        if !stat.file_type().is_block_device() {
            return None;
        }
        let dev = stat.rdev();
        let path = Path::new("/sys/dev/block")
            .join(format!(
                "{}:{}",
                rustix::fs::major(dev),
                rustix::fs::minor(dev)
            ))
            .canonicalize()
            .ok()?;
        for dir in path.ancestors().take(2) {
            if let Ok(flag) = std::fs::read_to_string(dir.join("queue/rotational")) {
                return (flag.trim() == "1").then(|| dir.to_path_buf());
            }
        }
        None
    }

    pub fn remote(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "cifs" | "nfs" | "nfs4" | "smb3" | "9p" | "ceph" | "davfs"
        ) || self.kind.starts_with("fuse.")
    }

    pub fn is_volume(&self) -> bool {
        self.path == Path::new("/")
            || (!matches!(
                self.kind.as_str(),
                "fuse.portal" | "fuse.gvfsd-fuse" | "fusectl"
            ) && (self.source.starts_with("/dev/") || self.remote() || self.kind == "zfs")
                && !self.path.starts_with("/proc")
                && !self.path.starts_with("/sys")
                && !self.path.starts_with("/dev")
                && (!self.path.starts_with("/run/user") || self.remote()))
    }

    pub fn same_pool(&self, other: &Self) -> bool {
        self.kind == "btrfs" && self.device == other.device && self.source == other.source
    }

    /// A second mount of a subtree in its original location is still part of
    /// that tree. A bind to another location would double-count the subtree.
    pub fn in_place(&self, child: &Self) -> bool {
        child.device == self.device
            && child
                .path
                .strip_prefix(&self.path)
                .is_ok_and(|rel| self.root.join(rel) == child.root)
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn title(path: &Path) -> String {
    if path == Path::new("/") {
        return "Omarchy".into();
    }
    display_name(path.file_name().unwrap_or(path.as_os_str()))
}

/// Preserve the true bytes on disk, but never let a filename change the
/// direction of a size label, insert new rows, or masquerade as another file.
pub fn display_name(name: &OsStr) -> String {
    let mut out = String::new();
    for chunk in name.as_bytes().utf8_chunks() {
        for ch in chunk.valid().chars() {
            if ch.is_control()
                || matches!(ch, '\\' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
            {
                out.extend(ch.escape_default());
            } else {
                out.push(ch);
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

pub fn size_parts(bytes: u64) -> (String, &'static str) {
    let units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let mut n = bytes as f64;
    let mut unit = 0;
    while n >= 999.95 && unit + 1 < units.len() {
        n /= 1000.;
        unit += 1;
    }
    let mut value = format!("{n:.1}");
    if value.ends_with(".0") {
        value.truncate(value.len() - 2);
    }
    (value, units[unit])
}

pub fn size(bytes: u64) -> String {
    let (n, u) = size_parts(bytes);
    format!("{n} {u}")
}

pub fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn trash() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
        .join("Trash")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mounts() {
        let a = mount(br"10 1 0:32 /@ / rw xxx:8 - btrfs /dev/root rw").unwrap();
        let b = mount(br"12 10 0:32 /@home /home rw - btrfs /dev/root rw").unwrap();
        let c = mount(br"13 12 0:32 /@home/a\040b /home/a\040b ro - btrfs /dev/root rw").unwrap();
        assert_eq!(c.path, Path::new("/home/a b"));
        assert!(c.read_only && b.in_place(&c) && a.same_pool(&b) && !a.in_place(&b));
    }

    #[test]
    fn labels() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1024), "1 KB");
        assert_eq!(size(999_998), "1 MB");
        assert_eq!(size(3_800_000_000), "3.8 GB");
        assert_eq!(number(12_345_678), "12,345,678");
        assert_eq!(display_name(OsStr::from_bytes(b"hi\n\xff")), "hi\\n\\xff");
    }
}
