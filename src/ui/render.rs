use super::{
    icons::Icon,
    paint::{Align, BLACK, C, Paint, Palette, WHITE},
    *,
};
use crate::{
    disk::{number, size, size_parts},
    map::{self, Color, Petal},
    scan::Kind,
};
use std::f64::consts::TAU;

mod controls;
use controls::Button;
mod menu;
mod overview;
mod panels;
mod preferences;
mod toolbar;
mod tray;

#[derive(Debug, PartialEq)]
struct ChartKey {
    center: (f64, f64),
    radius: f64,
    scale: f64,
    density: f64,
    tint: Option<crate::theme::Colors>,
}

#[derive(Debug)]
pub(super) struct CachedChart {
    key: ChartKey,
    surface: cairo::ImageSurface,
}

pub(super) struct Frame<'a, 'b> {
    a: &'a App,
    p: Paint<'b>,
    g: Geometry,
    hot: Target,
    time: Instant,
    density: f64,
    zones: Vec<(Rect, Target)>,
    rows: usize,
    sources: usize,
    tray: usize,
    tray_rect: Rect,
    overlay_first: usize,
    overlay_max: usize,
}

impl App {
    pub fn draw(&mut self, cr: &cairo::Context, w: f64, h: f64, now: Instant) {
        self.resize(w, h);
        let pal = Palette::new(self.settings.theme, self.colors);
        let mut f = Frame {
            a: self,
            p: Paint::new(cr, pal),
            g: self.geometry,
            hot: self.selected(),
            time: now,
            density: self.display_scale.max(cr.target().device_scale().0).max(1.),
            zones: Vec::with_capacity(48),
            rows: 1,
            sources: 1,
            tray: 1,
            tray_rect: self.geometry.tray,
            overlay_first: 0,
            overlay_max: 0,
        };
        f.p.ink(pal.bg, 1.);
        let _ = cr.paint();
        let _ = cr.save();
        if let Some(view) = &self.preferences {
            f.preferences(view);
        } else {
            if let Some(t) = self.switching {
                let phase = map::ease(now.duration_since(t).as_secs_f64() / 0.3);
                cr.translate((1. - phase) * w * 0.28, 0.);
            }
            if let Some(s) = self.session() {
                if pal.orchid {
                    f.orchid_bg();
                }
                f.chart(s);
                f.toolbar(s);
                f.sidebar(s);
                f.collector();
            } else {
                f.overview();
            }
        }
        if self.preferences.is_none()
            && self.overlay.is_none()
            && self.deleting.is_none()
            && let Some(t) = self.focus
            && let Some(r) = t.control_rect(&f.zones)
        {
            f.p.stroke(
                r.inset(-1.),
                self.corner(10.),
                pal.accent.readable_on(pal.bg, 3.),
                2.,
            );
        }
        let _ = cr.restore();
        f.adornments();
        let Frame {
            zones,
            rows,
            sources,
            tray,
            tray_rect,
            overlay_first,
            overlay_max,
            ..
        } = f;
        self.overlay_max = overlay_max;
        self.overlay_first = overlay_first;
        self.focus = self
            .focus
            .filter(|t| t.control_rect(&zones).is_some() && self.deleting.is_none());
        self.zones = zones;
        self.visible_rows = rows;
        self.visible_sources = sources;
        self.visible_tray = tray;
        self.tray_rect = tray_rect;
    }
}

impl Frame<'_, '_> {
    fn zone(&mut self, r: Rect, t: Target) {
        self.zones.push((r, t));
    }
    fn orchid_bg(&self) {
        let g = self.g;
        self.p.gradient(
            Rect(0., 0., g.width, g.height),
            0.,
            C(0x2a1b3b),
            C(0x191225),
        );
        let cr = self.p.cr;
        cr.arc(g.cx, g.cy, g.radius * 1.04, 0., TAU);
        self.p.ink(BLACK, 0.086);
        let _ = cr.fill();
        self.p.rect(g.panel, self.a.corner(12.), self.p.pal.pane);
        self.p
            .stroke(g.panel, self.a.corner(12.), self.p.pal.line, 1.);
    }

