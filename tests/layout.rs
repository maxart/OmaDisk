//! Exercise pointer targets at the same logical sizes used by the GTK window.
//! The UI scales with text preferences, while the backing buffer scales with DPI.
mod common;

use cairo::{Context, Format, ImageSurface};
use gtk::gdk::Key;
use omadisk::{
    map::{Slice, Theme},
    scan::{self, Progress, ROOT},
    ui::*,
};
use std::{fs, path::PathBuf, sync::Arc, time::Instant};

fn app(count: usize) -> App {
    App::new(
        Settings {
            reduced: true,
            ..Settings::default()
        },
        (0..count)
            .map(|i| Disk::folder(PathBuf::from(format!("/example/disk-{i}"))))
            .collect(),
    )
}

fn render(a: &mut App, width: i32, height: i32, density: i32) -> ImageSurface {
    let surface = ImageSurface::create(Format::ARgb32, width * density, height * density).unwrap();
    surface.set_device_scale(density.into(), density.into());
    let cr = Context::new(&surface).unwrap();
    a.draw(&cr, width.into(), height.into(), Instant::now());
    cr.status().unwrap();
    for (r, t) in &a.zones {
        assert!(
            r.0 >= -0.01
                && r.1 >= -0.01
                && r.2 > 0.
                && r.3 > 0.
                && r.right() <= width as f64 + 0.01
                && r.bottom() <= height as f64 + 0.01,
            "{t:?} at {r:?} overflows a {width}×{height} window"
        );
    }
    surface
}

fn zone(a: &App, target: Target) -> (f64, f64, f64, f64) {
    let r = a
        .zones
        .iter()
        .rev()
        .find(|(_, t)| *t == target)
        .unwrap_or_else(|| panic!("missing {target:?} at {:?}", a.geometry))
        .0;
    (r.0, r.1, r.2, r.3)
}
fn tap(a: &mut App, t: Target) {
    let (x, y, w, h) = zone(a, t);
    let (x, y) = (x + w / 2., y + h / 2.);
    assert_eq!(a.target(x, y), t);
    a.press(x, y, 1);
    a.release(x, y, false);
}

const WINDOWS: [(i32, i32, i32); 5] = [
    (600, 420, 1),
    (686, 840, 2),
    (920, 660, 1),
    (1398, 840, 2),
    (2048, 1200, 1),
];

#[test]
fn fixed_flat_buttons_across_tiled_fullscreen_and_hidpi_windows() {
    let mut a = app(3);
    for (w, h, d) in WINDOWS {
        let mut image = render(&mut a, w, h, d);
        assert_eq!(a.geometry.scale, 1.);
        let (x, y, bw, bh) = zone(&a, Target::Source(0));
        assert_eq!((bw, bh), (82., 36.));
        let (mx, my, mw, mh) = zone(&a, Target::SourceMenu(0));
        assert_eq!((mx, my, mw, mh), (x + bw, y, 34., 36.));
        let row = a
            .zones
            .iter()
            .find(|(_, t)| *t == Target::Source(0))
            .unwrap()
            .0;
        assert_eq!(row.3, 72.);
        assert!(row.2 <= 848.);
        assert_eq!(a.target(row.0 + 15., row.cy()), Target::Source(0));
        assert_eq!(a.target(20., 25.), Target::None);
        assert_eq!(zone(&a, Target::Settings).3, 36.);
        // Sample the solid interior, clear of the text and rounded corners.
        let stride = image.stride() as usize;
        let data = image.data().unwrap();
        let pixel = |dx: f64, dy: f64| {
            let at = ((y + dy) * d as f64) as usize * stride + ((x + dx) * d as f64) as usize * 4;
            &data[at..at + 4]
        };
        assert_ne!(pixel(12., 8.), pixel(12., -4.));
        assert_eq!(pixel(12., 8.), pixel(12., 28.));
    }
    a.text_scale = 1.25;
    render(&mut a, 920, 660, 2);
    assert_eq!(zone(&a, Target::Source(0)).3, 45.);
    assert_eq!(zone(&a, Target::Settings).3, 45.);
}

