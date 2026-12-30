//! Drive the same layout, input state machine and command queue as the GTK
//! window. Nothing is sent to the desktop or to the user's file manager.
mod common;

use gtk::gdk::Key;
use omadisk::{
    cleanup,
    map::Slice,
    scan::{self, Progress, ROOT, Tree},
    ui::*,
};
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

fn setup(tree: Arc<Tree>) -> App {
    let mut a = App::new(
        Settings {
            reduced: true,
            ..Settings::default()
        },
        vec![Disk::folder(tree.path.clone())],
    );
    a.sources[0].result = Some(Session::new(tree, a.settings.theme, 240.));
    a.show(0);
    draw(&mut a);
    a
}
fn draw(a: &mut App) {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 862, 646).unwrap();
    let cr = cairo::Context::new(&surface).unwrap();
    a.draw(&cr, 862., 646., Instant::now());
    cr.status().unwrap();
}
fn point(a: &App, target: Target) -> (f64, f64) {
    let r = a
        .zones
        .iter()
        .rev()
        .find(|(_, t)| *t == target)
        .expect("target is visible")
        .0;
    (r.cx(), r.cy())
}
fn tap(a: &mut App, target: Target) {
    let (x, y) = point(a, target);
    a.press(x, y, 1);
    a.release(x, y, false);
    draw(a);
}

#[test]
fn press_a_petal_navigate_back_and_expand_tiny_items() {
    let tree = Arc::new(common::volume());
    let mut a = setup(tree.clone());
    let first = tree.children(ROOT)[0];
    let p = a.session().unwrap().map.get(Slice::Entry(first)).unwrap();
    let r = a.geometry.radius * (p.inner + p.outer) * 0.5;
    let angle = p.middle() * std::f64::consts::TAU;
    let (x, y) = (
        a.geometry.cx + r * angle.cos(),
        a.geometry.cy + r * angle.sin(),
    );
    a.motion(x, y);
    draw(&mut a);
    assert!(
        a.zones
            .iter()
            .any(|(_, t)| *t == Target::Row(Slice::Entry(tree.children(first)[0])))
    );
    a.press(x, y, 1);
    a.release(x, y, false);
    draw(&mut a);
    assert_eq!(a.session().unwrap().id(), first);
    tap(&mut a, Target::Back);
    assert_eq!(a.session().unwrap().id(), ROOT);
    tap(&mut a, Target::Forward);
    assert_eq!(a.session().unwrap().id(), first);
    let (cx, cy) = (a.geometry.cx, a.geometry.cy);
    a.press(cx, cy, 1);
    a.release(cx, cy, false);
    draw(&mut a);
    tap(&mut a, Target::Row(Slice::Small(ROOT)));
    assert!(a.session().unwrap().expanded);
    a.key(Key::End, false, false, false);
    assert_eq!(a.selected(), Target::Row(Slice::Hidden));
    tap(&mut a, Target::Overview);
    assert_eq!(a.current, None);
    tap(&mut a, Target::Source(0));
    assert_eq!(a.current, Some(0));
}

#[test]
fn drag_collect_stop_then_allow_the_five_seconds() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("remove-me");
    fs::write(&path, [1; 8192]).unwrap();
    fs::write(tmp.path().join("keep"), [2; 2048]).unwrap();
    let tree = Arc::new(scan::scan(tmp.path(), false, &Progress::default()).unwrap());
    let id = tree.find(&path).unwrap();
    let mut a = setup(tree);
    let before = a.session().unwrap().map.total;
    let (x, y) = point(&a, Target::Row(Slice::Entry(id)));
    a.press(x, y, 1);
    a.motion(99., 607.);
    assert!(a.session().unwrap().map.total < before);
    a.release(99., 607., false);
    draw(&mut a);
    assert_eq!(a.collector.items.len(), 1);
    assert!(path.exists());
    tap(&mut a, Target::Collector);
    tap(&mut a, Target::Uncollect(0));
    assert_eq!(a.session().unwrap().map.total, before);
    a.key(Key::z, true, false, false);
    draw(&mut a);
    tap(&mut a, Target::Delete);
    a.tick(Instant::now() + Duration::from_millis(4800));
    assert!(a.effects.is_empty());
    tap(&mut a, Target::Stop);
    a.tick(Instant::now() + COUNTDOWN);
    assert!(a.effects.is_empty() && path.exists());
    tap(&mut a, Target::Delete);
    a.tick(Instant::now() + COUNTDOWN);
    let Some(Effect::Delete(c, p)) = a.effects.pop() else {
        panic!("countdown must have completed")
    };
    a.deleted(cleanup::remove_checked(&c, &p));
    assert!(!path.exists());
    assert!(tmp.path().join("keep").exists());
    assert!(a.collector.items.is_empty());
    let Some(Effect::Scan(path, job, apparent)) = a.effects.pop() else {
        panic!("expected automatic rescan")
    };
    a.scanned(
        &path,
        &job,
        Ok(Arc::new(scan::scan(&path, apparent, &job).unwrap())),
    );
    assert_eq!(a.session().unwrap().tree.count(), 2);
}

