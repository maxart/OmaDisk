//! Explicit, metadata-only elevation for gaps in an otherwise normal scan.
//! The GUI, preview and deletion code never run with elevated credentials.
//! No script, user-supplied expression or filename is a command argument.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

const FORMAT: &str = r"%d:%D:%i:%n:%b:%s:%y:%f\0";
fn malformed() -> io::Error {
    io::Error::other("Restricted folder changed or returned incomplete metadata. Rescan the disk.")
}

fn parse(tree: &mut Tree, ids: &[Id], progress: &Progress, stream: impl BufRead) -> io::Result<()> {
    let mut roots = ids.iter().copied();
    let mut stack: Vec<Id> = vec![];
    let mut lines = stream.split(0);
    let parse = |v: &[u8]| {
        std::str::from_utf8(v)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(malformed)
    };
    for row in &mut lines {
        progress.check()?;
        let row = row?;
        let mut cols = row.splitn(8, |&v| v == b':');
        let mut next = || cols.next().ok_or_else(malformed);
        let depth = usize::try_from(parse(next()?)?).map_err(|_| malformed())?;
        let dev = u32::try_from(parse(next()?)?).map_err(|_| malformed())?;
        let inode = parse(next()?)?;
        let links = parse(next()?)?;
        let blocks = parse(next()?)?;
        let len = parse(next()?)?;
        let kind = match next()? {
            b"d" => Kind::Directory,
            b"f" => Kind::File,
            b"l" => Kind::Symlink,
            _ => Kind::Special,
        };
        let name = next()?;
        if depth > stack.len() || name.len() > u16::MAX as usize || name.is_empty() {
            return Err(malformed());
        }
        stack.truncate(depth);
        let bytes = if tree.apparent {
            if kind == Kind::Directory { 0 } else { len }
        } else {
            blocks.saturating_mul(512)
        };
        let flags = ELEVATED
            | if kind != Kind::Directory && links > 1 {
                MULTIPLE
            } else {
                0
            };
        let mut n = Node {
            stamp: Stamp {
                dev,
                inode,
                ..Default::default()
            },
            bytes,
            kind,
            flags,
            files: u32::from(kind != Kind::Directory),
            ..Default::default()
        };
        let id = if depth == 0 {
            let id = roots.next().ok_or_else(malformed)?;
            let original = *tree.node(id);
            if original.stamp.dev != dev
                || original.stamp.inode != inode
                || kind != Kind::Directory
                || (id != ROOT && tree.name(id).as_bytes() != name)
            {
                return Err(malformed());
            }
            n.stamp = original.stamp;
            n.parent = original.parent;
            n.name = original.name;
            n.len = original.len;
            n.flags |= original.flags & BOUNDARY;
            tree.nodes[id as usize] = n;
            tree.issues = tree.issues.saturating_sub(1);
            id
        } else {
            if matches!(name, b"." | b"..")
                || name.contains(&b'/')
                || tree.count() >= Id::MAX as usize
                || tree.names.len() + name.len() > u32::MAX as usize
            {
                return Err(malformed());
            }
            tree.nodes.try_reserve(1).map_err(|_| index_full())?;
            tree.names
                .try_reserve(name.len())
                .map_err(|_| index_full())?;
            let parent = *stack.last().ok_or_else(malformed)?;
            let folder = tree.node(parent);
            if !folder.dir() {
                return Err(malformed());
            }
            n.stamp.mount = folder.stamp.mount;
            if dev != folder.stamp.dev {
                n.kind = Kind::Mount;
                n.bytes = 0;
                n.files = 0;
                n.flags |= BOUNDARY;
                tree.omitted_mounts += 1;
            }
            n.parent = parent;
            n.name = tree.names.len() as u32;
            n.len = name.len() as u16;
            tree.names.extend_from_slice(name);
            let id = tree.count() as Id;
            tree.nodes.push(n);
            progress.entries.fetch_add(1, Relaxed);
            progress.bytes.fetch_add(n.bytes, Relaxed);
            id
        };
        stack.push(id);
    }
    if roots.next().is_some() {
        return Err(malformed());
    }
    Ok(())
}

