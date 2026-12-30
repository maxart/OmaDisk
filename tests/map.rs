mod common;

use omadisk::{
    map::{Cuts, Focus, Map, Slice, Theme, Tween},
    scan::ROOT,
};
use std::f64::consts::TAU;

#[test]
fn reported_free_fraction_survives_shared_extents() {
    let mut t = common::volume();
    let space = t.space.as_mut().unwrap();
    space.total = 100_000_000;
    space.free = 30_000_000;
    assert!(t.exceeds_volume_usage());
    let m = Map::new(&t, Focus::default(), Cuts::default(), Theme::Graphite, 250.);
    assert!((m.get(Slice::Free).unwrap().width - 0.30).abs() < 1e-8);
    let sum: f64 = m
        .petals
        .iter()
        .filter(|p| p.depth == 1)
        .map(|p| p.width)
        .sum();
    // The tail is too narrow to draw at this radius.
    let omitted = m.tails[&ROOT].bytes as f64 / t.node(ROOT).bytes as f64;
    assert!((sum - 0.70 * (1. - omitted)).abs() < 1e-6);
}

#[test]
fn hit_every_rendered_sector_and_zoom_back() {
    let t = common::volume();
    let root = Map::new(&t, Focus::default(), Cuts::default(), Theme::Graphite, 250.);
    assert!(root.petals.len() > 45);
    for p in &root.petals {
        let r = (p.inner + p.outer) * 0.5;
        let a = p.middle() * TAU;
        assert_eq!(root.hit(r * a.cos(), r * a.sin()), Some(p.key));
        assert!(p.outer <= 1. && p.inner < p.outer && p.width > 0.);
    }
    let target = root.get(Slice::Entry(t.children(ROOT)[0])).unwrap();
    let detail = Map::new(
        &t,
        target.focus().unwrap(),
        Cuts::default(),
        Theme::Graphite,
        250.,
    );
    assert!((detail.focus.start + 0.5 - target.middle()).abs() < 1e-10);
    for zoom in [
        Tween::between(&root, &detail),
        Tween::between(&detail, &root),
    ] {
        for i in 0..30 {
            for p in zoom.frame(i as f64 / 30. * zoom.duration) {
                assert!(p.inner <= p.outer && p.width >= 0.);
            }
        }
    }
}

#[test]
fn collected_items_leave_gaps_and_ancestors_shrink() {
    let t = common::volume();
    let mut c = Cuts::default();
    let first = t.children(ROOT)[0];
    let child = t.children(first)[0];
    c.add(&t, child);
    let m = Map::new(&t, Focus::default(), c, Theme::Graphite, 250.);
    assert_eq!(m.total, t.space.unwrap().used() - t.node(child).bytes);
    assert!(m.get(Slice::Entry(child)).is_none());
    assert!(m.get(Slice::Entry(first)).unwrap().width < 0.01);
}