    fn petal_color(&self, session: &Session, p: Petal) -> Color {
        if self.p.pal.native && self.a.settings.themed_map {
            let colors = self.a.colors;
            match p.key {
                Slice::Entry(i) if !session.tree.node(i).dir() => return self.p.pal.faint,
                Slice::Entry(_) | Slice::Small(_) => {
                    return colors.slice(p.hue + p.spread * 0.5, p.depth);
                }
                Slice::Hidden => return colors.magenta,
                _ => {}
            }
        }
        p.color
    }

    fn petal(&self, cr: &cairo::Context, session: &Session, mut p: Petal, hover: bool) {
        if p.width < 0.000005 || p.outer <= p.inner || (p.opacity <= 0.001 && !hover) {
            return;
        }
        p.color = self.petal_color(session, p);
        let g = self.g;
        let pal = self.p.pal;
        let color = if hover && p.key != Slice::Free {
            if p.color.1 < 0.55 {
                p.color.mix(WHITE, 0.26)
            } else {
                p.color.mix(BLACK, 0.31)
            }
        } else {
            p.color
        };
        // Inset by half a divider on every edge. This leaves a true gap
        // between adjacent rings without stroking hundreds of arcs per frame.
        let margin = g.scale
            * if pal.orchid {
                0.61
            } else if p.depth > 5 {
                0.62
            } else {
                0.32
            };
        let gap =
            (margin / (g.radius * (p.inner + p.outer) * 0.5).max(1.)).min(TAU * p.width * 0.3);
        let a = p.start * TAU + gap;
        let b = p.end() * TAU - gap;
        let pad = margin.min(g.radius * (p.outer - p.inner) * 0.35);
        let r0 = p.inner * g.radius + pad;
        let r1 = p.outer * g.radius - pad;
        cr.new_sub_path();
        cr.arc(g.cx, g.cy, r1, a, b);
        cr.arc_negative(g.cx, g.cy, r0, b, a);
        cr.close_path();
        let opacity = if p.key == Slice::Free && hover {
            0.12
        } else {
            p.opacity
        };
        cr.set_source_rgba(color.0, color.1, color.2, opacity);
        if pal.orchid && matches!(p.key,Slice::Entry(id) if session.marked(id).is_some()) {
            let _ = cr.fill_preserve();
            let _ = cr.save();
            cr.clip();
            let w = g.radius;
            let mut d = -2. * w;
            while d < 2. * w {
                cr.move_to(g.cx + d, g.cy - w);
                cr.line_to(g.cx + d + w * 2., g.cy + w);
                d += 9. * g.scale;
            }
            cr.set_source_rgba(0., 0., 0., 0.48 * opacity);
            cr.set_line_width(5. * g.scale);
            let _ = cr.stroke();
            let _ = cr.restore();
        } else {
            let _ = cr.fill();
        }
    }

    fn highlighted(&self) -> Option<Slice> {
        match self.hot {
            Target::Map(k) | Target::Row(k) if self.a.overlay.is_none() => Some(k),
            _ => None,
        }
    }

