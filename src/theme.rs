//! Omarchy rewrites its active theme directory by renaming a staged tree.
//! Observe the containing directories too, then reattach after every switch.
use crate::{disk, map::Color};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub background: Color,
    pub foreground: Color,
    pub accent: Color,
    pub selection: Color,
    pub selected_text: Color,
    pub surface: Color,
    pub red: Color,
    pub yellow: Color,
    pub orange: Color,
    pub green: Color,
    pub cyan: Color,
    pub blue: Color,
    pub magenta: Color,
}

impl Color {
    fn luminance(self) -> f64 {
        let f = |c: f64| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        f(self.0) * 0.2126 + f(self.1) * 0.7152 + f(self.2) * 0.0722
    }
    pub fn contrast(self, other: Self) -> f64 {
        let a = self.luminance();
        let b = other.luminance();
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    pub fn ink(self) -> Self {
        if self.luminance() > 0.179 {
            Color::hex(0)
        } else {
            Color::hex(0xffffff)
        }
    }
    pub fn readable_on(self, bg: Color, min: f64) -> Self {
        if self.contrast(bg) >= min {
            return self;
        }
        let to = bg.ink();
        let mut low = 0.;
        let mut high = 1.;
        for _ in 0..8 {
            let k = (low + high) / 2.;
            if self.mix(to, k).contrast(bg) < min {
                low = k;
            } else {
                high = k;
            }
        }
        self.mix(to, high)
    }
    pub fn css(self) -> String {
        let v = |x: f64| (x * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}", v(self.0), v(self.1), v(self.2))
    }
}

fn hex(value: &str) -> Option<Color> {
    let value = value.trim().trim_start_matches(['\'', '"']);
    let raw = value
        .strip_prefix('#')
        .or_else(|| value.strip_prefix("0x"))
        .unwrap_or(value);
    let s = raw.get(..6)?;
    if raw[6..].starts_with(|c: char| !matches!(c, '\'' | '"' | '#' | ' ' | '\t')) {
        return None;
    }
    u32::from_str_radix(s, 16).ok().map(Color::hex)
}

impl Colors {
    pub fn parse(text: &str) -> Option<Self> {
        let fields: HashMap<_, _> = text
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                Some((key.trim(), hex(value)?))
            })
            .collect();
        let bg = *fields.get("background")?;
        let fg = fields.get("foreground")?.readable_on(bg, 4.5);
        let get = |name: &str, fallback: Color| fields.get(name).copied().unwrap_or(fallback);
        let accent = get("accent", get("color4", fg));
        let selection = get(
            "selection",
            get("selection_background", bg.mix(accent, 0.26)),
        );
        let red = get("red", get("color1", Color::hex(0xf36878)));
        let yellow = get("yellow", get("color3", Color::hex(0xffbf45)));
        Some(Self {
            background: bg,
            foreground: fg,
            accent,
            selection,
            selected_text: get("selection_foreground", fg).readable_on(selection, 4.5),
            surface: get("lighter_background", bg.mix(fg, 0.10)),
            red,
            yellow,
            orange: get("orange", red.mix(yellow, 0.5)),
            green: get("green", get("color2", Color::hex(0x62d09a))),
            cyan: get("cyan", get("color6", Color::hex(0x69d5e3))),
            blue: get("blue", get("color4", accent)),
            magenta: get("magenta", get("color5", Color::hex(0xcc83eb))),
        })
    }

    pub fn read(path: &Path) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(path).ok()?)
    }

    pub fn current() -> Self {
        Self::read(&theme_path()).unwrap_or_else(|| {
            Self::parse("background = '#17181b'\nforeground = '#f0f1f7'\naccent = '#ffd60a'")
                .unwrap()
        })
    }

    /// Keep the default spectrum available separately: some Omarchy themes
    /// are completely monochrome, even their status colors.
    pub fn slice(self, position: f64, depth: usize) -> Color {
        let stops = [
            self.red,
            self.orange,
            self.yellow,
            self.green,
            self.cyan,
            self.blue,
            self.magenta,
            self.red,
        ];
        let x = position.rem_euclid(1.) * 7.;
        let i = (x.floor() as usize).min(6);
        stops[i]
            .mix(stops[i + 1], x - i as f64)
            .mix(self.foreground, 0.048 * depth.min(7) as f64)
            .readable_on(self.background, 1.85)
    }
}

pub fn theme_path() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| disk::home().join(".local/state"))
        .join("omarchy/current/theme/colors.toml")
}

pub struct Watch {
    path: PathBuf,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    pending: Cell<bool>,
    apply: Box<dyn Fn(Colors)>,
    last: Cell<Option<Colors>>,
}

impl Watch {
    pub fn new(path: PathBuf, apply: impl Fn(Colors) + 'static) -> Rc<Self> {
        let watch = Rc::new(Self {
            path,
            monitors: RefCell::new(vec![]),
            pending: Cell::new(false),
            apply: Box::new(apply),
            last: Cell::new(None),
        });
        watch.arm();
        watch
    }

    fn arm(self: &Rc<Self>) {
        let mut monitors = Vec::new();
        let mut seen = HashSet::new();
        // Watch the nearest existing ancestor even at a fresh desktop setup.
        for dir in self.path.ancestors().skip(1).filter(|p| p.is_dir()).take(3) {
            if !seen.insert(dir.to_path_buf()) {
                continue;
            }
            let Ok(monitor) = gio::File::for_path(dir).monitor_directory(
                gio::FileMonitorFlags::WATCH_MOVES,
                None::<&gio::Cancellable>,
            ) else {
                continue;
            };
            let weak = Rc::downgrade(self);
            monitor.connect_changed(move |_, f, other, _| {
                if let Some(w) = weak.upgrade()
                    && [f.path(), other.and_then(|o| o.path())]
                        .into_iter()
                        .flatten()
                        .any(|p| {
                            w.path.starts_with(&p)
                                || p.ends_with("theme.generation")
                                || p.ends_with("theme.name")
                        })
                {
                    w.reload();
                }
            });
            monitors.push(monitor);
        }
        for old in self.monitors.replace(monitors) {
            old.cancel();
        }
        if let Some(colors) = Colors::read(&self.path)
            && self.last.replace(Some(colors)) != Some(colors)
        {
            (self.apply)(colors);
        }
    }

    fn reload(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(48), move || {
            if let Some(w) = weak.upgrade() {
                w.pending.set(false);
                w.arm();
            }
        });
    }
}
