use super::*;

impl Frame<'_, '_> {
    pub(super) fn collector(&mut self) {
        let g = self.g;
        let k = g.scale;
        let pal = self.p.pal;
        let a = self.a;
        let r = g.tray;
        let y = r.cy();
        let n = a.collector.items.len();
        let drag = a
            .drag
            .as_ref()
            .is_some_and(|d| d.active && d.target.entry().is_some());
        let over = drag && r.has(a.pointer.0, a.pointer.1);
        let busy = a.deleting.is_some();
        let open = a.tray_open && n > 0 && !busy;
        let action = a.action();
        let selected = over || self.hot == Target::Collector;
        let base = if n > 0 || busy {
            pal.pop
        } else {
            pal.bg.mix(pal.fg, 0.04)
        };
        let bg = if over {
            pal.bg.mix(pal.accent, 0.24)
        } else if selected || drag {
            base.mix(pal.accent, 0.1)
        } else {
            base
        };
        let edge = if selected || drag {
            pal.accent
        } else {
            pal.bg.mix(pal.fg, 0.18)
        };
        let corner = a.corner(12.);
        self.zone(r, Target::Collector);
        self.p.rect(r, corner, bg);
        self.p.stroke(r.inset(0.5), corner, edge, 1.);
        if open {
            let lift = a.tray_motion.map_or(1., |t| {
                map::ease(self.time.duration_since(t).as_secs_f64() / 0.18)
            });
            self.tray_items(lift);
        }
        if let Some(deletion) = &a.deleting {
            self.removal(deletion);
        } else if n > 0 {
            let bytes = size(a.collector.total());
            let icon = if action == Action::Secure {
                Icon::Wipe
            } else {
                Icon::Trash
            };
            let button_w = self.p.measure(action.label(), 13.5 * k, true) + 86. * k;
            let button = Rect(
                r.right() - 8. * k - button_w,
                y - 18. * k,
                button_w,
                36. * k,
            );
            let kind = if action == Action::Trash {
                Button::Filled
            } else {
                Button::Danger
            };
            self.button(
                button,
                Target::Delete,
                action.label(),
                kind,
                Some(icon),
                Some(Target::ActionMenu),
            );
            self.icon(
                if open { Icon::Down } else { Icon::Up },
                r.0 + 22. * k,
                y,
                14. * k,
                pal.sub,
            );
            let x = r.0 + 43. * k;
            let space = button.0 - x - 6. * k;
            let num = if n == 1 {
                "1 item".into()
            } else {
                format!("{} items", number(n as u64))
            };
            let caption = if space >= 145. * k {
                format!("{num} collected")
            } else {
                num
            };
            self.p.text(
                &bytes,
                Rect(x, y - 20. * k, space, 21. * k),
                15. * k,
                true,
                pal.fg,
                Align::Left,
            );
            self.p
                .left(&caption, Rect(x, y, space, 18. * k), 12.5 * k, pal.sub);
        } else {
            let ink = if drag || selected { pal.fg } else { pal.sub };
            self.icon(Icon::Add, r.0 + 25. * k, y, 16. * k, ink);
            let caption = if over {
                "Release to collect"
            } else {
                "Drag files here to collect them"
            };
            self.p.left(
                caption,
                Rect(r.0 + 46. * k, r.1, r.2 - 58. * k, r.3),
                13.5 * k,
                ink,
            );
        }
    }