#[test]
fn only_the_map_and_content_area_grow_with_the_window() {
    let tree = Arc::new(common::volume());
    for theme in [Theme::Graphite, Theme::Orchid, Theme::Omarchy] {
        let mut a = app(1);
        a.settings.theme = theme;
        a.sources[0].result = Some(Session::new(tree.clone(), theme, 240.));
        a.show(0);
        let mut previous = 0.;
        for (w, h, d) in WINDOWS {
            render(&mut a, w, h, d);
            let g = a.geometry;
            assert!(g.radius > previous);
            previous = g.radius;
            assert!((244. ..=372.).contains(&g.panel.2));
            assert!(g.tray.right() < g.panel.0 && g.tray.2 <= 572.);
            assert!(g.cy + g.radius <= g.tray.1 && g.cy - g.radius >= Geometry::TOOLBAR);
            assert_eq!(a.target(g.cx, g.cy), Target::Hub);
            assert_eq!(zone(&a, Target::Overview).3, 34.);
            assert_eq!(zone(&a, Target::Refresh).3, 36.);
            assert_eq!(
                zone(&a, Target::Row(Slice::Entry(tree.children(ROOT)[0]))).3,
                30.
            );
            let free = zone(&a, Target::Row(Slice::Free));
            assert!(free.1 > zone(&a, Target::Details).1);
            assert_eq!(g.tray.3, 52.);
        }
        a.open_preferences();
        for (w, h, d) in WINDOWS {
            render(&mut a, w, h, d);
            assert_eq!(zone(&a, Target::Pref(Pref::Follow)).3, 55.);
        }
        a.close_preferences();
        assert_eq!(a.session().unwrap().id(), ROOT);
    }
}

#[test]
fn overflowing_breadcrumb_is_a_scrollable_menu_of_real_ancestors() {
    let dir = tempfile::tempdir().unwrap();
    let mut path = dir.path().to_owned();
    let mut paths = vec![path.clone()];
    for i in 1..30 {
        path.push(format!("Long directory name {i}"));
        paths.push(path.clone());
    }
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("entry"), b"test").unwrap();
    let tree = Arc::new(scan::scan(dir.path(), false, &Progress::default()).unwrap());
    let mut a = app(1);
    a.sources[0].result = Some(Session::new(tree.clone(), a.settings.theme, 240.));
    a.show(0);
    let leaf = tree.find(&path).unwrap();
    a.go(leaf);
    render(&mut a, 600, 420, 1);
    let last_hidden = a
        .zones
        .iter()
        .find_map(|(_, t)| {
            if let Target::Ancestors(id) = t {
                Some(*id)
            } else {
                None
            }
        })
        .unwrap();
    assert!(paths.contains(&tree.path(last_hidden)));
    assert_ne!(last_hidden, leaf);
    tap(&mut a, Target::Ancestors(last_hidden));
    let Some(Overlay::Menu(menu)) = &a.overlay else {
        panic!()
    };
    let last = menu.choices.len() - 1;
    assert!(last > 15);
    render(&mut a, 600, 420, 1);
    assert!(!a.zones.iter().any(|(_, t)| *t == Target::Menu(last)));
    a.key(Key::End, false, false, false);
    render(&mut a, 600, 420, 1);
    tap(&mut a, Target::Menu(last));
    assert_eq!(a.session().unwrap().id(), last_hidden);
    a.key(Key::Left, false, false, true);
    assert_eq!(a.session().unwrap().id(), leaf);
}

