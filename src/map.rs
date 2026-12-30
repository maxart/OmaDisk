//! The disk map lives in turns and normalized radii. No filesystem work or
//! traversal of invisible descendants is needed during a frame or hit test.
use crate::scan::{Id, Kind, ROOT, Tree};
use std::collections::HashMap;
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub f64, pub f64, pub f64);

impl Color {
    pub const fn hex(rgb: u32) -> Self {
        Color(
            ((rgb >> 16) & 255) as f64 / 255.,
            ((rgb >> 8) & 255) as f64 / 255.,
            (rgb & 255) as f64 / 255.,
        )
    }
    pub fn mix(self, b: Self, t: f64) -> Self {
        let f = |a, b| a + (b - a) * t;
        Self(f(self.0, b.0), f(self.1, b.1), f(self.2, b.2))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    #[default]
    Graphite,
    Orchid,
    Omarchy,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Slice {
    Entry(Id),
    Small(Id),
    Hidden,
    Free,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus {
    pub id: Id,
    pub start: f64,
    pub hue: f64,
    pub spread: f64,
    pub color: Option<Color>,
}

impl Default for Focus {
    fn default() -> Self {
        Self {
            id: ROOT,
            start: 0.,
            hue: 0.,
            spread: 1.,
            color: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Petal {
    pub key: Slice,
    pub start: f64,
    pub width: f64,
    pub inner: f64,
    pub outer: f64,
    pub color: Color,
    pub opacity: f64,
    pub depth: usize,
    pub hue: f64,
    pub spread: f64,
}

impl Petal {
    pub fn end(self) -> f64 {
        self.start + self.width
    }
    pub fn middle(self) -> f64 {
        self.start + self.width / 2.
    }
    pub fn focus(self) -> Option<Focus> {
        if let Slice::Entry(id) = self.key {
            return Some(Focus {
                id,
                start: self.middle() - 0.5,
                hue: self.hue,
                spread: self.spread.max(0.12),
                color: Some(self.color),
            });
        }
        None
    }
    pub fn lerp(self, to: Self, t: f64) -> Self {
        let f = |a, b| a + (b - a) * t;
        Self {
            start: f(self.start, to.start),
            width: f(self.width, to.width),
            inner: f(self.inner, to.inner),
            outer: f(self.outer, to.outer),
            opacity: f(self.opacity, to.opacity),
            color: self.color.mix(to.color, t),
            ..to
        }
    }
}

fn spectrum(pos: f64, depth: usize, theme: Theme) -> Color {
    let stops: &[(f64, u32)] = if theme == Theme::Orchid {
        &[
            (0., 0x817cff),
            (0.12, 0xb047ef),
            (0.215, 0xf151be),
            (0.29, 0xff707a),
            (0.38, 0xff9653),
            (0.49, 0xffdc5c),
            (0.59, 0xd6e853),
            (0.68, 0x65d97b),
            (0.77, 0x32d3a2),
            (0.84, 0x27c9e6),
            (0.92, 0x397eff),
            (1., 0x817cff),
        ]
    } else {
        &[
            (0., 0xff4277),
            (0.08, 0xff8b66),
            (0.165, 0xffbd5c),
            (0.255, 0xfffe5c),
            (0.325, 0xc9fa51),
            (0.435, 0x53ff42),
            (0.50, 0x46fb89),
            (0.56, 0x42ffdc),
            (0.635, 0x49cdff),
            (0.702, 0x4d62ff),
            (0.735, 0x4a33ff),
            (0.808, 0xb33efa),
            (0.87, 0xf044ed),
            (0.955, 0xff368c),
            (1., 0xff4277),
        ]
    };
    let p = pos.rem_euclid(1.);
    let i = stops
        .partition_point(|&(x, _)| x < p)
        .clamp(1, stops.len() - 1);
    let (x, a) = stops[i - 1];
    let (y, b) = stops[i];
    let amount = if theme == Theme::Orchid {
        depth as f64 * 0.065
    } else {
        depth.min(6) as f64 * 0.058
    };
    Color::hex(a)
        .mix(Color::hex(b), (p - x) / (y - x))
        .mix(Color::hex(0xffffff), amount.min(0.48))
}

pub fn color(tree: &Tree, id: Id, hue: f64, depth: usize, theme: Theme) -> Color {
    match tree.node(id).kind {
        Kind::Restricted => Color::hex(0xb666db),
        Kind::Directory => spectrum(hue, depth, theme),
        Kind::Mount => Color::hex(0x6c7d96),
        Kind::File if theme == Theme::Orchid => spectrum(hue, depth + 1, theme),
        Kind::Symlink => Color::hex(0x92a1b5),
        _ => Color::hex(0x818183),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Cuts(pub HashMap<Id, u64>);

impl Cuts {
    pub fn add(&mut self, tree: &Tree, mut id: Id) {
        let bytes = tree.node(id).bytes;
        loop {
            let sum = self.0.entry(id).or_default();
            *sum = sum.saturating_add(bytes);
            if id == ROOT {
                break;
            }
            id = tree.node(id).parent;
        }
    }

    pub fn bytes(&self, tree: &Tree, id: Id) -> u64 {
        tree.node(id)
            .bytes
            .saturating_sub(self.0.get(&id).copied().unwrap_or(0))
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Tail {
    pub start: usize,
    pub bytes: u64,
}

#[derive(Default, Debug, Clone)]
pub struct Map {
    pub petals: Vec<Petal>,
    pub index: HashMap<Slice, usize>,
    pub tails: HashMap<Id, Tail>,
    pub center: f64,
    pub total: u64,
    pub focus: Focus,
    pub theme: Theme,
    pub cuts: Cuts,
}

impl Map {
    pub fn new(tree: &Tree, focus: Focus, cuts: Cuts, theme: Theme, radius: f64) -> Self {
        let root = focus.id == ROOT;
        let hidden = if root { tree.hidden() } else { 0 };
        let disk = root && tree.is_volume && !tree.apparent;
        // File allocations can exceed physical usage when blocks are shared
        // or compressed. Keep the free sector tied to statvfs even then.
        let offset = if disk {
            tree.space
                .map_or(0., |s| s.free as f64 / s.total.max(1) as f64)
        } else {
            0.
        };
        let used = tree.node(focus.id).bytes.saturating_add(hidden);
        let visible = cuts.bytes(tree, focus.id);
        let mut layout = Self {
            center: if theme == Theme::Orchid { 0.20 } else { 0.164 },
            total: visible.saturating_add(hidden),
            focus,
            theme,
            cuts,
            ..Self::default()
        };
        let base = focus.start
            - if root && theme == Theme::Orchid {
                0.25
            } else {
                0.
            };
        let pct = |b: u64| (1. - offset) * (b as f64 / used.max(1) as f64);
        let start = base + offset;
        let ring = Petal {
            key: Slice::Entry(focus.id),
            start,
            width: pct(visible),
            inner: 0.,
            outer: layout.center,
            color: Color::hex(0xffffff),
            opacity: 1.,
            depth: 0,
            hue: focus.hue + focus.spread * offset,
            spread: focus.spread * pct(visible),
        };
        if offset > 0. {
            layout.push(Petal {
                key: Slice::Free,
                start: base,
                width: offset,
                inner: layout.center,
                outer: layout.edge(1),
                opacity: 0.,
                color: Color::hex(0xb4bcc1),
                ..ring
            });
        }
        layout.branch(tree, ring, radius);
        if hidden > 0 {
            layout.push(Petal {
                key: Slice::Hidden,
                start: start + pct(visible),
                width: pct(hidden),
                inner: layout.center,
                outer: layout.edge(1),
                opacity: 0.47,
                color: Color::hex(0xa352ac),
                ..ring
            });
        }
        layout
    }

    fn edge(&self, index: usize) -> f64 {
        if self.theme == Theme::Orchid {
            self.center + index as f64 * (1. - self.center) / 6.
        } else {
            self.center + (index.min(5) as f64 * 0.121) + index.saturating_sub(5) as f64 * 0.0288
        }
    }

    fn push(&mut self, petal: Petal) {
        if petal.width > 0.0000001 {
            self.index.insert(petal.key, self.petals.len());
            self.petals.push(petal);
        }
    }

    fn branch(&mut self, tree: &Tree, parent: Petal, radius: f64) {
        let Slice::Entry(id) = parent.key else { return };
        let children = tree.children(id);
        let depth = parent.depth;
        let inner = self.edge(depth);
        let outer = self.edge(depth + 1);
        if children.is_empty() || outer > 1.001 {
            return;
        }
        let avail = self.cuts.bytes(tree, id);
        let ratio = parent.width / avail.max(1) as f64;
        let hue_ratio = parent.spread / avail.max(1) as f64;
        let threshold = if self.theme == Theme::Orchid {
            1.7
        } else if depth >= 5 {
            1.45
        } else {
            2.15
        };
        let min_width = threshold / (radius.max(60.) * outer * TAU);
        let mut consumed = 0u64;
        for (k, &child) in children.iter().enumerate() {
            let n = tree.node(child);
            let bytes = self.cuts.bytes(tree, child);
            let start = parent.start + consumed as f64 * ratio;
            let hue = parent.hue + consumed as f64 * hue_ratio;
            if n.bytes as f64 * ratio < min_width {
                let tail = if n.bytes == 0 {
                    0
                } else {
                    avail.saturating_sub(consumed)
                };
                self.tails.insert(
                    id,
                    Tail {
                        start: k,
                        bytes: tail,
                    },
                );
                if tail as f64 * ratio > min_width * 0.43 {
                    let spread = tail as f64 * hue_ratio;
                    self.push(Petal {
                        key: Slice::Small(id),
                        start,
                        width: tail as f64 * ratio,
                        inner,
                        outer,
                        color: spectrum(hue + spread * 0.5, depth, self.theme),
                        opacity: 0.32,
                        depth: depth + 1,
                        hue,
                        spread,
                    });
                }
                break;
            }
            if bytes == 0 {
                continue;
            }
            let spread = bytes as f64 * hue_ratio;
            let p = Petal {
                key: Slice::Entry(child),
                start,
                width: bytes as f64 * ratio,
                inner,
                outer,
                color: color(tree, child, hue + spread * 0.5, depth, self.theme),
                opacity: 1.,
                depth: depth + 1,
                hue,
                spread,
            };
            self.push(p);
            if n.dir() {
                self.branch(tree, p, radius);
            }
            consumed = consumed.saturating_add(bytes);
        }
    }

    pub fn get(&self, key: Slice) -> Option<Petal> {
        self.index.get(&key).map(|&i| self.petals[i])
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<Slice> {
        let r = x.hypot(y);
        if r < self.center || r > 1. {
            return None;
        }
        let a = y.atan2(x) / TAU;
        self.petals
            .iter()
            .find(|p| r >= p.inner && r < p.outer && (a - p.start).rem_euclid(1.) < p.width)
            .map(|p| p.key)
    }
}

pub fn ease(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

#[derive(Debug, Clone)]
pub struct Tween {
    pub duration: f64,
    pairs: Vec<(Petal, Petal)>,
    zoom: bool,
}

impl Tween {
    pub fn reveal(map: &Map) -> Self {
        let center = map.center;
        let mut pairs = vec![];
        for &p in &map.petals {
            pairs.push((
                Petal {
                    inner: center,
                    outer: center,
                    start: map.focus.start,
                    width: 0.,
                    opacity: 0.,
                    ..p
                },
                p,
            ));
        }
        Self {
            duration: 0.46,
            pairs,
            zoom: false,
        }
    }

    pub fn between(old: &Map, new: &Map) -> Self {
        if old.focus.id != new.focus.id {
            if let Some(anchor) = old.get(Slice::Entry(new.focus.id)) {
                return Self::zoom(old, new, anchor, false);
            }
            if let Some(anchor) = new.get(Slice::Entry(old.focus.id)) {
                return Self::zoom(new, old, anchor, true);
            }
            return Self::reveal(new);
        }
        let mut pairs = vec![];
        for &p in &old.petals {
            let dest = new.get(p.key).unwrap_or(Petal {
                opacity: 0.,
                width: 0.,
                ..p
            });
            pairs.push((p, dest));
        }
        for &p in &new.petals {
            if old.get(p.key).is_none() {
                pairs.push((
                    Petal {
                        opacity: 0.,
                        width: 0.,
                        ..p
                    },
                    p,
                ));
            }
        }
        Self {
            duration: 0.29,
            pairs,
            zoom: false,
        }
    }

    fn zoom(overview: &Map, detail: &Map, anchor: Petal, reverse: bool) -> Self {
        let mut pairs = vec![];
        for &p in &overview.petals {
            let end = if p.key == anchor.key {
                Petal {
                    start: anchor.middle() - 0.5,
                    width: 1.,
                    inner: 0.,
                    outer: detail.center,
                    opacity: 0.,
                    ..p
                }
            } else {
                detail.get(p.key).unwrap_or(Petal { opacity: 0., ..p })
            };
            pairs.push((p, end));
        }
        for &q in &detail.petals {
            if overview.get(q.key).is_some() {
                continue;
            }
            let start = anchor.start + (q.start - detail.focus.start) * anchor.width;
            let begin = Petal {
                start,
                width: q.width * anchor.width,
                opacity: 0.,
                inner: overview.edge(q.depth + anchor.depth - 1).min(1.),
                outer: overview.edge(q.depth + anchor.depth).min(1.),
                ..q
            };
            pairs.push((begin, q));
        }
        if reverse {
            for pair in &mut pairs {
                std::mem::swap(&mut pair.0, &mut pair.1);
            }
        }
        Self {
            duration: 0.55,
            pairs,
            zoom: true,
        }
    }

    pub fn frame(&self, time: f64) -> impl Iterator<Item = Petal> + '_ {
        let t = time / self.duration;
        let move_t = if self.zoom {
            ease((t - 0.11) / 0.84)
        } else {
            ease(t)
        };
        self.pairs.iter().map(move |&(from, to)| {
            let mut p = from.lerp(to, move_t);
            if self.zoom && from.start == to.start && from.width == to.width {
                if to.opacity == 0. {
                    p.opacity = from.opacity * (1. - ease(t * 2.8));
                }
                if from.opacity == 0. {
                    p.opacity = to.opacity * ease((t - 0.62) * 2.8);
                }
            }
            p
        })
    }
}