#[test]
fn cancel_superseded_scan_and_preserve_other_results() {
    let mut a = App::new(Settings::default(), vec![]);
    let p = Path::new("/tmp/folder").to_path_buf();
    a.request(p.clone());
    let Some(Effect::Scan(_, old, _)) = a.effects.pop() else {
        panic!()
    };
    a.cancel(0);
    assert!(old.check().is_err());
    a.request(p.clone());
    let Some(Effect::Scan(_, current, _)) = a.effects.pop() else {
        panic!()
    };
    a.scanned(&p, &old, Err("ignored".into()));
    assert!(a.sources[0].error.is_none());
    a.scanned(&p, &current, Ok(Arc::new(common::volume())));
    draw(&mut a);
    assert_eq!(a.current, Some(0));
}

#[test]
fn keyboard_preview_and_staging_never_delete() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("a.txt"), "hello").unwrap();
    let mut a = setup(Arc::new(
        scan::scan(tmp.path(), true, &Progress::default()).unwrap(),
    ));
    a.key(Key::Down, false, false, false);
    a.key(Key::space, false, false, false);
    assert!(matches!(a.effects.pop(), Some(Effect::Preview(_))));
    a.key(Key::Delete, false, false, false);
    assert_eq!(a.collector.items.len(), 1);
    a.key(Key::BackSpace, true, false, false);
    assert!(a.collector.items.is_empty());
    assert!(tmp.path().join("a.txt").exists());
    assert!(a.effects.is_empty());
}

#[test]
fn subtree_refresh_keeps_the_rest_of_the_scan_and_clears_old_ids() {
    for apparent in [true, false] {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("photos");
        let outside = t.path().join("outside");
        let shared = dir.join("same");
        fs::create_dir(&dir).unwrap();
        fs::write(&shared, [1; 4096]).unwrap();
        fs::hard_link(&shared, &outside).unwrap();
        fs::write(dir.join("old"), [2; 8192]).unwrap();
        let tree = Arc::new(scan::scan(t.path(), apparent, &Progress::default()).unwrap());
        let mut app = setup(tree.clone());
        let id = tree.find(&dir).unwrap();
        app.go(id);
        draw(&mut app);
        let old = tree.find(&dir.join("old")).unwrap();
        let (x, y) = point(&app, Target::Row(Slice::Entry(old)));
        app.press(x, y, 1);
        fs::remove_file(&shared).unwrap();
        fs::remove_file(dir.join("old")).unwrap();
        fs::create_dir_all(dir.join("new/sub")).unwrap();
        fs::write(dir.join("new/sub/hello"), [9; 16_384]).unwrap();
        fs::write(t.path().join("other"), [0; 1024]).unwrap();
        app.key(Key::r, true, false, false);
        let Some(Effect::Refresh(path, job, previous, id)) = app.effects.pop() else {
            panic!()
        };
        let merged = previous.rescan(id, &job).unwrap();
        assert_eq!(merged.hardlinks, 0);
        assert_eq!(merged.node(merged.find(&outside).unwrap()).bytes, 4096);
        assert!(merged.find(&t.path().join("other")).is_none());
        assert_eq!(merged.count(), 6);
        assert!(merged.find(&dir.join("old")).is_none());
        let leaf = merged.find(&dir.join("new/sub/hello")).unwrap();
        assert_eq!(merged.path(leaf), dir.join("new/sub/hello"));
        assert_eq!(merged.node(ROOT).files, 2);
        app.scanned(&path, &job, Ok(Arc::new(merged)));
        let s = app.session().unwrap();
        assert_eq!(s.tree.path(s.id()), dir);
        assert!(app.drag.is_none() && app.zones.is_empty() && app.hover == Target::None);
        app.up();
        assert_eq!(app.session().unwrap().id(), ROOT);
        assert_eq!(app.sources.len(), 1);
    }
}

