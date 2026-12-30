use super::*;

impl Frame<'_, '_> {
    // Bound long menus and dialogs to the viewport. Overflow scrolls instead
    // of shrinking every item. Selection always remains in the visible part.
    pub(super) fn overlay_range(
        &mut self,
        count: usize,
        available: f64,
        rh: f64,
        selection: Option<usize>,
    ) -> std::ops::Range<usize> {
        let n = ((available / rh).floor().max(1.) as usize).min(count);
        self.overlay_max = count - n;
        let mut start = self.a.overlay_first.min(self.overlay_max);
        if let Some(i) = selection {
            start = start
                .min(i)
                .max((i + 1).saturating_sub(n))
                .min(self.overlay_max);
        }
        self.overlay_first = start;
        start..start + n
    }

    pub(super) fn overlay_scrollbar(&self, r: Rect, rows: usize) {
        if self.overlay_max == 0 {
            return;
        }
        let k = self.g.scale;
        let h = (r.3 * rows as f64 / (self.overlay_max + rows) as f64).max(16. * k);
        let y = r.1 + (r.3 - h) * self.overlay_first as f64 / self.overlay_max as f64;
        self.p
            .rect(Rect(r.right() - 5. * k, y, 3. * k, h), k, self.p.pal.faint);
    }

    pub(super) fn menu(&mut self, m: &Menu) {
        let g = self.g;
        let pal = self.p.pal;
        let k = g.scale;
        let rh = 34. * k;
        let range = self.overlay_range(m.choices.len(), g.height - 28. * k, rh, m.selected);
        let w = (m
            .choices
            .iter()
            .take(40)
            .map(|(t, _)| self.p.measure(t, 13.5 * k, false))
            .fold(148. * k, f64::max)
            + 62. * k)
            .min(386. * k)
            .min(g.width - 20. * k);
        let h = rh * range.len() as f64 + 12. * k;
        let anchor = m.anchor.and_then(|target| target.control_rect(&self.zones));
        let (x, y) = if let Some(row) = anchor {
            let y = if row.bottom() + h + 10. * k < g.height
                || row.1 < h + 10. * k && row.cy() < g.height * 0.5
            {
                row.bottom() + 4. * k
            } else {
                row.1 - h - 4. * k
            };
            (
                if matches!(m.anchor, Some(Target::Ancestors(_))) {
                    row.0
                } else {
                    row.right() - w
                },
                y,
            )
        } else {
            (m.x, m.y)
        };
        let x = x.min(g.width - w - 6. * k).max(6. * k);
        let y = y.min(g.height - h - 6. * k).max(6. * k);
        let panel = Rect(x, y, w, h);
        let corner = self.a.corner(12.);
        self.p.shadow(panel, corner);
        self.p.rect(panel, corner, pal.pop);
        self.p
            .stroke(panel.inset(0.5), corner, pal.pop.mix(pal.fg, 0.17), 1.);
        self.zone(panel, Target::None);
        self.overlay_scrollbar(Rect(x, y + 6. * k, w, h - 12. * k), range.len());
        for (j, i) in range.enumerate() {
            let (text, cmd) = &m.choices[i];
            let row = Rect(x + 6. * k, y + 6. * k + rh * j as f64, w - 12. * k, rh);
            let target = Target::Menu(i);
            let active = m
                .selected
                .map_or(self.hot == target, |selected| selected == i);
            if active {
                let mix = if self.pressed(target) { 0.23 } else { 0.13 };
                self.p
                    .rect(row, self.a.corner(7.), pal.pop.mix(pal.accent, mix));
            }
            let choice = match cmd {
                Command::DefaultAction(action) => Some(*action == self.a.settings.default_action),
                Command::BatchAction(action) => Some(*action == self.a.action()),
                Command::Theme(t) => Some(*t == self.a.settings.theme),
                Command::Reduced => Some(self.a.settings.reduced),
                Command::ThemedMap => Some(self.a.settings.themed_map),
                Command::Apparent => Some(self.a.settings.apparent),
                _ => None,
            };
            let check = choice == Some(true);
            let icon = match choice {
                Some(_) => check.then_some(Icon::Check),
                None => Some(match cmd {
                    Command::Preview(_) => Icon::Preview,
                    Command::Rescan(_) => Icon::Refresh,
                    Command::Copy(_) => Icon::Copy,
                    Command::Terminal(_) => Icon::Terminal,
                    Command::InspectRestricted(_) => Icon::Wipe,
                    Command::Choose | Command::Reveal(_) | Command::Open(_) => Icon::OpenFolder,
                    Command::Collect(_) => Icon::Add,
                    Command::Uncollect(_)
                    | Command::Clear
                    | Command::Forget(_)
                    | Command::RemoveSource(_) => Icon::Remove,
                    Command::OpenTrash => Icon::Trash,
                    Command::OpenNetwork => Icon::Network,
                    Command::Scan(_) if m.anchor == Some(Target::Network) => Icon::Remote,
                    Command::Scan(path) if path == &disk::home() => Icon::Home,
                    Command::GoTo(_) | Command::Scan(_) => Icon::Folder,
                    Command::Pin(_) => Icon::Star,
                    _ => Icon::Info,
                }),
            };
            if let Some(icon) = icon {
                self.icon(
                    icon,
                    x + 23. * k,
                    row.cy(),
                    15. * k,
                    if check {
                        pal.accent.readable_on(pal.pop, 4.5)
                    } else {
                        pal.sub
                    },
                );
            }
            self.p.left(
                text,
                Rect(x + 42. * k, row.1, w - 57. * k, row.3),
                13.5 * k,
                pal.fg,
            );
            self.zone(row, target);
        }
    }
}
