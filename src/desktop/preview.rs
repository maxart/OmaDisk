use crate::{
    cleanup::Candidate,
    disk::{self, number, size},
    scan::{Kind, STAT, Stamp},
};
use gtk::{gdk, gio, glib, prelude::*};
use rustix::fs::{self, AtFlags, Mode, OFlags, ResolveFlags};
use std::{
    fs::File,
    io::{Read, Seek},
    os::fd::AsRawFd,
    process::Command,
};

enum Content {
    Text(String),
    Image(Vec<u8>),
    Video(File),
    Info(String),
}

fn inspect(c: &Candidate) -> Result<Content, String> {
    let tree = &c.tree;
    let n = tree.node(c.id);
    if n.dir() {
        let mut list = String::new();
        for &id in tree.children(c.id).iter().take(100) {
            let child = tree.node(id);
            let name = tree.label(id);
            list.push_str(&format!(
                "{:>10}    {name}{}\n",
                size(child.bytes),
                if child.dir() { "/" } else { "" }
            ));
        }
        if tree.children(c.id).len() > 100 {
            list.push_str("\nShowing the largest 100 items.");
        }
        if list.is_empty() {
            list.push_str(if n.incomplete() {
                "This directory was inaccessible."
            } else {
                "Empty directory"
            });
        }
        return Ok(Content::Text(list));
    }
    if n.read_only() {
        return Ok(Content::Info("Administrator scan · metadata only".into()));
    }
    if n.kind == Kind::Symlink {
        let target = std::fs::read_link(&c.path).map_err(|e| e.to_string())?;
        return Ok(Content::Info(format!(
            "Symbolic link to {}",
            disk::display_name(target.as_os_str())
        )));
    }
    if n.kind != Kind::File {
        return Ok(Content::Info("This entry cannot be previewed.".into()));
    }
    let fd = fs::openat2(
        fs::CWD,
        &c.path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .map_err(|e| e.to_string())?;
    let info = fs::statx(&fd, c"", AtFlags::EMPTY_PATH, STAT).map_err(|e| e.to_string())?;
    if Stamp::from_stat(&info) != n.stamp {
        return Err("File changed. Rescan to review the current version.".into());
    }
    let mut f = File::from(fd);
    let ext = c
        .path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        "mp4"
            | "m4v"
            | "mkv"
            | "webm"
            | "avi"
            | "mov"
            | "ogv"
            | "mp3"
            | "wav"
            | "ogg"
            | "flac"
            | "m4a"
            | "opus"
    ) {
        return Ok(Content::Video(f));
    }
    if matches!(
        ext.as_str(),
        "png" | "bmp" | "gif" | "jpg" | "jpeg" | "webp" | "avif" | "tiff" | "tif" | "heic" | "qoi"
    ) {
        let path = format!("/proc/self/fd/{}", f.as_raw_fd());
        let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 1280, 900, true)
            .map_err(|e| e.to_string())?;
        return pixbuf
            .save_to_bufferv("png", &[])
            .map(Content::Image)
            .map_err(|e| e.to_string());
    }
    if ext == "pdf" && info.stx_size < 512 * 1024 * 1024 {
        let output = Command::new("pdftoppm")
            .args([
                "-png",
                "-singlefile",
                "-f",
                "1",
                "-l",
                "1",
                "-scale-to",
                "1152",
                "-",
            ])
            .stdin(f)
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.success() && !output.stdout.is_empty() {
            return Ok(Content::Image(output.stdout));
        }
        return Err("Could not preview the first page of this PDF.".into());
    }
    const LIMIT: u64 = 64 * 1024;
    let mut data = vec![];
    f.rewind().map_err(|e| e.to_string())?;
    f.take(LIMIT)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if !data.contains(&0)
        && std::str::from_utf8(&data)
            .err()
            .is_none_or(|e| e.error_len().is_none())
    {
        let mut s = String::from_utf8_lossy(&data).into_owned();
        if s.is_empty() {
            s.push_str("Empty file");
        }
        if info.stx_size > LIMIT {
            s.push_str("\n\n[Preview limited to 64 KiB]");
        }
        return Ok(Content::Text(s));
    }
    let desc = if ext.is_empty() {
        "Binary file".to_owned()
    } else {
        format!("{} file", ext.to_uppercase())
    };
    Ok(Content::Info(format!(
        "{desc}\n{} logical bytes\n{} allocated on disk\n{} hard link(s)",
        number(info.stx_size),
        size(info.stx_blocks * 512),
        info.stx_nlink
    )))
}

