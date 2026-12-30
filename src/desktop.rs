//! Native Linux window and event bridge. The app model never holds a GTK
//! widget. Only the main context draws, and workers post completed snapshots.
use crate::{cleanup, scan, ui::*};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

mod appearance;
mod preview;
mod reports;

struct Host {
    model: RefCell<App>,
    window: glib::WeakRef<gtk::Window>,
    area: glib::WeakRef<gtk::DrawingArea>,
    ticking: Cell<bool>,
    refreshing: Cell<bool>,
    last_draw: Cell<Instant>,
    preview_style: gtk::CssProvider,
    last_palette: Cell<Option<(crate::map::Theme, crate::theme::Colors, f64, f64)>>,
}

impl Host {
    fn push(self: &Rc<Self>, f: impl FnOnce(&mut App)) {
        f(&mut self.model.borrow_mut());
        self.flush();
    }

    fn flush(self: &Rc<Self>) {
        let Some(area) = self.area.upgrade() else {
            return;
        };
        if self.window.upgrade().is_none() {
            return;
        }
        let css = {
            let model = self.model.borrow();
            let key = (
                model.settings.theme,
                model.colors,
                model.corner(10.),
                model.text_scale,
            );
            (self.last_palette.replace(Some(key)) != Some(key)).then(|| model.preview_css())
        };
        if let Some(css) = css {
            self.preview_style.load_from_string(&css);
        }
        let (active, effects, grabbing, pointed) = {
            let mut model = self.model.borrow_mut();
            let grab = model.drag.as_ref().is_some_and(|d| d.active);
            let pointed = !matches!(model.hover, Target::None | Target::Backdrop);
            (
                model.active(),
                std::mem::take(&mut model.effects),
                grab,
                pointed,
            )
        };
        area.set_cursor_from_name(if grabbing {
            Some("grabbing")
        } else if pointed {
            Some("pointer")
        } else {
            None
        });
        area.queue_draw();
        if active && !self.ticking.replace(true) {
            let host = self.clone();
            area.add_tick_callback(move |area, _| {
                let now = Instant::now();
                let (more, effects, fast) = {
                    let mut model = host.model.borrow_mut();
                    let more = model.tick(now);
                    let fast = model.session().is_some_and(|s| s.animation.is_some())
                        || model.deleting.is_some()
                        || model.switching.is_some()
                        || model.tray_motion.is_some()
                        || model
                            .preferences
                            .as_ref()
                            .is_some_and(|p| p.switch.is_some());
                    (more, std::mem::take(&mut model.effects), fast)
                };
                for effect in effects {
                    host.perform(effect);
                }
                if fast
                    || !more
                    || now.duration_since(host.last_draw.get()) >= Duration::from_millis(66)
                {
                    area.queue_draw();
                    host.last_draw.set(now);
                }
                if more {
                    glib::ControlFlow::Continue
                } else {
                    host.ticking.set(false);
                    glib::ControlFlow::Break
                }
            });
        }
        for effect in effects {
            self.perform(effect);
        }
    }