/// Opt-in because it creates many disposable directory entries.
#[test]
#[ignore]
fn hundred_thousand_siblings_navigate_without_rendering_a_row_per_file() {
    let temp = tempfile::tempdir().unwrap();
    let n = 100_000;
    for i in 0..n {
        std::fs::File::create(temp.path().join(format!("{i:06}")))
            .unwrap()
            .set_len(1024)
            .unwrap();
    }
    let t = Arc::new(scan::scan(temp.path(), true, &Progress::default()).unwrap());
    assert_eq!(t.count(), n + 1);
    let mut app = setup(t.clone());
    let s = app.session().unwrap();
    assert!(s.map.petals.len() < 10);
    assert_eq!(s.smaller_bytes(ROOT), (n as u64 - 6) * 1024);
    tap(&mut app, Target::Row(Slice::Small(ROOT)));
    app.key(Key::End, false, false, false);
    draw(&mut app);
    let id = app.selected().entry().unwrap();
    assert_eq!(t.label(id), "099999");
    assert!(app.zones.len() < 70);
    println!(
        "scanned {n} siblings in {:?}, {} hit areas, {} index bytes",
        t.elapsed,
        app.zones.len(),
        t.memory()
    );
}

#[test]
fn deletion_defaults_persist_and_batch_actions_are_separate_from_execution() {
    use omadisk::cleanup::Action;
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("review me");
    fs::write(&f, [45; 8192]).unwrap();
    let initial = Arc::new(scan::scan(tmp.path(), false, &Progress::default()).unwrap());
    let id = initial.find(&f).unwrap();
    let mut app = setup(initial);
    assert_eq!(app.action(), Action::Delete);
    let settings = tmp.path().join("settings.json");
    tap(&mut app, Target::Settings);
    tap(&mut app, Target::Pref(Pref::Page(Section::Cleanup)));
    for (index, method) in Action::ALL.into_iter().enumerate() {
        tap(&mut app, Target::Pref(Pref::DefaultAction));
        tap(&mut app, Target::Menu(index));
        let Some(Effect::Save(saved)) = app.effects.pop() else {
            panic!()
        };
        saved.save(&settings).unwrap();
        assert_eq!(Settings::load(&settings).default_action, method);
        assert_eq!(app.action(), method);
    }
    tap(&mut app, Target::Pref(Pref::Back));
    app.collect(id);
    draw(&mut app);
    tap(&mut app, Target::ActionMenu);
    tap(&mut app, Target::Menu(1));
    assert_eq!(app.action(), Action::Secure);
    assert_eq!(app.settings.default_action, Action::Trash);
    assert!(app.deleting.is_none());
    tap(&mut app, Target::Delete);
    assert!(matches!(app.overlay, Some(Overlay::SecureWarning)));
    app.tick(Instant::now() + COUNTDOWN);
    assert!(app.effects.is_empty());
    tap(&mut app, Target::ConfirmSecure);
    assert!(matches!(app.deleting, Some(Deletion::Countdown(_))));
    let (x, y) = point(&app, Target::Stop);
    app.press(x, y, 1);
    app.tick(Instant::now() + COUNTDOWN);
    assert!(app.deleting.is_none() && app.effects.is_empty());
    app.release(x, y, false);
    assert_eq!(fs::read(&f).unwrap(), [45; 8192]);
    app.uncollect(0);
    assert_eq!(app.action(), Action::Trash);
    app.collect(id);
    draw(&mut app);
    tap(&mut app, Target::Delete);
    app.tick(Instant::now() + COUNTDOWN);
    let Some(Effect::Delete(_, job)) = app.effects.pop() else {
        panic!()
    };
    assert_eq!(job.action, Action::Trash);
    assert_eq!(fs::read(f).unwrap(), [45; 8192]);
}

