use super::*;

fn device(d: &Disk) -> Icon {
    if d.remote {
        Icon::Remote
    } else if !d.volume {
        if d.path == disk::home() {
            Icon::Home
        } else {
            Icon::Folder
        }
    } else if d.path == Path::new("/") {
        Icon::System
    } else if d.path.starts_with("/run/media") || d.path.starts_with("/media") {
        Icon::Removable
    } else {
        Icon::Drive
    }
}

impl Frame<'_, '_> {
    fn gauge(&mut self, r: Rect, source: &Source, hot: bool) {
        let pal = self.p.pal;
        let k = self.g.scale;
        let y = r.cy() - 11. * k;
        let bar = Rect(r.0, y, r.2, 4. * k);
        let line = Rect(r.0, y + 8. * k, r.2, 19. * k);
        let p = &mut self.p;
        let ink = if hot { pal.fg } else { pal.sub };
        let radius = self.a.corner(2.);
        let track = pal.bg.mix(pal.fg, 0.16);
        if let Some(progress) = &source.scan {
            let clones = progress.checking_clones.load(Relaxed);
            let count = if clones {
                progress.inspected.load(Relaxed)
            } else {
                progress.entries.load(Relaxed)
            };
            let bytes = progress.bytes.load(Relaxed);
            let sorting = progress.sorting.load(Relaxed);
            let waiting = progress.waiting.load(Relaxed);
            let t = self.time.duration_since(self.a.created).as_secs_f64();
            let mut start = r.0;
            let frac = if sorting {
                1.
            } else if let Some(space) = source.disk.space {
                (bytes as f64 / space.used().max(1) as f64).clamp(0.035, 0.98)
            } else if self.a.settings.reduced {
                1.
            } else {
                start += r.2 * 0.35 * (1. - (t * 3.6).cos());
                0.3
            };
            p.rect(bar, radius, track);
            p.rect(Rect(start, y, r.2 * frac, bar.3), radius, pal.accent);
            p.left(
                if progress.authorizing.load(Relaxed) {
                    "Restricted…"
                } else if waiting {
                    "Queued…"
                } else if clones {
                    "Clones…"
                } else if sorting {
                    "Sorting…"
                } else {
                    "Scanning…"
                },
                Rect(line.0, line.1, line.2 * 0.52, line.3),
                12.5 * k,
                ink,
            );
            p.right(
                &number(count),
                Rect(line.0 + line.2 * 0.52, line.1, line.2 * 0.48, line.3),
                12.5 * k,
                ink,
            );
        } else if let Some(space) = source.disk.space {
            let free = if self.a.show_reserved {
                space.free
            } else {
                space.available
            };
            let pct =
                (space.total.saturating_sub(free) as f64 / space.total.max(1) as f64).clamp(0., 1.);
            let c = if pct < 0.5 {
                pal.gauges[0]
            } else if pct < 0.8 {
                pal.gauges[1]
            } else if pct < 0.93 {
                pal.gauges[2]
            } else {
                pal.gauges[3]
            };
            p.rect(bar, radius, track);
            p.rect(Rect(r.0, y, r.2 * pct, bar.3), radius, c);
            let unit = if self.a.show_reserved {
                "free"
            } else {
                "available"
            };
            let label = format!("{} {unit}", size(free));
            let right = p.measure(&label, 12.5 * k, false);
            let occupied = format!("{} used", size(space.used()));
            let left = if right + 10. * k + p.measure(&occupied, 12.5 * k, false) <= line.2 {
                occupied
            } else {
                format!("{:.0}%", pct * 100.)
            };
            p.left(
                &left,
                Rect(line.0, line.1, line.2 - right - 5. * k, line.3),
                12.5 * k,
                ink,
            );
            p.right(&label, line, 12.5 * k, ink);
        } else if let Some(res) = &source.result {
            p.right(
                &size(res.tree.node(ROOT).bytes),
                Rect(r.0, r.cy() - 20. * k, r.2, 20. * k),
                14. * k,
                pal.fg,
            );
            p.right(
                &format!("{} files", number(res.tree.node(ROOT).files.into())),
                line,
                12.5 * k,
                ink,
            );
        }
    }

