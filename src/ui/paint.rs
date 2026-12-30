//! Shared vector drawing code for the GTK drawing area and headless snapshots.
use crate::map::{Color, Theme};
use cairo::{Context, LineCap, LineJoin, LinearGradient};
use gtk::{
    glib::translate::{ToGlibPtr, from_glib_full},
    pango,
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[link(name = "pangocairo-1.0")]
unsafe extern "C" {
    fn pango_cairo_create_layout(cr: *mut cairo::ffi::cairo_t) -> *mut pango::ffi::PangoLayout;
    fn pango_cairo_show_layout(cr: *mut cairo::ffi::cairo_t, layout: *mut pango::ffi::PangoLayout);
}

pub const C: fn(u32) -> Color = Color::hex;
pub const WHITE: Color = Color::hex(0xffffff);
pub const BLACK: Color = Color::hex(0x000000);

#[derive(Clone, Copy, Default, Debug)]
pub struct Rect(pub f64, pub f64, pub f64, pub f64);

impl Rect {
    pub fn right(self) -> f64 {
        self.0 + self.2
    }
    pub fn bottom(self) -> f64 {
        self.1 + self.3
    }
    pub fn cx(self) -> f64 {
        self.0 + self.2 * 0.5
    }
    pub fn cy(self) -> f64 {
        self.1 + self.3 * 0.5
    }
    pub fn has(self, x: f64, y: f64) -> bool {
        x >= self.0 && x < self.right() && y >= self.1 && y < self.bottom()
    }
    pub fn inset(self, n: f64) -> Self {
        Self(self.0 + n, self.1 + n, self.2 - 2. * n, self.3 - 2. * n)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color,
    pub pane: Color,
    pub fg: Color,
    pub sub: Color,
    pub faint: Color,
    pub accent: Color,
    pub line: Color,
    pub select: Color,
    pub pop: Color,
    pub orchid: bool,
    pub native: bool,
    pub selected_text: Color,
    pub danger: Color,
    pub gauges: [Color; 4],
}

impl Palette {
    pub fn new(theme: Theme, system: crate::theme::Colors) -> Self {
        if theme == Theme::Orchid {
            Self {
                bg: C(0x21172f),
                pane: C(0x302342),
                fg: C(0xf5f1ff),
                sub: C(0xc2b1d2),
                faint: C(0x9886aa),
                accent: C(0x9c74ff),
                line: C(0x48365c),
                select: C(0x493558),
                pop: C(0x37284a),
                orchid: true,
                native: false,
                selected_text: C(0xf5f1ff),
                danger: C(0xff6878),
                gauges: [C(0x64ce7b), C(0xffc245), C(0xff8a23), C(0xff484b)],
            }
        } else if theme == Theme::Omarchy {
            let (bg, fg, accent) = (system.background, system.foreground, system.accent);
            Self {
                bg,
                pane: bg,
                fg,
                sub: bg.mix(fg, 0.78).readable_on(bg, 4.5),
                faint: bg.mix(fg, 0.58).readable_on(bg, 4.5),
                accent,
                line: bg.mix(fg, 0.13),
                select: system.selection,
                pop: system.surface,
                orchid: false,
                native: true,
                selected_text: system.selected_text,
                danger: system.red.readable_on(bg, 4.5),
                gauges: [system.green, system.yellow, system.orange, system.red]
                    .map(|c| c.readable_on(bg, 4.5)),
            }
        } else {
            Self {
                bg: C(0x272a2e),
                pane: C(0x272a2e),
                fg: C(0xe9edf0),
                sub: C(0xb2bcc3),
                faint: C(0x8b979e),
                accent: C(0x538bea),
                line: C(0x373e44),
                select: C(0x3a464f),
                pop: C(0x30383f),
                orchid: false,
                native: false,
                selected_text: C(0xe9edf0),
                danger: C(0xff5258),
                gauges: [C(0x64ce7b), C(0xffc245), C(0xff8a23), C(0xff484b)],
            }
        }
    }
}

pub struct Paint<'a> {
    pub cr: &'a Context,
    pub pal: Palette,
    layout: pango::Layout,
    font: pango::FontDescription,
    last: (f64, bool),
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl<'a> Paint<'a> {
    pub fn new(cr: &'a Context, pal: Palette) -> Self {
        cr.set_line_cap(LineCap::Round);
        cr.set_line_join(LineJoin::Round);
        // SAFETY: the context remains alive for this scope. PangoCairo
        // returns an owned GObject, released by the gtk-rs layout wrapper.
        let layout: pango::Layout =
            unsafe { from_glib_full(pango_cairo_create_layout(cr.to_raw_none())) };
        layout.set_single_paragraph_mode(true);
        layout.set_auto_dir(false);
        layout.set_ellipsize(pango::EllipsizeMode::Middle);
        let mut font = pango::FontDescription::new();
        font.set_family("Adwaita Sans, Noto Sans, sans-serif");
        Self {
            cr,
            pal,
            layout,
            font,
            last: (0., false),
        }
    }

    pub fn ink(&self, c: Color, a: f64) {
        self.cr.set_source_rgba(c.0, c.1, c.2, a);
    }
    pub fn fill(&self, c: Color) {
        self.ink(c, 1.);
        let _ = self.cr.fill();
    }
    pub fn line(&self, c: Color, width: f64) {
        self.ink(c, 1.);
        self.cr.set_line_width(width);
        let _ = self.cr.stroke();
    }
    pub fn round(&self, r: Rect, rad: f64) {
        let Rect(x, y, w, h) = r;
        let c = self.cr;
        c.new_sub_path();
        if rad < 0.1 {
            c.rectangle(x, y, w, h);
        } else {
            let rad = rad.min(h * 0.5).min(w * 0.5).max(0.);
            c.arc(x + w - rad, y + rad, rad, -FRAC_PI_2, 0.);
            c.arc(x + w - rad, y + h - rad, rad, 0., FRAC_PI_2);
            c.arc(x + rad, y + h - rad, rad, FRAC_PI_2, PI);
            c.arc(x + rad, y + rad, rad, PI, PI + FRAC_PI_2);
            c.close_path();
        }
    }
    pub fn rect(&self, r: Rect, rad: f64, c: Color) {
        self.round(r, rad);
        self.fill(c);
    }
    pub fn stroke(&self, r: Rect, rad: f64, c: Color, width: f64) {
        self.round(r, rad);
        self.line(c, width);
    }
    pub fn dot(&self, x: f64, y: f64, r: f64, c: Color) {
        self.cr.new_sub_path();
        self.cr.arc(x, y, r, 0., TAU);
        self.fill(c);
    }
    pub fn ring(&self, x: f64, y: f64, r: f64, c: Color, width: f64) {
        self.cr.new_sub_path();
        self.cr.arc(x, y, r, 0., TAU);
        self.line(c, width);
    }
    pub fn path(&self, points: &[(f64, f64)]) {
        self.cr.move_to(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            self.cr.line_to(x, y);
        }
    }
    pub fn polyline(&self, points: &[(f64, f64)], color: Color, width: f64) {
        self.path(points);
        self.line(color, width);
    }
    pub fn gradient(&self, r: Rect, rad: f64, a: Color, b: Color) {
        self.round(r, rad);
        self.gradient_fill(r.1, r.bottom(), a, b);
    }
    pub fn gradient_fill(&self, y0: f64, y1: f64, a: Color, b: Color) {
        let g = LinearGradient::new(0., y0, 0., y1);
        g.add_color_stop_rgb(0., a.0, a.1, a.2);
        g.add_color_stop_rgb(1., b.0, b.1, b.2);
        let _ = self.cr.set_source(g);
        let _ = self.cr.fill();
    }
    pub fn shadow(&self, r: Rect, rad: f64) {
        for i in 0..12 {
            let offset = i as f64;
            self.round(Rect(r.0, r.1 + 3., r.2, r.3).inset(-offset), rad + offset);
            self.ink(BLACK, 0.052 - offset * 0.004);
            let _ = self.cr.fill();
        }
    }
    fn prepare(&mut self, text: &str, size: f64, bold: bool) {
        if self.last != (size, bold) {
            self.font.set_absolute_size(size * pango::SCALE as f64);
            self.font.set_weight(if bold {
                pango::Weight::Semibold
            } else {
                pango::Weight::Normal
            });
            self.layout.set_font_description(Some(&self.font));
            self.last = (size, bold);
        }
        self.layout.set_text(text);
    }
    pub fn wrap(&mut self, text: &str, width: f64, size: f64) -> Vec<String> {
        self.prepare(text, size, false);
        self.layout.set_width((width * pango::SCALE as f64) as i32);
        self.layout.set_ellipsize(pango::EllipsizeMode::None);
        self.layout.set_wrap(pango::WrapMode::WordChar);
        let lines = self
            .layout
            .lines_readonly()
            .into_iter()
            .map(|line| {
                let start = line.start_index() as usize;
                text[start..start + line.length() as usize]
                    .trim_end()
                    .to_owned()
            })
            .collect();
        self.layout.set_ellipsize(pango::EllipsizeMode::Middle);
        lines
    }
    pub fn measure(&mut self, text: &str, size: f64, bold: bool) -> f64 {
        self.prepare(text, size, bold);
        self.layout.set_width(-1);
        self.layout.pixel_size().0 as f64
    }
    pub fn text(&mut self, text: &str, r: Rect, size: f64, bold: bool, c: Color, align: Align) {
        if r.2 <= 0. || text.is_empty() {
            return;
        }
        self.prepare(text, size, bold);
        self.layout.set_width((r.2 * pango::SCALE as f64) as i32);
        self.layout.set_alignment(match align {
            Align::Left => pango::Alignment::Left,
            Align::Center => pango::Alignment::Center,
            Align::Right => pango::Alignment::Right,
        });
        let h = self.layout.pixel_size().1 as f64;
        self.ink(c, 1.);
        self.cr.move_to(r.0.round(), (r.cy() - h / 2.).round());
        // SAFETY: both borrowed objects live through this synchronous call.
        unsafe { pango_cairo_show_layout(self.cr.to_raw_none(), self.layout.to_glib_none().0) };
    }

    pub fn left(&mut self, s: &str, r: Rect, size: f64, c: Color) {
        self.text(s, r, size, false, c, Align::Left);
    }
    pub fn center(&mut self, s: &str, r: Rect, size: f64, c: Color) {
        self.text(s, r, size, false, c, Align::Center);
    }
    pub fn right(&mut self, s: &str, r: Rect, size: f64, c: Color) {
        self.text(s, r, size, false, c, Align::Right);
    }
}
