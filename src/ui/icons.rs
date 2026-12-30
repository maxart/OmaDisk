//! GTK resolves symbolic icon names against the user's current icon theme.
//! Cache only alpha masks so palette changes and hover colors need no reload.
use super::paint::Paint;
use crate::map::Color;
use cairo::{Context, Format, ImageSurface};
use gtk::{gdk, prelude::*};
use std::{cell::RefCell, collections::HashMap};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Icon {
    Drive,
    System,
    Removable,
    Network,
    Remote,
    Home,
    Folder,
    OpenFolder,
    Back,
    Forward,
    Down,
    Up,
    Refresh,
    Settings,
    Remove,
    Copy,
    Terminal,
    Preview,
    Cancel,
    Close,
    Star,
    StarOutline,
    Add,
    Trash,
    Wipe,
    Check,
    Info,
    Warning,
    Sidebar,
    Find,
    Display,
    Keyboard,
    More,
    File,
}

impl Icon {
    fn name(self) -> &'static str {
        use Icon::*;
        match self {
            Drive => "devices/drive-harddisk-symbolic",
            System => "devices/drive-harddisk-system-symbolic",
            Removable => "devices/drive-removable-media-symbolic",
            Network => "places/network-workgroup-symbolic",
            Remote => "places/network-server-symbolic",
            Home => "places/user-home-symbolic",
            Folder => "places/folder-symbolic",
            OpenFolder => "status/folder-open-symbolic",
            Back => "actions/go-previous-symbolic",
            Forward => "actions/go-next-symbolic",
            Down => "actions/go-down-symbolic",
            Up => "actions/go-up-symbolic",
            Refresh => "actions/view-refresh-symbolic",
            Settings => "legacy/emblem-system-symbolic",
            Remove => "actions/list-remove-symbolic",
            Copy => "actions/edit-copy-symbolic",
            Terminal => "legacy/utilities-terminal-symbolic",
            Preview => "actions/view-reveal-symbolic",
            Cancel => "actions/process-stop-symbolic",
            Close => "ui/window-close-symbolic",
            Star => "status/starred-symbolic",
            StarOutline => "status/non-starred-symbolic",
            Add => "actions/list-add-symbolic",
            Trash => "places/user-trash-symbolic",
            Wipe => "status/security-high-symbolic",
            Check => "actions/object-select-symbolic",
            Info => "actions/help-about-symbolic",
            Warning => "status/dialog-warning-symbolic",
            Sidebar => "actions/sidebar-show-symbolic",
            Find => "actions/edit-find-symbolic",
            Display => "devices/video-display-symbolic",
            Keyboard => "devices/input-keyboard-symbolic",
            More => "actions/view-more-horizontal-symbolic",
            File => "mimetypes/text-x-generic-symbolic",
        }
    }

    fn mask(self, pixels: i32) -> Option<ImageSurface> {
        let surface = ImageSurface::create(Format::A8, pixels, pixels).ok()?;
        let cr = Context::new(&surface).ok()?;
        let path = self.name();
        if gtk::is_initialized_main_thread()
            && let Some(display) = gdk::Display::default()
        {
            let theme = gtk::IconTheme::for_display(&display);
            let (_, name) = path.split_once('/')?;
            if theme.has_icon(name) {
                let paintable = theme.lookup_icon(
                    name,
                    &[],
                    pixels,
                    1,
                    gtk::TextDirection::Ltr,
                    gtk::IconLookupFlags::FORCE_SYMBOLIC,
                );
                let snapshot = gtk::Snapshot::new();
                let size = f64::from(pixels);
                paintable.snapshot_symbolic(&snapshot, size, size, &[gdk::RGBA::WHITE; 4]);
                if let Some(node) = snapshot.to_node() {
                    node.draw(&cr);
                    return Some(surface);
                }
            }
        }
        // Fall back to the system icon files when no display is available.
        let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(
            format!("/usr/share/icons/Adwaita/symbolic/{path}.svg"),
            pixels,
            pixels,
            true,
        )
        .ok()?;
        cr.set_source_pixbuf(&pixbuf, 0., 0.);
        cr.paint().ok()?;
        Some(surface)
    }
}

#[derive(Default)]
pub(super) struct Icons(RefCell<HashMap<(Icon, i32), Option<ImageSurface>>>);

impl Icons {
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
    pub fn draw(
        &self,
        p: &Paint,
        icon: Icon,
        center: (f64, f64),
        size: f64,
        color: Color,
        density: f64,
    ) {
        let px = (size * density).round().clamp(1., 160.) as i32;
        let mut cache = self.0.borrow_mut();
        let Some(mask) = cache.entry((icon, px)).or_insert_with(|| icon.mask(px)) else {
            return;
        };
        let step = size / f64::from(px);
        let left = |c: f64| ((c - size * 0.5) * density).round() / density;
        let _ = p.cr.save();
        p.cr.translate(left(center.0), left(center.1));
        p.cr.scale(step, step);
        p.ink(color, 1.);
        let _ = p.cr.mask_surface(mask, 0., 0.);
        let _ = p.cr.restore();
    }
}