    fn overview_toolbar(&mut self) {
        let k = self.g.scale;
        let pal = self.p.pal;
        let y = Geometry::TOOLBAR * k * 0.5;
        let right = self.g.width - 28. * k;
        self.divider(0., y * 2. - 1., self.g.width);
        // A small two-ring version of the app mark, separate from window chrome.
        let x = 28. * k;
        for (i, (start, end, c)) in [
            (0.12, 0.32, 0xb7ee67),
            (0.33, 0.49, 0x72fba8),
            (0.50, 0.62, 0x5cceff),
            (0.63, 0.76, 0x8778ff),
            (0.77, 0.89, 0xd882fc),
            (0.90, 0.99, 0xff789f),
        ]
        .into_iter()
        .enumerate()
        {
            let col = if pal.native && self.a.settings.themed_map {
                self.a.colors.slice(start, 1)
            } else {
                C(c)
            };
            self.p.cr.set_line_cap(cairo::LineCap::Butt);
            self.p.cr.arc(x, y, 7. * k, start * TAU, end * TAU);
            self.p.line(col, 4.5 * k);
            if i != 5 {
                self.p
                    .cr
                    .arc(x, y, 11.5 * k, start * TAU, (end - 0.015) * TAU);
                self.p.line(col, 2.5 * k);
            }
        }
        self.p.cr.set_line_cap(cairo::LineCap::Round);
        if self.g.width >= 450. * k || self.a.collector.items.is_empty() {
            self.p.text(
                "OmaDisk",
                Rect(51. * k, 0., 132. * k, y * 2.),
                15.5 * k,
                true,
                pal.fg,
                Align::Left,
            );
        }
        self.icon_button(Target::Settings, Icon::Settings, right, y, true);
        self.icon_button(Target::Help, Icon::Keyboard, right - 40. * k, y, true);
        let mut end = right - 68. * k;
        if self.a.last.is_some() {
            self.p
                .rect(Rect(end, y - 10. * k, 1., 20. * k), 0., pal.line);
            self.icon_button(Target::Forward, Icon::Forward, end - 28. * k, y, true);
            end -= 56. * k;
        }
        if !self.a.collector.items.is_empty() {
            let label = format!("{} collected", size(self.a.collector.total()));
            let w = self.p.measure(&label, 13.5 * k, true) + 34. * k;
            self.button(
                Rect(end - w, y - 16. * k, w, 32. * k),
                Target::Collector,
                &label,
                Button::Tonal,
                None,
                None,
            );
        }
    }

