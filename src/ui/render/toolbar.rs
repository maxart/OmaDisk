use super::*;

impl Frame<'_, '_> {
    pub(super) fn toolbar(&mut self, session: &Session) {
        let g = self.g;
        let k = g.scale;
        let pal = self.p.pal;
        let y = Geometry::TOOLBAR * k * 0.5;
        self.divider(0., 2. * y - 1., g.width);
        let right = g.width - 28. * k;
        let current = self.a.current.unwrap();
        self.icon_button(Target::Settings, Icon::Settings, right, y, true);
        if self.a.sources[current].scan.is_some() {
            self.icon_button(
                Target::Cancel(current),
                Icon::Cancel,
                right - 39. * k,
                y,
                true,
            );
        } else {
            self.icon_button(Target::Refresh, Icon::Refresh, right - 39. * k, y, true);
        }
        self.p.rect(
            Rect(right - 66. * k, y - 10. * k, 1., 20. * k),
            0.,
            pal.line,
        );
        self.icon_button(
            Target::Forward,
            Icon::Forward,
            right - 93. * k,
            y,
            session.at + 1 < session.history.len(),
        );
        self.icon_button(Target::Back, Icon::Back, right - 131. * k, y, true);

        // Preserve the current folder and as much of the tail as fits. Only
        // measure the segments we can actually show, even on very deep paths.
        let root = Rect(
            12. * k,
            y - 17. * k,
            if g.narrow() { 35. * k } else { 85. * k },
            34. * k,
        );
        let fg = if self.hot == Target::Overview {
            self.p
                .rect(root, self.a.corner(8.), self.row_bg(Target::Overview));
            pal.fg
        } else {
            pal.sub
        };
        self.icon(Icon::Drive, root.0 + 17. * k, y, 16. * k, fg);
        self.p.left(
            "Disks",
            Rect(root.0 + 33. * k, root.1, root.2 - 36. * k, root.3),
            14. * k,
            fg,
        );
        self.zone(root, Target::Overview);
        let mut x = root.right();
        let gap = if g.narrow() { 11. * k } else { 15. * k };
        let mut left = right - 159. * k - x;
        let mut crumbs = vec![];
        let chain = session.tree.chain(session.id());
        for (i, id) in chain.into_iter().enumerate().rev() {
            let current = id == session.id();
            let name = session.tree.label(id);
            let needed = self.p.measure(&name, 14. * k, current).min(194. * k) + 19. * k;
            let keep = if i == 0 { 0. } else { gap + 32. * k };
            if !current && needed + gap + keep > left {
                crumbs.push((Target::Ancestors(id), String::new(), 32. * k));
                break;
            }
            let w = needed.min(left - gap - keep);
            crumbs.push((Target::Crumb(id), name, w));
            left -= gap + w;
        }
        for (target, name, w) in crumbs.into_iter().rev() {
            let current = target == Target::Crumb(session.id());
            self.p
                .center("/", Rect(x, root.1, gap, root.3), 15. * k, pal.faint);
            x += gap;
            let r = Rect(x, root.1, w, root.3);
            if self.hot == target {
                self.p.rect(r, self.a.corner(8.), self.row_bg(target));
            }
            let color = if self.hot == target || current {
                pal.fg
            } else {
                pal.sub
            };
            if matches!(target, Target::Ancestors(_)) {
                self.icon(Icon::More, r.cx(), y, 16. * k, color);
            } else {
                self.p.text(
                    &name,
                    r.inset(7. * k),
                    14. * k,
                    current,
                    color,
                    Align::Center,
                );
            }
            self.zone(r, target);
            x += w;
        }
    }
}