#[test]
fn tab_reaches_split_controls_and_arrows_keep_the_selected_source_visible() {
    let mut a = app(15);
    render(&mut a, 920, 870, 1);
    a.key(Key::End, false, false, false);
    render(&mut a, 600, 420, 1);
    assert_eq!(a.selected(), Target::Source(14));
    assert_eq!(zone(&a, Target::Source(14)).3, 36.);
    a.key(Key::F10, false, true, false);
    render(&mut a, 600, 420, 1);
    assert!(matches!(a.overlay, Some(Overlay::Menu(_))));
    a.key(Key::Escape, false, false, false);
    render(&mut a, 600, 420, 1);
    a.key(Key::Tab, false, false, false);
    assert_eq!(a.focus, Some(Target::SourceMenu(14)));
    a.key(Key::ISO_Left_Tab, false, true, false);
    assert_eq!(a.focus, Some(Target::Source(14)));
    a.key(Key::Tab, false, false, false);
    a.key(Key::space, false, false, false);
    let Some(Overlay::Menu(menu)) = &a.overlay else {
        panic!()
    };
    assert_eq!(menu.anchor, Some(Target::SourceMenu(14)));
    assert!(a.effects.is_empty());
    a.key(Key::Escape, false, false, false);
    render(&mut a, 600, 420, 1);
    a.key(Key::Tab, false, false, false);
    assert_eq!(a.focus, Some(Target::Help));
    a.key(Key::Tab, false, false, false);
    assert_eq!(a.focus, Some(Target::Settings));
    a.key(Key::Return, false, false, false);
    render(&mut a, 600, 420, 1);
    assert!(a.preferences.is_some());
    a.key(Key::Escape, false, false, false);
    assert!(a.focus.is_none());
    assert!(a.effects.is_empty());
}

#[test]
fn narrow_tiles_reflow_the_list_and_keep_dialog_actions_in_bounds() {
    let tree = Arc::new(common::volume());
    let min = (Geometry::MIN_WIDTH as i32, Geometry::MIN_HEIGHT as i32);
    for theme in [Theme::Graphite, Theme::Orchid, Theme::Omarchy] {
        let mut a = app(4);
        a.settings.theme = theme;
        a.sources[0].result = Some(Session::new(tree.clone(), theme, 220.));
        for (w, h) in [
            min,
            (480, 360),
            (448, 805),
            (599, 543),
            (599, 544),
            (600, 324),
        ] {
            a.overview();
            a.motion(4., 4.);
            render(&mut a, w, h, 1);
            assert_eq!(zone(&a, Target::Source(0)).3, 36.);
            tap(&mut a, Target::Network);
            render(&mut a, w, h, 1);
            a.key(Key::Escape, false, false, false);
            a.show(0);
            render(&mut a, w, h, 1);
            let g = a.geometry;
            assert!(g.cy + g.radius < g.tray.1);
            if g.stacked {
                assert!(g.cy + g.radius <= g.panel.1);
            } else {
                assert!(g.cx + g.radius <= g.panel.0);
            }
            assert!(g.panel.bottom() <= g.tray.1 || g.tray.right() <= g.panel.0);
            for sheet in [
                Overlay::Details,
                Overlay::Help,
                Overlay::Hidden,
                Overlay::Cloud,
                Overlay::SecureInfo,
                Overlay::SecureWarning,
            ] {
                a.overlay = Some(sheet);
                render(&mut a, w, h, 1);
                if matches!(a.overlay, Some(Overlay::SecureWarning)) {
                    assert!(zone(&a, Target::Dismiss).0 < zone(&a, Target::ConfirmSecure).0);
                }
                a.key(Key::Escape, false, false, false);
            }
            a.open_preferences();
            for section in Section::ALL {
                a.click(Target::Pref(Pref::Page(section)), false);
                render(&mut a, w, h, 1);
                a.key(Key::End, false, false, false);
                render(&mut a, w, h, 1);
            }
            a.key(Key::f, true, false, false);
            render(&mut a, w, h, 1);
            a.close_preferences();
        }
    }
}

#[test]
fn source_pin_and_popup_stay_separate_from_the_scan_action() {
    let mut a = app(2);
    render(&mut a, 920, 660, 1);
    tap(&mut a, Target::Pin(0));
    assert_eq!(a.settings.pins, vec![a.sources[0].disk.path.clone()]);
    assert!(a.sources[0].scan.is_none());
    render(&mut a, 920, 660, 1);
    tap(&mut a, Target::Network);
    for (w, h) in [(920, 660), (1398, 840), (448, 805)] {
        render(&mut a, w, h, 1);
        let (x, _, width, _) = zone(&a, Target::Network);
        let (mx, _, mw, _) = zone(&a, Target::Menu(0));
        assert!(((mx + mw + 6.) - (x + width)).abs() < 0.01);
    }
    a.key(Key::Escape, false, false, false);
    assert!(a.sources.iter().all(|s| s.scan.is_none()));
}