    pub(super) fn overview(&mut self) {
        let k = self.g.scale;
        let pal = self.p.pal;
        self.overview_toolbar();
        let narrow = self.g.narrow();
        let w = (self.g.width - if narrow { 24. * k } else { 40. * k }).min(848. * k);
        let left = ((self.g.width - w) * 0.5).floor();
        let right = left + w;
        let h = self.g.height;
        let rh = 72. * k;
        let n = self.a.sources.len();
        let short = h < 402. * k;
        let reserved = if short { 105. * k } else { 134. * k };
        let available = (h - Geometry::TOOLBAR * k - reserved).max(rh);
        self.sources = (available / rh).floor().max(1.) as usize;
        let count = n.min(self.sources);
        let extra = (available - count as f64 * rh).max(0.);
        let cy =
            (Geometry::TOOLBAR * k + if short { 30. * k } else { 39. * k } + extra * 0.39).floor();
        let top = cy + if short { 29. * k } else { 37. * k };
        let cloud_w = if narrow { 42. * k } else { 172. * k };
        let cloud = Rect(right - cloud_w, cy - 18. * k, cloud_w, 36. * k);
        let folder = Rect(cloud.0 - 174. * k, cloud.1, 164. * k, 36. * k);
        self.p.text(
            if w < 424. * k {
                "Disks"
            } else {
                "Disks and folders"
            },
            Rect(left, cy - 20. * k, folder.0 - left - 10. * k, 40. * k),
            22. * k,
            true,
            pal.fg,
            Align::Left,
        );
        self.button(
            folder,
            Target::Folder,
            "Scan folder",
            Button::Outline,
            Some(Icon::OpenFolder),
            Some(Target::Places),
        );
        self.button(
            cloud,
            Target::Network,
            if narrow { "" } else { "Cloud & network" },
            Button::Outline,
            Some(Icon::Network),
            None,
        );
        self.divider(left, top - 1., w);
        let start = list_start(
            n,
            self.sources,
            self.a.overview_scroll,
            self.a.overview_select,
        );
        for (j, source) in self
            .a
            .sources
            .iter()
            .skip(start)
            .take(self.sources)
            .enumerate()
        {
            let i = j + start;
            let disk = &source.disk;
            let row = Rect(left, top + j as f64 * rh, w, rh);
            let y = row.cy();
            let running = source.scan.is_some();
            let offline = disk.volume && source.error.as_deref() == Some("Disconnected");
            let action = if running {
                Target::Cancel(i)
            } else if offline {
                Target::SourceMenu(i)
            } else {
                Target::Source(i)
            };
            let keyboard = self.a.overview_select == Some(i);
            let active = keyboard
                || matches!(
                    self.hot,
                    Target::Source(v) | Target::Cancel(v) | Target::SourceMenu(v) | Target::Pin(v)
                        if v == i
                );
            self.zone(row, action);
            if active {
                self.p.rect(row, 0., self.row_bg(action));
                if keyboard {
                    self.p
                        .rect(Rect(left, row.1, 2. * k, row.3), 0., pal.accent);
                }
            }
            let ink = if active { pal.fg } else { pal.sub };
            let icon_x = left + if narrow { 19. * k } else { 29. * k };
            self.icon(device(disk), icon_x, y, 22. * k, ink);
            self.divider(left, row.bottom() - 1., w);
            let b = Rect(
                right - if narrow { 121. * k } else { 129. * k },
                y - 18. * k,
                116. * k,
                36. * k,
            );
            let pinned = self.a.settings.pins.contains(&disk.path);
            let extra = if !disk.volume { 34. * k } else { 0. };
            let mut label = Rect(
                icon_x + if narrow { 21. * k } else { 28. * k },
                y - 21. * k,
                0.,
                22. * k,
            );
            let gauge_w = (w * 0.30).min(248. * k);
            let gauge = if narrow {
                label.2 = b.0 - label.0 - 10. * k - extra;
                label.1 = y - 27. * k;
                Rect(label.0, y - 24. * k, label.2, rh)
            } else {
                let rect = Rect(b.0 - 19. * k - gauge_w, row.1, gauge_w, rh);
                label.2 = rect.0 - label.0 - 12. * k - extra;
                rect
            };
            self.p
                .text(&disk.label, label, 15. * k, true, pal.fg, Align::Left);
            let subtext = if let Some(e) = &source.error {
                e.clone()
            } else if disk.volume {
                if let Some(space) = disk.space {
                    format!("{}  ·  {}", size(space.total), disk.kind)
                } else {
                    disk.kind.clone()
                }
            } else {
                disk::display_name(disk.path.as_os_str())
            };
            let show_bar = running || disk.space.is_some();
            if !narrow || !show_bar || source.error.is_some() {
                let secondary = if narrow && let Some(res) = &source.result {
                    format!(
                        "{}  ·  {} files",
                        size(res.tree.node(ROOT).bytes),
                        number(res.tree.node(ROOT).files.into())
                    )
                } else {
                    subtext
                };
                self.p.left(
                    &secondary,
                    Rect(label.0, y + 1. * k, label.2, 20. * k),
                    13. * k,
                    if source.error.is_some() {
                        pal.danger
                    } else {
                        pal.sub
                    },
                );
            }
            if !disk.volume {
                let star = if pinned {
                    Icon::Star
                } else {
                    Icon::StarOutline
                };
                let star_x = if narrow {
                    b.0 - 24. * k
                } else {
                    gauge.0 - 24. * k
                };
                if active || pinned {
                    self.icon_button(Target::Pin(i), star, star_x, y, true);
                } else {
                    // A pointer entering the row over the star should be able
                    // to pin immediately, before the next hover repaint.
                    self.zone(
                        Rect(star_x - 18. * k, y - 18. * k, 36. * k, 36. * k),
                        Target::Pin(i),
                    );
                }
            }
            if !narrow || (show_bar && source.error.is_none()) {
                self.gauge(gauge, source, active);
            }
            if running {
                self.button(
                    b,
                    action,
                    "Cancel",
                    Button::Outline,
                    Some(Icon::Cancel),
                    None,
                );
            } else if offline {
                self.button(
                    b,
                    Target::SourceMenu(i),
                    "Offline",
                    Button::Outline,
                    Some(Icon::More),
                    None,
                );
            } else {
                let done = source.result.is_some();
                let kind = if done || active {
                    Button::Filled
                } else {
                    Button::Tonal
                };
                self.button(
                    b,
                    action,
                    if done { "View" } else { "Scan" },
                    kind,
                    None,
                    Some(Target::SourceMenu(i)),
                );
            }
        }
        if n > self.sources {
            let track = self.sources as f64 * rh;
            let thumb = (track * self.sources as f64 / n as f64).max(19.);
            let y = top + (track - thumb) * start as f64 / (n - self.sources) as f64;
            self.p
                .rect(Rect(right + 7. * k, y, 3. * k, thumb), 2., pal.faint);
        }
        let mut x = left;
        let y = top + count as f64 * rh + if short { 20. * k } else { 26. * k };
        let row = |x, w| Rect(x, y - 11. * k, w, 22. * k);
        let tip = "Drop a folder here or press";
        let tw = self.p.measure(tip, 12.5 * k, false) + 7. * k;
        self.p.left(tip, row(x, tw), 12.5 * k, pal.faint);
        x += tw;
        let key = row(x, 46. * k);
        self.zone(key.inset(-4. * k), Target::Folder);
        if self.hot == Target::Folder {
            self.p
                .rect(key, self.a.corner(4.), self.row_bg(Target::Folder));
        }
        self.p
            .stroke(key.inset(0.5), self.a.corner(4.), pal.line, 1.);
        self.p
            .text("Ctrl O", key, 12. * k, true, pal.sub, Align::Center);
        self.p.left(
            "to scan.",
            row(key.right() + 6. * k, 85. * k),
            12.5 * k,
            pal.faint,
        );
    }
}