    /// Reuse the resting map during pointer movement, menu changes and the
    /// countdown. Navigation and Collector changes invalidate the surface.
    fn resting(&self, session: &Session) -> Result<(), cairo::Error> {
        let cr = self.p.cr;
        let g = self.g;
        let density = cr
            .target()
            .device_scale()
            .0
            .max(self.a.display_scale)
            .max(1.);
        let pixels = ((g.radius * 2. + 6.) * density).ceil() as i32;
        if pixels > 2560 {
            for &p in &session.map.petals {
                self.petal(cr, session, p, self.highlighted() == Some(p.key));
            }
            return Ok(());
        }
        let x = ((g.cx - g.radius - 2.) * density).floor() / density;
        let y = ((g.cy - g.radius - 2.) * density).floor() / density;
        let key = ChartKey {
            center: (g.cx, g.cy),
            radius: g.radius,
            scale: g.scale,
            density,
            tint: (self.p.pal.native && self.a.settings.themed_map).then_some(self.a.colors),
        };
        let mut cache = session.cache.borrow_mut();
        if cache.as_ref().is_none_or(|image| image.key != key) {
            let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, pixels, pixels)?;
            surface.set_device_scale(density, density);
            let ctx = cairo::Context::new(&surface)?;
            ctx.translate(-x, -y);
            for &p in &session.map.petals {
                self.petal(&ctx, session, p, false);
            }
            ctx.status()?;
            *cache = Some(CachedChart { key, surface });
        }
        if let Some(c) = cache.as_ref() {
            cr.save()?;
            cr.set_source_surface(&c.surface, x, y)?;
            cr.paint()?;
            cr.restore()?;
        }
        if let Some(p) = self.highlighted().and_then(|key| session.map.get(key)) {
            self.petal(cr, session, p, true);
        }
        Ok(())
    }

    fn focus_color(&self, s: &Session) -> Option<Color> {
        if self.p.pal.native && self.a.settings.themed_map && s.id() != ROOT {
            return Some(
                self.a
                    .colors
                    .slice(s.map.focus.hue + s.map.focus.spread * 0.5, 1),
            );
        }
        s.map.focus.color
    }
    fn chart(&mut self, session: &Session) {
        let g = self.g;
        let pal = self.p.pal;
        let hub = g.radius * session.map.center;
        let mut alpha = 1.;
        if let Some((started, tween)) = &session.animation {
            let elapsed = self.time.duration_since(*started).as_secs_f64();
            for p in tween.frame(elapsed) {
                self.petal(self.p.cr, session, p, self.highlighted() == Some(p.key));
            }
            alpha = map::ease((elapsed / tween.duration - 0.44) / 0.56);
        } else if self.resting(session).is_err() {
            for &p in &session.map.petals {
                self.petal(self.p.cr, session, p, self.highlighted() == Some(p.key));
            }
        }
        let bg = if pal.orchid { C(0x39284b) } else { pal.bg };
        let hub_hot = self.hot == Target::Hub && session.id() != ROOT;
        let bg = if hub_hot { bg.mix(pal.fg, 0.06) } else { bg };
        self.p.dot(g.cx, g.cy, (hub - 0.4).max(1.), bg);
        if session.map.petals.is_empty() || session.map.total == 0 {
            self.p.ring(g.cx, g.cy, hub + 3., pal.line, 2.);
            self.p.center(
                "No allocated space",
                Rect(
                    4. * g.scale,
                    g.cy + hub + 12.,
                    2. * g.cx - 8. * g.scale,
                    28.,
                ),
                14. * g.scale,
                pal.faint,
            );
        }
        let ink = bg.mix(
            if pal.orchid {
                pal.fg
            } else {
                self.focus_color(session)
                    .unwrap_or(pal.fg)
                    .readable_on(bg, 4.5)
            },
            alpha,
        );
        let (num, unit) = size_parts(session.map.total);
        if pal.orchid && hub > 34. {
            let label = size(session.map.total);
            let size = (hub * 0.42).min(1.7 * hub / self.p.measure(&label, 1., true).max(1.));
            let fs = size.min(1.72 * hub * 20. / self.p.measure(&label, 20., true));
            self.p.text(
                &label,
                Rect(g.cx - hub, g.cy - hub * 0.48, hub * 2., hub * 0.7),
                fs,
                true,
                ink,
                Align::Center,
            );
            self.p.center(
                &session.tree.label(session.id()),
                Rect(g.cx - hub * 0.8, g.cy + hub * 0.06, hub * 1.6, hub * 0.4),
                (hub * 0.21).clamp(10., 19.),
                bg.mix(pal.sub, alpha),
            );
        } else {
            let font = (hub * 0.445).min(21. * g.scale).max(9. * g.scale);
            // Avoid ellipsizing a number in the hub of a very small tile.
            let compact;
            let value = if hub < 20. * g.scale && self.p.measure(&num, font, false) > 1.72 * hub {
                compact = format!("{:.0}", num.parse::<f64>().unwrap_or_default());
                &compact
            } else {
                &num
            };
            self.p.center(
                value,
                Rect(g.cx - hub, g.cy - font * 1.1, hub * 2., font * 1.2),
                font,
                ink,
            );
            self.p.center(
                unit,
                Rect(g.cx - hub, g.cy - font * 0.01, hub * 2., font * 1.2),
                font,
                ink,
            );
        }
    }

    fn sidebar(&mut self, s: &Session) {
        let g = self.g;
        let k = g.scale;
        let pal = self.p.pal;
        let pane = g.panel;
        let pad = if pane.2 < 244. * k { 11. * k } else { 17. * k };
        let tight = pane.3 < 235. * k;
        if !pal.orchid {
            self.p.rect(pane, 0., pal.bg.mix(pal.fg, 0.032));
            if g.stacked {
                self.divider(pane.0, pane.1, pane.2);
            } else {
                self.p.rect(Rect(pane.0, pane.1, 1., pane.3), 0., pal.line);
            }
        }
        let x = pane.0 + pad;
        let right = pane.right() - pad;
        let width = right - x;
        let map_hover = if self.a.overlay.is_none() && self.a.drag.is_none() {
            match self.hot {
                Target::Map(v) => Some(v),
                _ => None,
            }
        } else {
            None
        };
        let mut title = s.id();
        if let Some(Slice::Entry(id)) = map_hover {
            title = id;
        }
        let file = !s.tree.node(title).dir();
        let total = if title == s.id() {
            s.map.total
        } else {
            s.map.cuts.bytes(&s.tree, title)
        };
        let title_color = if title == s.id() {
            self.focus_color(s)
        } else {
            s.map
                .get(Slice::Entry(title))
                .map(|p| self.petal_color(s, p))
        };
        let mut name = s.tree.label(title);
        let mut amount = size(total);
        let mut special = false;
        if let Some(key) = map_hover {
            match key {
                Slice::Hidden => {
                    name = "Hidden space".into();
                    amount = size(s.tree.hidden());
                    special = true;
                }
                Slice::Free => {
                    name = "Free space".into();
                    amount = size(s.tree.space.unwrap_or_default().free);
                    special = true;
                }
                Slice::Small(i) => {
                    name = "Smaller objects".into();
                    amount = size(s.map.tails.get(&i).map_or(0, |t| t.bytes));
                    special = true;
                }
                _ => {}
            }
        }
        let y = pane.1 + if tight { 6. * k } else { 13. * k };
        let fs = 17. * k;
        let aw = self.p.measure(&amount, fs, true) + 2. * k;
        let mut offset = 0.;
        let heading = Rect(x - 8. * k, y - 4. * k, width + 16. * k, 53. * k);
        if self.hot == Target::Details {
            self.p
                .rect(heading, self.a.corner(8.), self.row_bg(Target::Details));
        }
        if let Some(color) = title_color
            && !special
        {
            self.p.dot(x + 5. * k, y + 12. * k, 5. * k, color);
            offset = 18. * k;
        }
        self.p.text(
            &name,
            Rect(x + offset, y, width - aw - 9. * k - offset, 24. * k),
            fs,
            true,
            pal.fg,
            Align::Left,
        );
        self.p.text(
            &amount,
            Rect(right - aw, y, aw, 24. * k),
            fs,
            true,
            pal.fg,
            Align::Right,
        );
        self.zone(heading, Target::Details);
        let mut top = y + 28. * k;
        if special || file {
            let extra = match map_hover {
                Some(Slice::Hidden) => "Other subvolumes, metadata and inaccessible files",
                Some(Slice::Free) => "Unallocated space on this volume",
                Some(Slice::Small(_)) => "Click to show every item",
                _ if s.tree.node(title).hard_linked() => "Hard link · counted once per inode",
                _ if s.tree.node(title).kind == Kind::Symlink => "Symbolic link · target excluded",
                _ => "Space to preview",
            };
            self.p.left(
                extra,
                Rect(x + offset, top, width - offset, 22. * k),
                13. * k,
                pal.faint,
            );
            return;
        }
        let node = s.tree.node(title);
        let text = format!(
            "{} files  ·  {} items",
            number(node.files as u64),
            number(s.tree.children(title).len() as u64)
        );
        self.p.left(
            &text,
            Rect(x, top, width - 24. * k, 18. * k),
            12.5 * k,
            pal.sub,
        );
        self.icon(
            Icon::Info,
            right - 8. * k,
            top + 9. * k,
            14. * k,
            if self.hot == Target::Details {
                pal.fg
            } else {
                pal.faint
            },
        );
        top += 21. * k;
        if title == ROOT
            && !tight
            && s.tree.is_volume
            && (s.tree.exceeds_volume_usage() || s.tree.apparent)
            && let Some(space) = s.tree.space
        {
            let caption = format!(
                "{} · {} used on disk",
                if s.tree.apparent {
                    "Logical"
                } else {
                    "Indexed"
                },
                size(space.used())
            );
            self.p
                .left(&caption, Rect(x, top, width, 18. * k), 12.5 * k, pal.sub);
            top += 21. * k;
        }
        self.divider(x, top + 8. * k, width);
        top += 15. * k;
        let rows = s.rows(title);
        let rh = 30. * k;
        let font = 13.5 * k;
        let issues = s.tree.issues > 0 || s.tree.omitted_mounts > 0;
        let end = pane.bottom() - if issues { 48. * k } else { 12. * k };
        let free = if title == ROOT && s.tree.is_volume {
            s.tree.space
        } else {
            None
        };
        let free_rows = if free.is_none() || end - top < 75. * k {
            0
        } else if end - top < 133. * k {
            1
        } else {
            2
        };
        let bottom = end
            - if free_rows > 0 {
                13. * k + free_rows as f64 * rh
            } else {
                0.
            };
        let n = ((bottom - top) / rh).floor().max(1.) as usize;
        self.rows = n;
        let start = if title == s.id() {
            list_start(rows.len(), n, s.scroll, s.selection)
        } else {
            0
        };
        let mut y = top;
        for row in start..(start + n).min(rows.len()) {
            let Some(key) = rows.get(row) else { break };
            let r = Rect(x - 8. * k, y, width + 16. * k, rh);
            let t = Target::Row(key);
            let on = t == self.hot || map_hover == Some(key);
            if on {
                self.p.rect(r, self.a.corner(6.), self.row_bg(t));
                if s.selection == Some(row) && map_hover.is_none() {
                    self.p.rect(
                        Rect(r.0, r.1 + 4. * k, 2. * k, r.3 - 8. * k),
                        0.,
                        pal.accent,
                    );
                }
            }
            let mut dot = s.map.get(key).map_or(pal.faint, |p| self.petal_color(s, p));
            let mut text = pal.fg;
            let mut marked = false;
            let mut restore = None;
            let mut missing = false;
            let (name, amount) = match key {
                Slice::Entry(i) => {
                    let node = s.tree.node(i);
                    if s.map.get(key).is_none() {
                        dot = map::color(&s.tree, i, 0.61, 1, s.map.theme);
                    }
                    let collected = s.marked(i);
                    marked = collected.is_some();
                    restore = collected.filter(|&index| s.marked.contains(&(i, index)));
                    missing = s.missing.contains(&i);
                    let amount = if node.kind == Kind::Restricted
                        || (node.incomplete() && node.bytes == 0)
                    {
                        text = if pal.native {
                            self.a.colors.magenta.readable_on(pal.bg, 4.5)
                        } else {
                            C(0xcb80dd)
                        };
                        "restricted".into()
                    } else if node.kind == Kind::Mount {
                        text = pal.faint;
                        "mounted".into()
                    } else if s.tree.clone_owner(i).is_some() {
                        text = pal.faint;
                        "clone".into()
                    } else if node.duplicate() {
                        text = pal.faint;
                        "hard link".into()
                    } else if marked {
                        text = pal.faint;
                        size(node.bytes)
                    } else {
                        size(s.map.cuts.bytes(&s.tree, i))
                    };
                    (s.tree.label(i), amount)
                }
                Slice::Small(i) => {
                    dot = pal.line;
                    text = pal.faint;
                    let bytes = s.smaller_bytes(i);
                    ("Smaller objects…".into(), size(bytes))
                }
                Slice::Hidden => {
                    dot = C(0x894c96);
                    text = if pal.native {
                        self.a.colors.magenta.readable_on(pal.bg, 4.5)
                    } else {
                        C(0xc17bd1)
                    };
                    ("Hidden space…".into(), size(s.tree.hidden()))
                }
                Slice::Free => continue,
            };
            if matches!(key, Slice::Small(_)) {
                self.icon(Icon::More, x + 5. * k, r.cy(), 12. * k, pal.faint);
            } else {
                self.p.dot(x + 5. * k, r.cy(), 4.5 * k, dot);
            }
            let amount_font = 13. * k;
            let aw = self.p.measure(&amount, amount_font, false) + 2. * k;
            let name_r = Rect(
                x + 18. * k,
                y,
                width - aw - if marked { 45. * k } else { 26. * k },
                rh,
            );
            self.p
                .left(&name, name_r, font, if on { pal.fg } else { text });
            if marked || missing {
                let mw = self.p.measure(&name, font, false).min(name_r.2);
                self.p.polyline(
                    &[(name_r.0, r.cy()), (name_r.0 + mw, r.cy())],
                    pal.faint,
                    1.1,
                );
                if let Some(index) = restore {
                    let active = self.hot == Target::Uncollect(index);
                    self.icon(
                        Icon::Close,
                        right - aw - 13. * k,
                        r.cy(),
                        12. * k,
                        if active { pal.fg } else { pal.sub },
                    );
                }
            }
            self.p.text(
                &amount,
                Rect(right - aw, y, aw, rh),
                amount_font,
                false,
                if on { pal.fg } else { pal.sub },
                Align::Right,
            );
            self.zone(r, t);
            if let Some(index) = restore {
                self.zone(
                    Rect(right - aw - 24. * k, r.1, 22. * k, rh),
                    Target::Uncollect(index),
                );
            }
            y += rh;
        }
        if rows.len() > n {
            let track = n as f64 * rh;
            let thumb = (track * n as f64 / rows.len() as f64).max(16.);
            let pos = (track - thumb) * start as f64 / (rows.len() - n) as f64;
            self.p.rect(
                Rect(right + 6. * k, top + pos, 3. * k, thumb),
                2.,
                pal.faint,
            );
        }
        if let Some(space) = free
            && free_rows > 0
        {
            let ht = rh * free_rows as f64;
            let top = end - ht;
            let area = Rect(x - 8. * k, top, width + 16. * k, ht);
            self.divider(x, top - 7. * k, width);
            let t = Target::Row(Slice::Free);
            if self.hot == t {
                self.p.rect(area, self.a.corner(6.), self.row_bg(t));
            }
            for (i, (label, count)) in [("Free space", space.free), ("Available", space.available)]
                .into_iter()
                .skip(2 - free_rows)
                .enumerate()
            {
                let y = top + rh * i as f64;
                let rect = Rect(x, y, width, rh);
                if i == 0 && free_rows == 2 {
                    self.p
                        .ring(x + 5. * k, rect.cy(), 3.75 * k, pal.faint, 1.4 * k);
                } else {
                    self.p.dot(x + 5. * k, rect.cy(), 4.5 * k, pal.faint);
                }
                self.p.left(
                    label,
                    Rect(x + 18. * k, y, width - 107. * k, rh),
                    font,
                    pal.sub,
                );
                self.p.right(&size(count), rect, font, pal.fg);
            }
            self.zone(area, t);
        }
        if rows.is_empty() {
            self.p.left(
                "Empty folder",
                Rect(x + offset, top, width - offset, rh),
                font,
                pal.faint,
            );
        }
        if issues {
            self.divider(x, end + 3. * k, width);
            let r = Rect(x - 8. * k, end + 8. * k, width + 16. * k, 33. * k);
            if self.hot == Target::ShowIssues {
                self.p
                    .rect(r, self.a.corner(6.), self.row_bg(Target::ShowIssues));
            }
            self.icon(Icon::Warning, x + 7. * k, r.cy(), 14. * k, pal.sub);
            self.icon(Icon::Forward, right - 5. * k, r.cy(), 11. * k, pal.sub);
            let mut lines = vec![];
            if s.tree.issues > 0 {
                lines.push(format!("{} unreadable", number(s.tree.issues)));
            }
            if s.tree.omitted_mounts > 0 {
                lines.push(format!("{} mounts skipped", number(s.tree.omitted_mounts)));
            }
            self.p.left(
                &lines.join(" · "),
                Rect(x + 22. * k, r.1, width - 38. * k, r.3),
                12.5 * k,
                pal.sub,
            );
            self.zone(r, Target::ShowIssues);
        }
    }
}