#[test]
fn settings_leave_the_map_intact_and_cannot_confirm_a_cleanup() {
    use omadisk::{cleanup::Action, map::Theme};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Projects");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("draft");
    fs::write(&path, "keep this draft").unwrap();
    let t = Arc::new(scan::scan(tmp.path(), false, &Progress::default()).unwrap());
    let folder = t.find(&dir).unwrap();
    let file = t.find(&path).unwrap();
    let mut a = setup(t);
    a.go(folder);
    a.collect(file);
    a.batch_action = Some(Action::Secure);
    a.tray_open = true;
    a.key(Key::comma, true, false, false);
    draw(&mut a);
    assert!(
        a.zones
            .iter()
            .all(|(_, t)| !matches!(t, Target::Delete | Target::Collector))
    );
    assert_eq!(a.target(a.geometry.cx, a.geometry.cy), Target::None);
    tap(&mut a, Target::Pref(Pref::Sidebar));
    assert!(a.preferences.as_ref().unwrap().collapsed);
    tap(&mut a, Target::Pref(Pref::Sidebar));
    tap(&mut a, Target::Pref(Pref::Palette));
    tap(&mut a, Target::Menu(1));
    assert_eq!(a.settings.theme, Theme::Orchid);
    tap(&mut a, Target::Pref(Pref::Follow));
    assert_eq!(a.settings.theme, Theme::Omarchy);
    tap(&mut a, Target::Pref(Pref::ThemedMap));
    let p = tmp.path().join("user/settings.json");
    a.settings.save(&p).unwrap();
    let current = Settings::load(&p);
    assert_eq!(current.theme, Theme::Omarchy);
    assert_eq!(current.builtin, Theme::Orchid);
    assert!(current.themed_map);
    tap(&mut a, Target::Pref(Pref::Follow));
    assert_eq!(a.settings.theme, Theme::Orchid);
    let (x, y) = point(&a, Target::Pref(Pref::Detail));
    a.press(x, y, 1);
    a.motion(x + 200., y + 34.);
    a.release(x + 200., y + 34., false);
    draw(&mut a);
    assert_eq!(a.settings.detail, 50);
    let Some(Effect::Save(saved)) = a.effects.pop() else {
        panic!()
    };
    saved.save(&p).unwrap();
    assert_eq!(Settings::load(&p).detail, 50);
    a.key(Key::f, true, false, false);
    for key in [Key::s, Key::e, Key::c, Key::u, Key::r, Key::e] {
        a.key(key, false, false, false);
    }
    draw(&mut a);
    assert_eq!(
        a.preferences.as_ref().unwrap().search.as_deref(),
        Some("secure")
    );
    tap(&mut a, Target::Pref(Pref::SecureInfo));
    assert!(matches!(a.overlay, Some(Overlay::SecureInfo)));
    assert!(!a.zones.iter().any(|(_, t)| *t == Target::ConfirmSecure));
    a.key(Key::Return, true, false, false);
    assert!(a.overlay.is_none() && a.deleting.is_none());
    a.key(Key::Escape, false, false, false);
    assert!(a.preferences.as_ref().unwrap().search.is_none());
    draw(&mut a);
    tap(&mut a, Target::Pref(Pref::Reset));
    assert_eq!(a.settings.theme, Theme::Graphite);
    assert_eq!(a.settings.detail, 0);
    tap(&mut a, Target::Pref(Pref::Page(Section::Shortcuts)));
    a.key(Key::End, false, false, false);
    draw(&mut a);
    assert!(a.preferences.as_ref().unwrap().scroll > 0.);
    tap(&mut a, Target::Pref(Pref::Back));
    assert!(a.preferences.is_none());
    assert_eq!(a.session().unwrap().id(), folder);
    assert_eq!(a.collector.items[0].id, file);
    assert!(a.tray_open);
    assert_eq!(a.action(), Action::Secure);
    assert!(!a.effects.iter().any(|e| matches!(e, Effect::Delete(..))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep this draft");
}

#[test]
fn external_drop_checks_only_the_selection_and_requires_fresh_confirmation() {
    use omadisk::cleanup::Action;
    use std::os::unix::fs::symlink;
    let current = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let original = current.path().join("original");
    fs::write(&original, b"user data").unwrap();
    let root = external.path();
    let other = root.join("unrelated");
    fs::write(&other, b"sibling").unwrap();
    let dir = root.join("archives");
    let nested = dir.join("file");
    fs::create_dir(&dir).unwrap();
    fs::write(&nested, "review first").unwrap();
    let link = root.join("shortcut");
    symlink(&original, &link).unwrap();
    let t = Arc::new(scan::scan(current.path(), true, &Progress::default()).unwrap());
    let mut a = setup(t);
    a.settings.apparent = true;
    let (x, y) = point(&a, Target::Collector);
    assert!(a.drop_on_collector(x, y));
    a.drop_paths(vec![dir.clone()], x, y);
    let Some(Effect::Stage(paths, cancelled, logical)) = a.effects.pop() else {
        panic!()
    };
    let late = cleanup::inspect_drops(paths, logical, &cancelled).unwrap();
    a.key(Key::Escape, false, false, false);
    a.staged(&cancelled, Ok(late));
    assert!(a.collector.items.is_empty());
    a.drop_paths(
        vec![nested.clone(), dir.clone(), link.clone(), link.clone()],
        x,
        y,
    );
    let Some(Effect::Stage(paths, job, logical)) = a.effects.pop() else {
        panic!()
    };
    let selection = cleanup::inspect_drops(paths, logical, &job).unwrap();
    let item = &selection.items[selection.index(&dir).unwrap()];
    assert_eq!(item.tree.count(), 3);
    assert_eq!(item.tree.find(&other), None);
    let shortcut = &selection.items[selection.index(&link).unwrap()];
    assert_eq!(shortcut.tree.count(), 2);
    assert_eq!(shortcut.tree.node(shortcut.id).kind, scan::Kind::Symlink);
    a.staged(&job, Ok(selection));
    draw(&mut a);
    assert!(a.tray_open);
    assert_eq!(a.collector.items.len(), 2);
    assert!(a.effects.is_empty());
    a.key(Key::z, true, false, false);
    assert!(a.collector.items.is_empty());
    a.key(Key::z, true, true, false);
    assert_eq!(a.collector.items.len(), 2);
    a.drop_paths(vec![current.path().to_owned()], x, y);
    assert!(a.staging.is_none());
    assert!(a.effects.is_empty());
    assert!(a.deleting.is_none());
    a.start_delete();
    a.tick(Instant::now() + COUNTDOWN);
    let Some(Effect::Delete(c, p)) = a.effects.pop() else {
        panic!()
    };
    assert_eq!(p.action, Action::Delete);
    cleanup::remove_checked(&c, &p).unwrap();
    assert!(dir.try_exists().is_ok_and(|b| !b));
    assert!(!link.is_symlink());
    assert_eq!(fs::read(&original).unwrap(), b"user data");
    assert_eq!(fs::read(&other).unwrap(), b"sibling");
    a.deleted(Ok(()));
    a.effects.clear();
    a.drop_paths(vec![root.into()], 100., 135.);
    assert!(matches!(a.effects.first(), Some(Effect::Scan(path, ..)) if path == root));
}

#[test]
fn external_drop_does_not_resolve_a_parent_link_or_accept_a_mount_root() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let actual = root.path().join("real");
    let via = root.path().join("alias");
    fs::create_dir(&actual).unwrap();
    fs::write(actual.join("keep"), "text").unwrap();
    symlink(&actual, &via).unwrap();
    for path in [via.join("keep"), "/".into(), actual.join("../real/keep")] {
        let result =
            cleanup::inspect_drops(vec![actual.join("keep"), path], false, &Progress::default());
        assert!(result.is_err());
    }
    assert!(actual.join("keep").exists());
}

#[test]
fn cloud_menu_routes_only_to_mounts_or_explicit_desktop_actions() {
    let mut drive = Disk::folder("/mnt/Drive".into());
    drive.remote = true;
    drive.volume = true;
    let mut a = App::new(Settings::default(), vec![drive]);
    draw(&mut a);
    tap(&mut a, Target::Network);
    tap(&mut a, Target::Menu(3));
    assert!(matches!(a.overlay, Some(Overlay::Cloud)));
    a.key(Key::Escape, false, false, false);
    draw(&mut a);
    tap(&mut a, Target::Network);
    tap(&mut a, Target::Menu(1));
    assert!(matches!(a.effects.pop(), Some(Effect::OpenNetwork)));
    tap(&mut a, Target::Network);
    tap(&mut a, Target::Menu(0));
    assert!(
        matches!(a.effects.pop(), Some(Effect::Scan(path, _, true)) if path == Path::new("/mnt/Drive"))
    );
    assert!(a.effects.is_empty());
}

#[test]
fn trash_override_survives_editing_defaults_and_undoing_collection() {
    use omadisk::cleanup::Action;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    fs::write(path.join("first"), "keep").unwrap();
    fs::write(path.join("second"), "keep this too").unwrap();
    let tree = Arc::new(scan::scan(path, true, &Progress::default()).unwrap());
    let mut a = setup(tree.clone());
    a.collect(tree.find(&path.join("first")).unwrap());
    a.collect(tree.find(&path.join("second")).unwrap());
    draw(&mut a);
    tap(&mut a, Target::ActionMenu);
    tap(&mut a, Target::Menu(2));
    assert_eq!(a.action(), Action::Trash);
    tap(&mut a, Target::Settings);
    tap(&mut a, Target::Pref(Pref::Page(Section::Cleanup)));
    tap(&mut a, Target::Pref(Pref::DefaultAction));
    tap(&mut a, Target::Menu(1));
    tap(&mut a, Target::Pref(Pref::Back));
    assert_eq!(a.settings.default_action, Action::Secure);
    assert_eq!(a.action(), Action::Trash);
    a.key(Key::z, true, false, false);
    assert_eq!(a.collector.items.len(), 1);
    assert_eq!(a.action(), Action::Trash);
    draw(&mut a);
    assert!(!a.tray_open);
    // The sidebar's small cross removes the exact collected row.
    tap(&mut a, Target::Uncollect(0));
    assert_eq!(a.action(), Action::Secure);
    assert!(a.collector.items.is_empty());
    a.key(Key::z, true, false, false);
    assert_eq!(a.collector.items.len(), 1);
    assert_eq!(a.action(), Action::Trash);
    a.key(Key::z, true, true, false);
    assert!(a.collector.items.is_empty());
    assert_eq!(a.action(), Action::Secure);
    assert!(path.join("first").exists() && path.join("second").exists());
}

#[test]
fn settings_preserve_clone_preference_in_logical_mode() {
    let temp = tempfile::tempdir().unwrap();
    let mut a = App::new(Settings::default(), vec![Disk::folder(temp.path().into())]);
    a.open_preferences();
    draw(&mut a);
    tap(&mut a, Target::Pref(Pref::Page(Section::Scanning)));
    tap(&mut a, Target::Pref(Pref::Clones));
    tap(&mut a, Target::Pref(Pref::Logical));
    assert!(a.settings.check_clones && a.settings.apparent);
    assert!(
        !a.zones
            .iter()
            .any(|(_, t)| *t == Target::Pref(Pref::Clones))
    );
    tap(&mut a, Target::Pref(Pref::Logical));
    let file = temp.path().join("prefs.json");
    a.settings.save(&file).unwrap();
    assert!(Settings::load(&file).check_clones);
    tap(&mut a, Target::Pref(Pref::Back));
    tap(&mut a, Target::Source(0));
    let Some(Effect::Scan(_, job, false)) = a.effects.pop() else {
        panic!()
    };
    assert!(job.look_for_clones);
}

#[test]
fn disconnect_during_countdown_cancels_without_reusing_old_files() {
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path();
    let path = mount.join("on-disk");
    fs::write(&path, "original disk").unwrap();
    let tree = Arc::new(scan::scan(mount, true, &Progress::default()).unwrap());
    let mut a = setup(tree.clone());
    a.sources[0].disk.volume = true;
    a.collect(tree.find(&path).unwrap());
    a.start_delete();
    assert!(a.deleting.is_some());
    a.disconnect(mount);
    a.tick(Instant::now() + COUNTDOWN);
    assert!(a.deleting.is_none());
    assert!(a.collector.items.is_empty());
    assert!(a.sources[0].result.is_none());
    assert!(a.current.is_none() && a.last.is_none());
    a.key(Key::z, true, false, false);
    assert!(a.collector.items.is_empty());
    a.request(mount.into());
    assert!(a.effects.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "original disk");
}