    fn perform(self: &Rc<Self>, effect: Effect) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let host = self.clone();
        let reveal = matches!(effect, Effect::Reveal(_));
        let admin = matches!(effect, Effect::InspectRestricted(..));
        match effect {
            Effect::Scan(path, job, apparent) | Effect::InspectRestricted(path, job, apparent) => {
                glib::spawn_future_local(async move {
                    let p = path.clone();
                    let j = job.clone();
                    let result = gio::spawn_blocking(move || {
                        let scan_fn = if admin {
                            scan::scan_restricted
                        } else {
                            scan::scan
                        };
                        scan_fn(&p, apparent, &j)
                            .map(Arc::new)
                            .map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|_| Err("The scan worker stopped.".into()));
                    host.push(|a| a.scanned(&path, &job, result));
                });
            }
            Effect::Refresh(path, job, tree, id) => {
                glib::spawn_future_local(async move {
                    let j = job.clone();
                    let result = gio::spawn_blocking(move || {
                        tree.rescan(id, &j).map(Arc::new).map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|_| Err("The scan worker stopped.".into()));
                    host.push(|a| a.scanned(&path, &job, result));
                });
            }
            Effect::Stage(paths, job, apparent) => {
                glib::spawn_future_local(async move {
                    let j = job.clone();
                    let result =
                        gio::spawn_blocking(move || cleanup::inspect_drops(paths, apparent, &j))
                            .await
                            .unwrap_or_else(|_| {
                                Err(cleanup::Failure {
                                    path: "/".into(),
                                    error: std::io::Error::other("The file check stopped."),
                                })
                            });
                    host.push(|a| a.staged(&job, result));
                });
            }
            Effect::Delete(c, p) => {
                glib::spawn_future_local(async move {
                    let res = gio::spawn_blocking(move || cleanup::remove_checked(&c, &p))
                        .await
                        .unwrap_or_else(|_| {
                            Err(cleanup::Failure {
                                path: "/".into(),
                                error: std::io::Error::other("The deletion worker stopped"),
                            })
                        });
                    host.push(|a| a.deleted(res));
                });
            }
            Effect::Check(path, tree, id) => {
                glib::spawn_future_local(async move {
                    let Ok(stale) = gio::spawn_blocking(move || {
                        rustix::fs::statx(rustix::fs::CWD, path, scan::NOFOLLOW, scan::STAT)
                            .map(|s| scan::Stamp::from_stat(&s))
                    })
                    .await
                    else {
                        return;
                    };
                    let changed = match stale {
                        Ok(found) => !found.same_object(tree.node(id).stamp),
                        Err(e) => e == rustix::io::Errno::NOENT,
                    };
                    let mut a = host.model.borrow_mut();
                    if let Some(s) = a.session_mut()
                        && Arc::ptr_eq(&tree, &s.tree)
                    {
                        let redraw = if changed {
                            s.missing.insert(id)
                        } else {
                            s.missing.remove(&id)
                        };
                        if redraw && let Some(area) = host.area.upgrade() {
                            area.queue_draw();
                        }
                    }
                });
            }
            Effect::Copy(p) => {
                win.clipboard().set_text(&p.to_string_lossy());
                self.push(|a| a.notice("Path copied"));
            }
            Effect::Preview(c) => preview::show(&win, c),
            Effect::Pick => {
                let picker = gtk::FileDialog::builder()
                    .title("Scan Folder")
                    .accept_label("Scan")
                    .modal(true)
                    .build();
                picker.select_folder(Some(&win), None::<&gio::Cancellable>, move |result| {
                    match result {
                        Ok(f) => host.push(|a| {
                            if let Some(path) = f.path() {
                                a.close_preferences();
                                a.request(path);
                            } else {
                                a.notice("Mount this location before scanning.");
                            }
                        }),
                        Err(e)
                            if !e.matches(gtk::DialogError::Dismissed)
                                && !e.matches(gtk::DialogError::Cancelled) =>
                        {
                            host.push(|a| a.notice(e.message()))
                        }
                        _ => {}
                    }
                });
            }
            Effect::Reveal(path) | Effect::Open(path) => {
                glib::spawn_future_local(async move {
                    if reveal && show_in_files(&path).await.is_ok() {
                        return;
                    }
                    let path = if reveal {
                        path.parent().unwrap_or(&path)
                    } else {
                        &path
                    };
                    let uri = gio::File::for_path(path).uri();
                    if let Err(e) = gio::AppInfo::launch_default_for_uri_future(
                        &uri,
                        None::<&gio::AppLaunchContext>,
                    )
                    .await
                    {
                        host.push(|a| a.notice(e.message()));
                    }
                });
            }
            Effect::Save(settings) => {
                if let Err(e) = settings.save(&Settings::path()) {
                    self.push(|a| a.notice(format!("Could not save settings — {e}")));
                }
            }
            Effect::OpenTrash | Effect::OpenNetwork => {
                let network = matches!(effect, Effect::OpenNetwork);
                glib::spawn_future_local(async move {
                    if gio::AppInfo::launch_default_for_uri_future(
                        if network { "network:///" } else { "trash:///" },
                        None::<&gio::AppLaunchContext>,
                    )
                    .await
                    .is_err()
                    {
                        host.push(|a| {
                            a.notice(if network {
                                "Open Network in your file manager to connect a drive."
                            } else {
                                "Open Trash in your file manager to review or restore items."
                            })
                        });
                    }
                });
            }
            Effect::Report(tree) => reports::show(&win, tree),
            Effect::Failure(title, detail) => gtk::AlertDialog::builder()
                .message(title)
                .detail(detail)
                .build()
                .show(Some(&win)),
            Effect::Inspector | Effect::Terminal(_) => {
                let terminal = matches!(&effect, Effect::Terminal(_));
                let mut args = Vec::<std::ffi::OsString>::new();
                if let Effect::Terminal(dir) = effect {
                    // The selected path is part of a single option. Never
                    // turn a file name into shell input or a command.
                    args.push(
                        if Path::new("/usr/share/omarchy/bin/omarchy-launch-terminal").is_file() {
                            "/usr/share/omarchy/bin/omarchy-launch-terminal".into()
                        } else {
                            "xdg-terminal-exec".into()
                        },
                    );
                    let mut option = std::ffi::OsString::from("--dir=");
                    option.push(dir);
                    args.push(option);
                } else {
                    args.push("gnome-disks".into());
                }
                let argv = args.iter().map(|s| s.as_os_str()).collect::<Vec<_>>();
                let child = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE);
                glib::spawn_future_local(async move {
                    let msg = if terminal {
                        "Could not open the terminal"
                    } else {
                        "Disks utility unavailable"
                    };
                    let result = match child {
                        Ok(process) => process.wait_check_future().await,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = result {
                        host.push(|a| a.notice(format!("{msg} — {}", e.message())));
                    }
                });
            }
            Effect::Close => win.close(),
        }
    }
}

async fn show_in_files(path: &Path) -> Result<(), glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::Session).await?;
    let uris = vec![gio::File::for_path(path).uri().to_string()];
    bus.call_future(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        "org.freedesktop.FileManager1",
        "ShowItems",
        Some(&(uris, "").to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2500,
    )
    .await?;
    Ok(())
}