/// `btrfs filesystem du -s --raw` emits three byte counts followed by a
/// potentially non-UTF-8 path. Only the numeric prefix is machine data.
fn extent_counts(stdout: &[u8]) -> Option<[u64; 3]> {
    let mut rows = stdout.split(|&b| b == b'\n');
    rows.next()?;
    let mut values = rows
        .next()?
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty());
    let mut take = || std::str::from_utf8(values.next()?).ok()?.parse().ok();
    Some([take()?, take()?, take()?])
}

fn sharing(window: &gtk::Window, header: &gtk::HeaderBar, body: &gtk::Box, path: &std::path::Path) {
    use gio::SubprocessFlags as F;
    use std::{cell::RefCell, rc::Rc};
    let button = gtk::Button::with_label("Check shared space");
    button.set_tooltip_text(Some(
        "Inspect Btrfs extents, including shared blocks. This may take time for folders.",
    ));
    let detail = gtk::Label::builder()
        .wrap(true)
        .selectable(true)
        .visible(false)
        .build();
    body.append(&detail);
    header.pack_start(&button);
    let active = Rc::new(RefCell::new(None::<gio::Subprocess>));
    let job = active.clone();
    window.connect_hide(move |_| {
        if let Some(child) = job.take() {
            child.force_exit();
        }
    });
    let path = path.to_owned();
    button.connect_clicked(move |btn| {
        detail.set_visible(true);
        if let Some(child) = active.take() {
            child.force_exit();
            btn.set_label("Check shared space");
            detail.set_visible(false);
            return;
        }
        let command = gio::Subprocess::newv(
            &[
                "btrfs".as_ref(),
                "filesystem".as_ref(),
                "du".as_ref(),
                "-s".as_ref(),
                "--raw".as_ref(),
                "--".as_ref(),
                path.as_os_str(),
            ],
            F::STDOUT_PIPE | F::STDERR_SILENCE,
        );
        let Ok(child) = command else {
            detail.set_text("The shared space check needs btrfs-progs.");
            return;
        };
        active.replace(Some(child.clone()));
        btn.set_label("Stop checking");
        detail.set_text("Checking shared blocks…");
        let job = active.clone();
        let label = detail.clone();
        let button = btn.downgrade();
        glib::spawn_future_local(async move {
            let output = child.communicate_future(None).await;
            if job.borrow().as_ref() != Some(&child) {
                return;
            }
            job.take();
            let Some(button) = button.upgrade() else {
                return;
            };
            button.set_label("Check shared space");
            if let Ok((Some(stdout), _)) = output
                && child.is_successful()
                && let Some([total, exclusive, shared]) = extent_counts(&stdout)
            {
                label.set_text(&format!(
                    "{} in extents   ·   {} exclusive   ·   {} shared\n\
                     Actual space freed may differ due to hard links and compression.",
                    size(total),
                    size(exclusive),
                    size(shared),
                ));
            } else {
                label.set_text("Btrfs could not read all extents. Check access and rescan.");
            }
        });
    });
}