pub(super) fn fill(tree: &mut Tree, progress: &Progress) -> io::Result<()> {
    if tree.issues == 0 {
        return Ok(());
    }
    // Only ask about directories we could stat but could not open. Avoid
    // duplicating any partially enumerated directory.
    let mut ids = vec![];
    let mut partial = std::collections::HashSet::new();
    for (i, n) in tree.nodes.iter().enumerate() {
        if n.dir() && n.incomplete() {
            ids.push(i as Id);
        }
        if i > 0 && tree.node(n.parent).incomplete() {
            partial.insert(n.parent);
        }
    }
    ids.retain(|i| !partial.contains(i));
    if ids.is_empty() {
        return Ok(());
    }
    let paths: Vec<_> = ids.iter().map(|&i| tree.path(i)).collect();
    progress.check()?;
    let mut cmd = Command::new("/usr/bin/pkexec");
    cmd.args(["--disable-internal-agent", "/usr/bin/find"]);
    run(&mut cmd, tree, &ids, paths, progress)
}

fn run(
    cmd: &mut Command,
    tree: &mut Tree,
    ids: &[Id],
    paths: Vec<PathBuf>,
    progress: &Progress,
) -> io::Result<()> {
    let mut child = cmd
        .args(["-P", "-files0-from", "-", "-xdev", "-printf", FORMAT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    progress.authorizing.store(true, Relaxed);
    let (parsed, written) = std::thread::scope(|scope| {
        // A pipe can fill in either direction when thousands of items are
        // inaccessible. Drain stdout while feeding the NUL-delimited roots.
        let writer = scope.spawn(move || -> io::Result<()> {
            for p in paths {
                progress.check()?;
                input.write_all(p.as_os_str().as_bytes())?;
                input.write_all(&[0])?;
            }
            Ok(())
        });
        let result = parse(tree, ids, progress, BufReader::with_capacity(65536, stdout));
        if result.is_err() {
            let _ = child.kill();
        }
        (result, writer.join().unwrap_or_else(|_| Err(malformed())))
    });
    progress.authorizing.store(false, Relaxed);
    let status = child.wait()?;
    progress.check()?;
    if !status.success() {
        return Err(io::Error::other(
            "Restricted scan canceled or access denied.",
        ));
    }
    parsed?;
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_without_elevation_is_read_only_and_byte_safe() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test:\n-");
        let leaf = path.join(OsStr::from_bytes(b" a:\xff -name"));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(&leaf, [3; 8123]).unwrap();
        std::os::unix::fs::symlink(temp.path(), path.join("link")).unwrap();
        let expected = scan(temp.path(), true, &Progress::default()).unwrap();
        let mut root = *expected.node(ROOT);
        root.flags |= INCOMPLETE;
        root.bytes = 0;
        root.count = 0;
        root.files = 0;
        let mut tree = Tree {
            path: temp.path().to_path_buf(),
            apparent: true,
            issues: 1,
            nodes: vec![root],
            ..Tree::default()
        };
        let progress = Progress::default();
        run(
            &mut Command::new("/usr/bin/find"),
            &mut tree,
            &[ROOT],
            vec![temp.path().into()],
            &progress,
        )
        .unwrap();
        tree.finish(&progress).unwrap();
        assert_eq!(tree.node(ROOT).bytes, expected.node(ROOT).bytes);
        assert_eq!(tree.count(), expected.count());
        assert_eq!(tree.issues, 0);
        assert_eq!(tree.admin_count, 4);
        let i = tree.find(&leaf).unwrap();
        assert_eq!(tree.node(i).bytes, 8123);
        assert!(crate::cleanup::eligible(&tree, i).is_err());
    }
}