fn resize_edge(x: f64, y: f64, w: f64, h: f64) -> Option<gdk::SurfaceEdge> {
    use gdk::SurfaceEdge::*;
    match (x < 4., x > w - 4., y < 4., y > h - 4.) {
        (true, _, true, _) => Some(NorthWest),
        (_, true, true, _) => Some(NorthEast),
        (true, _, _, true) => Some(SouthWest),
        (_, true, _, true) => Some(SouthEast),
        (true, _, _, _) => Some(West),
        (_, true, _, _) => Some(East),
        (_, _, true, _) => Some(North),
        (_, _, _, true) => Some(South),
        _ => None,
    }
}

fn connect_pointer(area: &gtk::DrawingArea, host: &Rc<Host>) {
    area.set_has_tooltip(true);
    let h = host.clone();
    area.connect_query_tooltip(move |_, x, y, keyboard, tip| {
        let app = h.model.borrow();
        if app.overlay.is_some() || app.drag.is_some() {
            return false;
        }
        let target = if keyboard {
            app.selected()
        } else {
            app.target(x as f64, y as f64)
        };
        if let Some(text) = app.hint(target) {
            tip.set_text(Some(&text));
            true
        } else {
            false
        }
    });
    let motion = gtk::EventControllerMotion::new();
    let h = host.clone();
    motion.connect_motion(move |_, x, y| {
        let changed = h.model.borrow_mut().motion(x, y);
        if changed {
            h.flush();
        }
    });
    let h = host.clone();
    motion.connect_leave(move |_| {
        if h.model.borrow().drag.is_none() {
            h.push(|m| m.hover = Target::None);
        }
    });
    area.add_controller(motion);

    let click = gtk::GestureClick::new();
    click.set_button(0);
    let h = host.clone();
    click.connect_pressed(move |click, _, x, y| {
        let button = click.current_button();
        if button != 1 {
            h.push(|m| m.press(x, y, button));
        }
    });
    area.add_controller(click);

    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    let h = host.clone();
    drag.connect_drag_begin(move |gesture, x, y| {
        if let Some(area) = h.area.upgrade() {
            area.grab_focus();
        }
        let (g, hit) = {
            let a = h.model.borrow();
            (a.geometry, a.target(x, y))
        };
        if let Some(win) = h.window.upgrade()
            && let Some(device) = gesture.current_event_device()
            && let Some(surface) = win
                .surface()
                .and_then(|s| s.dynamic_cast::<gdk::Toplevel>().ok())
        {
            if let Some(edge) = resize_edge(x, y, g.width, g.height)
                && !win.is_maximized()
            {
                surface.begin_resize(edge, Some(&device), 1, x, y, gesture.current_event_time());
                return;
            }
            if hit == Target::None
                && y < Geometry::TOOLBAR * g.scale
                && h.model.borrow().overlay.is_none()
            {
                surface.begin_move(&device, 1, x, y, gesture.current_event_time());
                return;
            }
        }
        h.push(|m| m.press(x, y, 1));
    });
    let h = host.clone();
    drag.connect_drag_update(move |gesture, dx, dy| {
        let redraw = gesture
            .start_point()
            .is_some_and(|(x, y)| h.model.borrow_mut().motion(x + dx, y + dy));
        if redraw {
            h.flush();
        }
    });
    let h = host.clone();
    drag.connect_drag_end(move |gesture, dx, dy| {
        let ctrl = gesture
            .current_event_state()
            .contains(gdk::ModifierType::CONTROL_MASK);
        h.push(|m| {
            if let Some(d) = m.drag.as_ref() {
                m.release(d.start.0 + dx, d.start.1 + dy, ctrl);
            }
        });
    });
    let h = host.clone();
    drag.connect_cancel(move |_, _| h.push(|a| a.cancel_drag()));
    area.add_controller(drag);

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let h = host.clone();
    let mut_delta = Cell::new(0.);
    scroll.connect_scroll(move |_, _, y| {
        let delta = mut_delta.get() + y * 3.;
        let rows = delta.trunc() as isize;
        mut_delta.set(delta.fract());
        if rows != 0 {
            h.push(|a| a.scroll(rows));
        }
        glib::Propagation::Stop
    });
    area.add_controller(scroll);

    let pinch = gtk::GestureZoom::new();
    let h = host.clone();
    let acted = Cell::new(false);
    pinch.connect_scale_changed(move |_, scale| {
        if (0.90..1.10).contains(&scale) {
            acted.set(false);
            return;
        }
        if !(0.72..1.28).contains(&scale) && !acted.replace(true) {
            h.push(|a| {
                if a.deleting.is_some() || a.overlay.is_some() || a.preferences.is_some() {
                    return;
                }
                if scale < 1. {
                    a.up();
                } else if let Some(id) = a.hover.entry() {
                    a.go(id);
                }
            });
        }
    });
    area.add_controller(pinch);

    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let h = host.clone();
    drop.connect_enter(move |_, x, y| {
        if h.model.borrow().deleting.is_some() || h.model.borrow().overlay.is_some() {
            return gdk::DragAction::empty();
        }
        h.push(|a| {
            a.pointer = (x, y);
            a.drop_active = true;
        });
        gdk::DragAction::COPY
    });
    let h = host.clone();
    drop.connect_motion(move |_, x, y| {
        if !h.model.borrow().drop_active {
            return gdk::DragAction::empty();
        }
        h.push(|a| a.pointer = (x, y));
        gdk::DragAction::COPY
    });
    let h = host.clone();
    drop.connect_leave(move |_| h.push(|a| a.drop_active = false));
    let h = host.clone();
    drop.connect_drop(move |_, value, x, y| {
        let Ok(files) = value.get::<gdk::FileList>() else {
            return false;
        };
        h.push(|a| {
            a.drop_active = false;
            if a.deleting.is_some() {
                return;
            }
            if let Some(paths) = files
                .files()
                .iter()
                .map(|file| file.path())
                .collect::<Option<Vec<_>>>()
            {
                a.drop_paths(paths, x, y);
            } else {
                a.notice("Mount these locations before dropping them here.");
            }
        });
        true
    });
    area.add_controller(drop);
}