    fn tray_items(&mut self, lift: f64) {
        let a = self.a;
        let k = self.g.scale;
        let pal = self.p.pal;
        let r = self.g.tray;
        let n = a.collector.items.len();
        let rh = 34. * k;
        self.tray = (self.g.height * 0.46 / rh).floor().max(1.) as usize;
        let rows = n.min(self.tray);
        let h = (rows as f64 * rh + 12. * k) * lift;
        let panel = Rect(r.0, r.1 - h - 6. * k, r.2, h);
        self.tray_rect = Rect(r.0, panel.1, r.2, r.bottom() - panel.1);
        self.zone(self.tray_rect, Target::Collector);
        if h < 1. {
            return;
        }
        let corner = a.corner(12.);
        self.p.shadow(panel, corner);
        self.p.rect(panel, corner, pal.pop);
        self.p
            .stroke(panel.inset(0.5), corner, pal.bg.mix(pal.fg, 0.22), 1.);
        let _ = self.p.cr.save();
        self.p.round(panel, corner);
        self.p.cr.clip();
        let first = a.tray_scroll.min(n.saturating_sub(rows));
        for (j, item) in a.collector.items.iter().skip(first).take(rows).enumerate() {
            let id = first + j;
            let row = Rect(
                panel.0 + 6. * k,
                panel.1 + 6. * k + j as f64 * rh,
                panel.2 - 12. * k,
                rh,
            );
            let hot = matches!(self.hot, Target::Tray(i) | Target::Uncollect(i) if i == id);
            if hot {
                self.p.rect(row, a.corner(6.), pal.pop.mix(pal.fg, 0.09));
            }
            let node = item.tree.node(item.id);
            self.icon(
                if node.dir() { Icon::Folder } else { Icon::File },
                row.0 + 17. * k,
                row.cy(),
                15. * k,
                pal.sub,
            );
            let size = size(node.bytes);
            let w = self.p.measure(&size, 13. * k, false) + 2. * k;
            let right = row.right() - 39. * k;
            self.p.left(
                &item.tree.label(item.id),
                Rect(row.0 + 34. * k, row.1, row.2 - 86. * k - w, rh),
                13.5 * k,
                pal.fg,
            );
            self.p
                .right(&size, Rect(right - w, row.1, w, rh), 13. * k, pal.sub);
            let remove = Rect(row.right() - 32. * k, row.1, 32. * k, row.3);
            if self.hot == Target::Uncollect(id) {
                self.p.rect(
                    remove.inset(3. * k),
                    a.corner(6.),
                    pal.pop.mix(pal.fg, 0.18),
                );
            }
            self.icon(
                Icon::Close,
                remove.cx(),
                row.cy(),
                13. * k,
                if hot { pal.fg } else { pal.sub },
            );
            let hit_h = (panel.bottom() - row.1).clamp(0., rh);
            if hit_h > 0. {
                self.zone(Rect(row.0, row.1, row.2, hit_h), Target::Tray(id));
                self.zone(
                    Rect(remove.0, row.1, remove.2, hit_h),
                    Target::Uncollect(id),
                );
            }
        }
        if n > rows {
            let ht = (h * rows as f64 / n as f64).max(12. * k);
            self.p.rect(
                Rect(
                    panel.right() - 5. * k,
                    panel.1 + (h - ht) * first as f64 / (n - rows) as f64,
                    3. * k,
                    ht,
                ),
                2. * k,
                pal.faint,
            );
        }
        let _ = self.p.cr.restore();
    }

    fn removal(&mut self, deletion: &Deletion) {
        let a = self.a;
        let k = self.g.scale;
        let pal = self.p.pal;
        let r = self.g.tray;
        let x = r.0 + 28. * k;
        let y = r.cy();
        let button = Rect(r.right() - 93. * k, y - 18. * k, 85. * k, 36. * k);
        let left = r.0 + 58. * k;
        let width = button.0 - left - 8. * k;
        let action = a.action();
        let tint = if action == Action::Trash {
            pal.accent
        } else {
            pal.danger
        };
        let tint = tint.readable_on(pal.pop, 4.5);
        let sec = self.time.duration_since(a.created).as_secs_f64();
        self.p.ring(x, y, 18. * k, pal.line, 2. * k);
        for j in [0., 0.5] {
            let angle = (if a.settings.reduced { 0. } else { sec * 0.58 } + j) * TAU;
            self.p.cr.arc(x, y, 18. * k, angle, angle + 1.59);
            self.p.line(tint, 2.5 * k);
        }
        match deletion {
            Deletion::Countdown(t) => {
                let seconds = COUNTDOWN
                    .saturating_sub(self.time.duration_since(*t))
                    .as_secs_f64()
                    .ceil() as u32;
                self.p.text(
                    &seconds.to_string(),
                    Rect(x - 14. * k, r.1, 28. * k, r.3),
                    19. * k,
                    true,
                    pal.fg,
                    Align::Center,
                );
                let warning = match action {
                    Action::Secure => "Overwrite and delete",
                    Action::Trash => "Move to Trash",
                    Action::Delete => "Delete permanently",
                };
                self.p.text(
                    warning,
                    Rect(left, y - 20. * k, width, 22. * k),
                    14. * k,
                    true,
                    tint,
                    Align::Left,
                );
                self.p.left(
                    "Press Esc to cancel",
                    Rect(left, y + 1. * k, width, 18. * k),
                    12.5 * k,
                    pal.sub,
                );
            }
            Deletion::Running(job) => {
                let checked = job.checked.load(Relaxed);
                let done = job.removed.load(Relaxed);
                let written = job.bytes_written.load(Relaxed);
                let label = if job.stopped.load(Relaxed) && job.modifying.load(Relaxed) {
                    "Finishing the current file…".into()
                } else if job.stopped.load(Relaxed) {
                    "Stopping…".into()
                } else if action == Action::Secure && (written > 0 || job.modifying.load(Relaxed)) {
                    format!(
                        "Overwriting… {:.0}%  ·  {}",
                        written as f64 * 100. / job.bytes_planned.load(Relaxed).max(1) as f64,
                        size(written)
                    )
                } else if action == Action::Trash && done > 0 {
                    format!("Moving to Trash… {done} of {}", a.collector.items.len())
                } else if done == 0 {
                    format!("Checking {} entries…", number(checked))
                } else {
                    format!(
                        "Deleting… {:.0}%",
                        done as f64 * 100. / checked.max(1) as f64
                    )
                };
                self.p
                    .left(&label, Rect(left, r.1, width, r.3), 13.5 * k, pal.fg);
            }
        }
        self.button(button, Target::Stop, "Stop", Button::Filled, None, None);
    }
}
