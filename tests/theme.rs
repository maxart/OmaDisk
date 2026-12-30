mod common;

use gtk::glib;
use omadisk::{
    map::{Color, Theme},
    theme::{Colors, Watch},
    ui::{App, Disk, Effect, Pref, Settings, Target},
};
use std::{cell::RefCell, fs, rc::Rc, time::Duration};

const SUN: &str = "background = '#eff1f5'\nforeground = \"#4c4f69\"\naccent=#1e66f5 # note\nred=#d20f39\nselection=#ccd0da";
const MOON: &str = "background=#1a1b26\nforeground=#c0caf5\naccent = '#7aa2f7'\ncolor1 = '#ff6655'";

#[test]
fn parse_minimal_and_light_colors() {
    let a = Colors::parse(SUN).unwrap();
    let b = Colors::parse(MOON).unwrap();
    assert_eq!(a.background, Color::hex(0xeff1f5));
    assert_eq!(a.accent, Color::hex(0x1e66f5));
    assert_eq!(b.red, Color::hex(0xff6655));
    assert_eq!(a.red, Color::hex(0xd20f39));
    for theme in [a, b] {
        assert!(theme.foreground.contrast(theme.background) > 4.5);
        assert!(theme.selected_text.contrast(theme.selection) > 4.5);
        assert!(theme.accent.ink().contrast(theme.accent) > 4.5);
    }
    assert!(Colors::parse("background = #wrong").is_none());
}

#[test]
fn monitor_survives_edits_atomic_replacements_and_symlinks() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join("current");
    let dir = parent.join("theme");
    let path = dir.join("colors.toml");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&path, MOON).unwrap();
    let captured = Rc::new(RefCell::new(vec![]));
    let copy = captured.clone();
    let _watch = Watch::new(path.clone(), move |colors| copy.borrow_mut().push(colors));
    let wait = |n, expected| {
        let context = glib::MainContext::default();
        context.block_on(async {
            for _ in 0..120 {
                if captured.borrow().len() >= n {
                    break;
                }
                glib::timeout_future(Duration::from_millis(10)).await;
            }
        });
        let xs = captured.borrow();
        assert_eq!(xs.len(), n, "missed theme event {n}");
        assert_eq!(xs[n - 1], Colors::parse(expected).unwrap());
    };
    wait(1, MOON);
    fs::write(&path, SUN).unwrap();
    wait(2, SUN);
    fs::write(dir.join("next.toml"), MOON).unwrap();
    fs::rename(dir.join("next.toml"), &path).unwrap();
    wait(3, MOON);
    let fresh = parent.join("next-theme");
    fs::create_dir(&fresh).unwrap();
    fs::write(fresh.join("colors.toml"), SUN).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    fs::rename(&fresh, &dir).unwrap();
    wait(4, SUN);
    fs::remove_dir_all(&dir).unwrap();
    fs::create_dir(&fresh).unwrap();
    fs::write(fresh.join("colors.toml"), MOON).unwrap();
    symlink(&fresh, &dir).unwrap();
    wait(5, MOON);
    fs::write(&path, SUN).unwrap();
    wait(6, SUN);
}

#[test]
fn appearance_settings_persist_and_default_is_independent() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    let mut app = App::new(Settings::load(&path), vec![Disk::folder("/".into())]);
    assert_eq!(app.settings.theme, Theme::Graphite);
    let render = |a: &mut App| {
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 862, 330).unwrap();
        let cr = cairo::Context::new(&surface).unwrap();
        a.draw(&cr, 862., 330., std::time::Instant::now());
        cr.status().unwrap();
        drop(cr);
        surface.data().unwrap().to_vec()
    };
    app.colors = Colors::parse(SUN).unwrap();
    let fixed = render(&mut app);
    app.colors = Colors::parse(MOON).unwrap();
    assert_eq!(fixed, render(&mut app));
    app.click(Target::Settings, false);
    app.click(Target::Pref(Pref::Follow), false);
    let Some(Effect::Save(s)) = app.effects.pop() else {
        panic!()
    };
    s.save(&path).unwrap();
    assert_eq!(Settings::load(&path).theme, Theme::Omarchy);
    let dark = render(&mut app);
    app.colors = Colors::parse(SUN).unwrap();
    assert!(dark != render(&mut app));
}

#[test]
fn installed_omarchy_color_files_and_readable_selections() {
    let installed = std::path::Path::new("/usr/share/omarchy/themes");
    let Ok(entries) = fs::read_dir(installed) else {
        return;
    };
    let mut n = 0;
    for dir in entries.flatten() {
        let file = dir.path().join("colors.toml");
        if !file.is_file() {
            continue;
        }
        let c = Colors::read(&file).unwrap_or_else(|| panic!("Cannot parse {}", file.display()));
        assert!(c.foreground.contrast(c.background) >= 4.5);
        assert!(c.selected_text.contrast(c.selection) >= 4.5);
        for deg in 0..360 {
            assert!(c.slice(deg as f64 / 360., 2).contrast(c.background) >= 1.85);
        }
        n += 1;
    }
    println!("Loaded {n} installed palettes");
}

#[test]
fn the_map_can_follow_a_second_palette_without_reopening_or_rescanning() {
    use omadisk::ui::Session;
    use std::sync::Arc;
    let tree = Arc::new(common::volume());
    let mut app = App::new(
        Settings {
            theme: Theme::Omarchy,
            themed_map: false,
            reduced: true,
            ..Default::default()
        },
        vec![Disk::folder("/".into())],
    );
    app.sources[0].result = Some(Session::new(tree.clone(), Theme::Omarchy, 240.));
    app.show(0);
    let sample = |app: &mut App, theme| {
        app.colors = Colors::parse(theme).unwrap();
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 862, 646).unwrap();
        let cr = cairo::Context::new(&surface).unwrap();
        app.draw(&cr, 862., 646., std::time::Instant::now());
        drop(cr);
        let s = app.session().unwrap();
        assert!(Arc::ptr_eq(&s.tree, &tree));
        let sector = s
            .map
            .get(omadisk::map::Slice::Entry(tree.children(0)[0]))
            .unwrap();
        let r = app.geometry.radius * (sector.inner + sector.outer) / 2.;
        let theta = std::f64::consts::TAU * sector.middle();
        let x = (app.geometry.cx + r * theta.cos()).round() as usize;
        let y = (app.geometry.cy + r * theta.sin()).round() as usize;
        let offset = surface.stride() as usize * y + 4 * x;
        let data = surface.data().unwrap();
        data[offset..offset + 4].to_owned()
    };
    let fixed = sample(&mut app, SUN);
    assert_eq!(sample(&mut app, MOON), fixed);
    app.settings.themed_map = true;
    let native = sample(&mut app, MOON);
    assert_ne!(native, fixed);
    assert_ne!(sample(&mut app, SUN), native);
    app.settings.themed_map = false;
    assert_eq!(sample(&mut app, SUN), fixed);
}