fn refresh_disks(host: &Rc<Host>) {
    if host.refreshing.replace(true) {
        return;
    }
    let host = host.clone();
    glib::spawn_future_local(async move {
        let disks = gio::spawn_blocking(Disk::discover).await;
        host.refreshing.set(false);
        if let Ok(updated) = disks {
            host.push(|a| {
                for mut d in updated {
                    if let Some(entry) = a.sources.iter_mut().find(|s| s.disk.path == d.path) {
                        if d.remote && d.space.is_none() {
                            d.space = entry.disk.space;
                        }
                        if entry.error.as_deref() == Some("Disconnected") {
                            entry.error = None;
                        }
                        entry.disk = d;
                    } else {
                        a.sources.push(Source::new(d));
                    }
                }
            });
        }
    });
}

pub fn run(paths: Vec<PathBuf>, apparent: bool) -> Result<(), String> {
    glib::set_prgname(Some("omadisk"));
    glib::set_application_name("OmaDisk");
    gtk::init().map_err(|_| {
        String::from(
            "Could not open a Wayland or X11 display. Start OmaDisk from your graphical session.",
        )
    })?;
    let mut settings = Settings::load(&Settings::path());
    settings.apparent |= apparent;
    let mut model = App::new(settings, Disk::initial());
    for p in paths {
        model.request(std::path::absolute(&p).unwrap_or(p));
    }
    let main = glib::MainLoop::new(None, false);
    let area = gtk::DrawingArea::builder()
        .focusable(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    let hyprland = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    let win = gtk::Window::builder()
        .title("OmaDisk")
        .icon_name("omadisk")
        // Omarchy supplies the native frame and window buttons when floated.
        // Leave tiling and the user's chosen size alone across view changes.
        .decorated(!hyprland)
        .default_width(920)
        .default_height(660)
        .child(&area)
        .build();
    let preview_style = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(&win),
        &preview_style,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let host = Rc::new(Host {
        preview_style,
        last_palette: Cell::new(None),
        model: RefCell::new(model),
        window: win.downgrade(),
        area: area.downgrade(),
        ticking: Cell::new(false),
        refreshing: Cell::new(false),
        last_draw: Cell::new(Instant::now()),
    });
    let h = host.clone();
    area.set_draw_func(move |area, cr, w, hg| {
        let mut app = h.model.borrow_mut();
        app.display_scale = area
            .native()
            .and_then(|n| n.surface())
            .map_or(1., |s| s.scale());
        app.draw(cr, w as f64, hg as f64, Instant::now());
    });
    let _appearance = appearance::watch(&host, &area);
    connect_pointer(&area, &host);
    let keys = gtk::EventControllerKey::new();
    let h = host.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        use gdk::ModifierType as M;
        h.push(|a| {
            if matches!(key, gdk::Key::Alt_L | gdk::Key::Alt_R) {
                a.show_reserved = true;
            }
            a.key(
                key,
                state.contains(M::CONTROL_MASK),
                state.contains(M::SHIFT_MASK),
                state.contains(M::ALT_MASK),
            )
        });
        glib::Propagation::Stop
    });
    let h = host.clone();
    keys.connect_key_released(move |_, key, _, _| {
        if matches!(key, gdk::Key::Alt_L | gdk::Key::Alt_R) {
            h.push(|a| a.show_reserved = false);
        }
    });
    win.add_controller(keys);
    let h = host.clone();
    let quit = main.clone();
    win.connect_close_request(move |_| {
        let mut app = h.model.borrow_mut();
        if matches!(app.deleting, Some(Deletion::Running(_))) {
            app.stop();
            app.notice("Stopping deletion…");
            return glib::Propagation::Stop;
        }
        if let Some(check) = app.staging.take() {
            check.stop();
        }
        for s in &app.sources {
            if let Some(p) = &s.scan {
                p.stop();
            }
        }
        quit.quit();
        glib::Propagation::Proceed
    });
    let h = host.clone();
    win.connect_is_active_notify(move |window| {
        if !window.is_active() {
            h.push(|a| {
                a.show_reserved = false;
                a.cancel_drag();
                if matches!(a.deleting, Some(Deletion::Countdown(_))) {
                    a.stop();
                }
            });
        } else {
            refresh_disks(&h);
        }
    });
    let h = host.clone();
    let _theme = crate::theme::Watch::new(crate::theme::theme_path(), move |colors| {
        let redraw = {
            let mut a = h.model.borrow_mut();
            a.colors = colors;
            a.settings.theme == crate::map::Theme::Omarchy
        };
        if redraw {
            h.flush();
        }
    });
    let mounts = gio::VolumeMonitor::get();
    let h = host.clone();
    mounts.connect_mount_added(move |_, _| refresh_disks(&h));
    let h = host.clone();
    mounts.connect_mount_removed(move |_, mount| {
        let Some(path) = mount.root().path() else {
            return;
        };
        h.push(|a| a.disconnect(&path));
    });
    let h = host.clone();
    let _capacity = glib::timeout_add_seconds_local(5, move || {
        if h.window.upgrade().is_some_and(|w| w.is_active()) && h.model.borrow().current.is_none() {
            refresh_disks(&h);
        }
        glib::ControlFlow::Continue
    });
    win.present();
    area.grab_focus();
    host.flush();
    main.run();
    Ok(())
}
