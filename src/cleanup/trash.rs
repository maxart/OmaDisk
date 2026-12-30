//! GIO implements the freedesktop Trash protocol including volume selection,
//! collision-safe naming and restoration information. Never fall back to unlink.
use super::*;
use gtk::{gio, prelude::*};

pub(super) fn check(item: &Candidate) -> io::Result<()> {
    let trash = crate::disk::trash();
    let own = format!(".Trash-{}", rustix::process::getuid().as_raw());
    if item.path.starts_with(&trash)
        || trash.starts_with(&item.path)
        || item
            .path
            .iter()
            .any(|part| part == ".Trash" || part == own.as_str())
    {
        return Err(io::Error::other(
            "Already in Trash or contains the Trash folder.",
        ));
    }
    let file = gio::File::for_path(&item.path);
    let attr = gio::FILE_ATTRIBUTE_ACCESS_CAN_TRASH;
    let info = file
        .query_info(
            attr,
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            None::<&gio::Cancellable>,
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
    if info.has_attribute(attr) && !info.boolean(attr) {
        return Err(io::Error::other("Trash is unavailable for this item."));
    }
    Ok(())
}

pub(super) fn move_one(item: &Candidate, progress: &Removal, links: &mut Links) -> io::Result<()> {
    progress.check()?;
    let parent = parent_fd(item)?;
    let node = item.tree.node(item.id);
    let name = item.tree.name(item.id);
    let mut expected = node.stamp;
    let key = (expected.dev, expected.inode);
    if node.hard_linked()
        && let Some(&v) = links.get(&key)
    {
        expected.changed = v;
    }
    let fd = fs::openat(
        &parent,
        name,
        OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    if stamp(&fd)? != expected {
        return Err(changed());
    }
    gio::File::for_path(&item.path)
        .trash(None::<&gio::Cancellable>)
        .map_err(|e| io::Error::other(e.to_string()))?;
    progress.removed.fetch_add(1, Relaxed);
    if node.hard_linked() {
        links.insert(key, stamp(&fd)?.changed);
    }
    Ok(())
}