pub(super) fn show(parent: &gtk::Window, c: Candidate) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    for setter in [
        gtk::Box::set_margin_start,
        gtk::Box::set_margin_end,
        gtk::Box::set_margin_top,
        gtk::Box::set_margin_bottom,
    ] {
        setter(&body, 14);
    }
    let n = c.tree.node(c.id);
    let subtitle = if n.dir() {
        format!("{} files · {}", number(n.files as u64), size(n.bytes))
    } else if let Some(owner) = c.tree.clone_owner(c.id) {
        format!(
            "Full clone · {} counted under {}",
            size(c.tree.node(owner).bytes),
            c.tree.label(owner)
        )
    } else {
        size(n.bytes)
    };
    let label = gtk::Label::builder()
        .label(format!(
            "{}    ·    {subtitle}",
            disk::display_name(c.path.as_os_str())
        ))
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .selectable(true)
        .build();
    label.add_css_class("dim-label");
    let loading = gtk::Spinner::builder()
        .spinning(true)
        .vexpand(true)
        .valign(gtk::Align::Center)
        .build();
    body.append(&loading);
    body.append(&label);
    let (window, header) = super::appearance::dialog(parent, &c.tree.label(c.id), 700, 484, &body);
    if !n.read_only() && matches!(n.kind, Kind::Directory | Kind::File) {
        let open = gtk::Button::with_label(if parent.width() < 540 {
            "Open"
        } else if n.dir() {
            "Open folder"
        } else {
            "Open with default app"
        });
        let uri = gio::File::for_path(&c.path).uri();
        let detail = label.clone();
        open.connect_clicked(move |_| {
            let detail = detail.clone();
            gio::AppInfo::launch_default_for_uri_async(
                &uri,
                None::<&gio::AppLaunchContext>,
                None::<&gio::Cancellable>,
                move |outcome| {
                    if let Err(e) = outcome {
                        detail.set_text(e.message());
                    }
                },
            );
        });
        header.pack_end(&open);
        if disk::Mount::at(&c.path).is_some_and(|m| m.kind == "btrfs") {
            sharing(&window, &header, &body, &c.path);
        }
    }
    let keys = gtk::EventControllerKey::new();
    let close = window.downgrade();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, _| {
        if matches!(key, gdk::Key::space | gdk::Key::Escape) {
            if let Some(w) = close.upgrade() {
                w.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    window.present();
    let weak = window.downgrade();
    glib::spawn_future_local(async move {
        let content = gio::spawn_blocking(move || inspect(&c))
            .await
            .unwrap_or_else(|_| Err("Preview could not be read.".into()))
            .unwrap_or_else(Content::Info);
        let Some(_win) = weak.upgrade() else {
            return;
        };
        body.remove(&loading);
        let widget: gtk::Widget = match content {
            Content::Image(bytes) => {
                match gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) {
                    Ok(texture) => {
                        let picture = gtk::Picture::for_paintable(&texture);
                        picture.set_can_shrink(true);
                        picture.upcast()
                    }
                    Err(e) => gtk::Label::new(Some(e.message())).upcast(),
                }
            }
            Content::Video(file) => {
                let path = format!("/proc/self/fd/{}", file.as_raw_fd());
                let video = gtk::Video::for_filename(Some(path));
                video.set_autoplay(false);
                video.connect_destroy(move |_| {
                    let _keep_open = &file;
                });
                if let Some(stream) = video.media_stream() {
                    stream.connect_error_notify(move |s| {
                        if let Some(e) = s.error() {
                            label.set_text(e.message());
                        }
                    });
                }
                video.upcast()
            }
            Content::Text(text) => {
                let view = gtk::TextView::builder()
                    .editable(false)
                    .cursor_visible(false)
                    .monospace(true)
                    .top_margin(12)
                    .left_margin(15)
                    .right_margin(15)
                    .bottom_margin(12)
                    .wrap_mode(gtk::WrapMode::WordChar)
                    .build();
                view.buffer().set_text(&text);
                gtk::ScrolledWindow::builder().child(&view).build().upcast()
            }
            Content::Info(msg) => gtk::Label::builder()
                .label(msg)
                .wrap(true)
                .selectable(true)
                .build()
                .upcast(),
        };
        widget.set_vexpand(true);
        body.prepend(&widget);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{self, Progress};
    use std::sync::Arc;
    #[test]
    fn shared_extents_only_parse_raw_counts() {
        assert_eq!(
            extent_counts(
                b" Total Exclusive Set shared Filename\n 12345  4096   8192    photo\xff\n1 2 3\n"
            ),
            Some([12345, 4096, 8192])
        );
        assert_eq!(extent_counts(b"no access\n"), None);
        assert_eq!(extent_counts(b"header\n   4KiB  4KiB 0  folder"), None);
    }
    #[test]
    fn bounded_read_and_replacement_rejection() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("notes");
        std::fs::write(&path, vec![b'a'; 100_000]).unwrap();
        let tree = Arc::new(scan::scan(root.path(), false, &Progress::default()).unwrap());
        let c = Candidate {
            id: tree.find(&path).unwrap(),
            tree,
            path,
        };
        let Content::Text(t) = inspect(&c).unwrap() else {
            panic!()
        };
        assert!(t.contains("limited") && t.len() < 66_000);
        std::fs::rename(&c.path, root.path().join("old")).unwrap();
        std::fs::write(&c.path, b"new data").unwrap();
        assert!(inspect(&c).is_err());
    }
}
