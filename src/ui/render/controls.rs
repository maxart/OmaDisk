//! Flat buttons share the same geometry for painting, pointer interaction and
//! keyboard focus. A split button always reserves a separate menu hit area.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    Filled,
    Tonal,
    Outline,
    Danger,
}

impl Frame<'_, '_> {
    pub(super) fn icon(&self, icon: Icon, x: f64, y: f64, size: f64, c: Color) {
        self.a
            .icons
            .draw(&self.p, icon, (x, y), size, c, self.density);
    }

    pub(super) fn pressed(&self, t: Target) -> bool {
        self.hot == t
            && self
                .a
                .drag
                .as_ref()
                .is_some_and(|d| !d.active && d.target == t)
    }

    pub(super) fn row_bg(&self, t: Target) -> Color {
        let pal = self.p.pal;
        pal.bg
            .mix(pal.accent, if self.pressed(t) { 0.21 } else { 0.115 })
    }

    pub(super) fn divider(&self, x: f64, y: f64, w: f64) {
        self.p.rect(Rect(x, y.floor(), w, 1.), 0., self.p.pal.line);
    }

    pub(super) fn icon_button(&mut self, t: Target, icon: Icon, x: f64, y: f64, enabled: bool) {
        let k = self.g.scale;
        let pal = self.p.pal;
        let r = Rect(x - 18. * k, y - 18. * k, 36. * k, 36. * k);
        let ink = if !enabled {
            pal.bg.mix(pal.fg, 0.3)
        } else {
            self.zone(r, t);
            if self.hot == t {
                self.p.rect(r, self.a.corner(10.), self.row_bg(t));
                pal.fg
            } else {
                pal.sub
            }
        };
        self.icon(icon, x, y, 16. * k, ink);
    }

    pub(super) fn button(
        &mut self,
        r: Rect,
        t: Target,
        text: &str,
        kind: Button,
        icon: Option<Icon>,
        menu: Option<Target>,
    ) {
        let k = self.g.scale;
        let pal = self.p.pal;
        let shape = self.a.corner(12.);
        let (base, ink) = match kind {
            Button::Filled => (pal.accent, pal.accent.ink()),
            Button::Tonal => {
                let fill = pal.bg.mix(pal.accent, 0.16);
                (fill, pal.accent.readable_on(fill, 5.5))
            }
            Button::Outline => (pal.bg, pal.fg),
            Button::Danger => {
                // Destructive actions must remain distinct in greyscale themes.
                let fill = if pal.bg.ink() == BLACK {
                    C(0xb3261e)
                } else {
                    C(0xd33642)
                };
                (fill, WHITE)
            }
        };
        let split = if menu.is_some() { 34. * k } else { 0. };
        let main = Rect(r.0, r.1, r.2 - split, r.3);
        let side = Rect(main.right(), r.1, split, r.3);
        let hot = self.hot == t || menu == Some(self.hot);
        self.p.rect(r, shape, base);
        if hot {
            let _ = self.p.cr.save();
            self.p.round(r, shape);
            self.p.cr.clip();
            let pressed = self.pressed(self.hot);
            let slot = if self.hot == t { main } else { side };
            let amount = if pressed { 0.16 } else { 0.085 };
            let tint = base.mix(ink, amount);
            // A light overlay can wash out white action labels. Darken those
            // buttons on hover instead and keep the ink constant across states.
            let fill = if tint.contrast(ink) >= 4.5 {
                tint
            } else {
                base.mix(ink.ink(), amount)
            };
            self.p.rect(slot, 0., fill);
            let _ = self.p.cr.restore();
        }
        if kind == Button::Outline {
            self.p.stroke(
                r.inset(0.5),
                shape,
                base.mix(ink, if hot { 0.54 } else { 0.28 }),
                1.,
            );
        }
        let icon_width = if icon.is_none() {
            0.
        } else if text.is_empty() {
            16. * k
        } else {
            23. * k
        };
        let font = 13.5 * k;
        let label_w = if text.is_empty() {
            0.
        } else {
            (self.p.measure(text, font, true) + 2. * k).min(main.2 - icon_width - 8. * k)
        };
        let left = main.cx() - (label_w + icon_width) * 0.5;
        if let Some(icon) = icon {
            self.icon(icon, left + 8. * k, main.cy(), 16. * k, ink);
        }
        self.p.text(
            text,
            Rect(left + icon_width, main.1, label_w, main.3),
            font,
            true,
            ink,
            Align::Center,
        );
        self.zone(main, t);
        if let Some(target) = menu {
            self.p.rect(
                Rect(side.0.floor(), r.1 + 7. * k, 1., r.3 - 14. * k),
                0.,
                base.mix(ink, 0.32),
            );
            self.icon(Icon::Down, side.cx(), side.cy(), 12. * k, ink);
            self.zone(side, target);
        }
    }
}
