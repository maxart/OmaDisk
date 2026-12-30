use super::*;

impl Frame<'_, '_> {
    fn secure_warning(&mut self) {
        let g = self.g;
        let pal = self.p.pal;
        let k = g.scale;
        let w = (546. * k).min(g.width - 20. * k);
        let compact = w < 546. * k;
        let h = 302. * k;
        let r = Rect((g.width - w) / 2., (g.height - h) / 2., w, h);
        self.p.ink(BLACK, 0.44);
        let _ = self.p.cr.paint();
        let corner = self.a.corner(14.);
        self.p.shadow(r, corner);
        self.p.rect(r, corner, pal.pop);
        self.p
            .stroke(r.inset(0.5), corner, pal.pop.mix(pal.fg, 0.16), 1.);
        self.zone(r, Target::None);
        let line = |y: f64, h: f64| Rect(r.0 + 24. * k, r.1 + y * k, w - 48. * k, h * k);
        let n = self.a.collector.items.len();
        let noun = if n == 1 { "item" } else { "items" };
        let info = matches!(self.a.overlay, Some(Overlay::SecureInfo));
        let (title, summary) = if info {
            (
                "About secure deletion".into(),
                "One random overwrite pass, sync, then permanent removal.".into(),
            )
        } else {
            (
                format!("Delete {n} {noun} securely?"),
                format!(
                    "{} collected   ·   Permanent   ·   One random overwrite pass",
                    size(self.a.collector.total())
                ),
            )
        };
        self.p
            .text(&title, line(15., 32.), 20. * k, true, pal.fg, Align::Left);
        let summary = if !compact {
            summary
        } else if info {
            "One random overwrite, sync, then deletion.".into()
        } else {
            format!(
                "{}  ·  One random pass  ·  Permanent",
                size(self.a.collector.total())
            )
        };
        self.p.left(&summary, line(47., 24.), 14. * k, pal.sub);
        let warn = pal.danger.readable_on(pal.pop, 4.5);
        self.p.text(
            if compact {
                "Erasure cannot be guaranteed."
            } else {
                "Complete erasure cannot be guaranteed."
            },
            line(83., 24.),
            15. * k,
            true,
            warn,
            Align::Left,
        );
        let details: &[&str] = if compact {
            &[
                "SSDs and copy-on-write can retain data.",
                "Snapshots and backups stay intact.",
                "Hard links block the batch.",
                "Symlink targets stay intact.",
                "Stop waits for the current file to finish.",
            ]
        } else {
            &[
                "SSD wear leveling, copy-on-write and snapshots can retain data.",
                "Backups and replicas stay intact.",
                "",
                "Hard-linked files block the batch. Symlink targets stay intact.",
                "After the countdown, Stop finishes the file in progress.",
            ]
        };
        for (i, row) in details.iter().enumerate() {
            self.p
                .left(row, line(111. + i as f64 * 21., 21.), 14. * k, pal.fg);
        }
        let ok = Rect(
            r.right() - 190. * k,
            r.bottom() - 58. * k,
            166. * k,
            36. * k,
        );
        if info {
            let done = Rect(ok.right() - 95. * k, ok.1, 95. * k, ok.3);
            self.button(done, Target::Dismiss, "Done", Button::Filled, None, None);
            return;
        }
        let cancel = Rect(ok.0 - 104. * k, ok.1, 94. * k, ok.3);
        self.button(
            cancel,
            Target::Dismiss,
            "Cancel",
            Button::Outline,
            None,
            None,
        );
        self.button(
            ok,
            Target::ConfirmSecure,
            if compact {
                "Start 5s countdown"
            } else {
                "Start countdown"
            },
            Button::Danger,
            None,
            None,
        );
        if compact {
            return;
        }
        self.p.left(
            "5 seconds to cancel",
            Rect(r.0 + 24. * k, ok.1, 176. * k, ok.3),
            13. * k,
            pal.sub,
        );
    }

    fn sheet(&mut self, overlay: &Overlay) {
        let pal = self.p.pal;
        let g = self.g;
        let title;
        let mut rows = vec![];
        match overlay {
            Overlay::Help => {
                title = "Keyboard shortcuts";
                for &(key, text) in SHORTCUTS {
                    rows.push((key.to_string(), text.to_string()));
                }
            }
            Overlay::Cloud => {
                title = "Cloud and network drives";
                for text in [
                    "Connect a share in the file manager or mount a cloud drive.",
                    "Connected drives appear in the list. Use Scan folder for a subfolder.",
                    "",
                    "The mount handles sign-in. OmaDisk reads file sizes from metadata.",
                    "Previewing a file may download it. Scans use logical file lengths.",
                    "",
                    "Removing files can also remove them from a synced account.",
                    "Secure deletion is unavailable for network and FUSE mounts.",
                ] {
                    rows.push((String::new(), text.into()));
                }
            }
            Overlay::Hidden => {
                title = "Hidden space";
                if let Some(s) = self.a.session() {
                    rows.push(("Unaccounted for".into(), size(s.tree.hidden())));
                    rows.push(("Indexed".into(), size(s.tree.node(ROOT).bytes)));
                    rows.push((
                        "Used on disk".into(),
                        size(s.tree.space.unwrap_or_default().used()),
                    ));
                }
                rows.extend([
                    (
                        String::new(),
                        "The filesystem reports more used space than this scan found.".into(),
                    ),
                    (
                        String::new(),
                        "Other subvolumes, snapshots and metadata can account for it.".into(),
                    ),
                    (
                        String::new(),
                        "Restricted folders and open, deleted files can also contribute.".into(),
                    ),
                    (
                        String::new(),
                        "This estimate cannot be put in the Collector.".into(),
                    ),
                ]);
            }
            Overlay::Details => {
                title = "Scan details";
                if let Some(s) = self.a.session() {
                    let t = &s.tree;
                    let node = t.node(s.id());
                    rows.push((
                        "Folder".into(),
                        disk::display_name(t.path(s.id()).as_os_str()),
                    ));
                    rows.push((
                        if t.apparent {
                            "Logical size"
                        } else {
                            "Allocated size"
                        }
                        .into(),
                        size(node.bytes),
                    ));
                    rows.push(("Files".into(), number(node.files.into())));
                    rows.push(("Items here".into(), number(t.children(s.id()).len() as u64)));
                    rows.push((
                        "Entire scan".into(),
                        format!(
                            "{} entries in {:.2} s",
                            number(t.count() as u64),
                            t.elapsed.as_secs_f64()
                        ),
                    ));
                    rows.push(("Repeated hard links".into(), number(t.hardlinks)));
                    if let Some(c) = &t.clones {
                        rows.push((
                            "Full clones".into(),
                            format!(
                                "{}   ·   {} counted once",
                                number(c.owners.len() as u64),
                                size(c.bytes)
                            ),
                        ));
                        if c.skipped > 0 {
                            rows.push(("Checks unavailable".into(), number(c.skipped)));
                        }
                    }
                    rows.push(("Unreadable entries".into(), number(t.issues)));
                    if t.admin_count > 0 {
                        rows.push(("Admin · read-only".into(), number(t.admin_count)));
                    }
                    rows.push(("Excluded mounts".into(), number(t.omitted_mounts)));
                    if let Some(space) = t.space {
                        rows.push((
                            "Volume usage".into(),
                            format!("{} of {}", size(space.used()), size(space.total)),
                        ));
                        rows.push(("Available on disk".into(), size(space.available)));
                    }
                    rows.push((
                        String::new(),
                        "Symlink targets and unrelated filesystems are excluded.".into(),
                    ));
                    rows.push((
                        String::new(),
                        if t.exceeds_volume_usage() {
                            "Shared or compressed blocks can inflate indexed sizes."
                        } else {
                            "Snapshots and shared blocks can reduce the space freed."
                        }
                        .into(),
                    ));
                }
            }
            _ => return,
        }
        let k = g.scale;
        let w = (560. * k).min(g.width - 20. * k);
        let compact = w < 536. * k;
        let rh = if compact { 23. * k } else { 26. * k };
        if compact {
            let width = w - 46. * k;
            let mut lines = Vec::new();
            for (title, value) in rows {
                if !title.is_empty() {
                    lines.push((title, String::new()));
                }
                for line in self.p.wrap(&value, width, 14. * k) {
                    lines.push((String::new(), line));
                }
            }
            rows = lines;
        }
        let range = self.overlay_range(rows.len(), g.height - 102. * k, rh, None);
        let h = range.len() as f64 * rh + 78. * k;
        let r = Rect((g.width - w) / 2., (g.height - h) / 2., w, h);
        self.p.ink(BLACK, 0.36);
        let _ = self.p.cr.paint();
        let corner = self.a.corner(14.);
        self.p.shadow(r, corner);
        self.p.rect(r, corner, pal.pop);
        self.p
            .stroke(r.inset(0.5), corner, pal.pop.mix(pal.fg, 0.15), 1.);
        self.zone(r, Target::None);
        self.p.text(
            title,
            Rect(r.0 + 22. * k, r.1 + 8. * k, w - 72. * k, 39. * k),
            18. * k,
            true,
            pal.fg,
            Align::Left,
        );
        self.icon_button(
            Target::Dismiss,
            Icon::Close,
            r.right() - 27. * k,
            r.1 + 27. * k,
            true,
        );
        self.divider(r.0 + 20. * k, r.1 + 51. * k, w - 40. * k);
        self.overlay_scrollbar(Rect(r.0, r.1 + 60. * k, r.2, h - 78. * k), range.len());
        for (i, index) in range.enumerate() {
            let (t, v) = &rows[index];
            let row = Rect(
                r.0 + 22. * k,
                r.1 + 58. * k + rh * i as f64,
                w - 44. * k,
                rh,
            );
            if compact && !t.is_empty() {
                self.p.text(t, row, 14. * k, true, pal.fg, Align::Left);
            } else if t.is_empty() {
                self.p.left(v, row, 14. * k, pal.sub);
            } else {
                let split = 178. * k;
                self.p.left(
                    t,
                    Rect(row.0, row.1, split - 6. * k, row.3),
                    14. * k,
                    pal.sub,
                );
                self.p.left(
                    v,
                    Rect(row.0 + split, row.1, row.2 - split, row.3),
                    14. * k,
                    pal.fg,
                );
            }
        }
    }

    pub(super) fn adornments(&mut self) {
        let a = self.a;
        let pal = self.p.pal;
        let k = self.g.scale;
        let g = self.g;
        if a.preferences.is_none()
            && let Some(i) = a.current
            && let Some(job) = &a.sources[i].scan
        {
            let label = if job.checking_clones.load(Relaxed) {
                format!(
                    "Checking clones · {} files",
                    number(job.inspected.load(Relaxed))
                )
            } else {
                format!(
                    "Scanning {} · {} entries",
                    a.sources[i].disk.label,
                    number(job.entries.load(Relaxed))
                )
            };
            let width = (290. * k).min(2. * g.cx - 12. * k);
            let r = Rect(g.cx - width * 0.5, 60. * k, width, 30. * k);
            self.p.rect(r, self.a.corner(10.), pal.pop);
            self.p.center(&label, r, 13. * k, pal.fg);
        }
        if a.overlay.is_none()
            && a.preferences.is_none()
            && let Some(job) = &a.staging
        {
            let label = format!(
                "Checking dropped files  ·  {} entries  ·  Esc to stop",
                number(job.entries.load(Relaxed))
            );
            let width = (430. * k).min(g.width - 16. * k);
            let r = Rect((g.width - width) * 0.5, g.height - 132. * k, width, 30. * k);
            self.p.rect(r, self.a.corner(10.), pal.pop);
            self.p.center(&label, r, 13. * k, pal.fg);
        }
        if let Some(overlay) = &a.overlay {
            self.zone(Rect(0., 0., g.width, g.height), Target::Backdrop);
            if let Overlay::Menu(m) = overlay {
                self.menu(m);
            } else if matches!(overlay, Overlay::SecureWarning | Overlay::SecureInfo) {
                self.secure_warning();
            } else {
                self.sheet(overlay);
            }
        }
        if a.overlay.is_none()
            && let Some((ref toast, start)) = a.toast
        {
            let width = (self.p.measure(toast, 14. * k, false) + 35. * k)
                .clamp(120. * k, g.width - 30. * k);
            let r = Rect(
                (g.width - width) / 2.,
                if a.current.is_some() && a.preferences.is_none() {
                    g.height - 111. * k
                } else {
                    g.height - 55. * k
                },
                width,
                34. * k,
            );
            self.p.cr.push_group();
            self.p.shadow(r, self.a.corner(10.));
            self.p.rect(r, self.a.corner(10.), pal.pop);
            self.p.center(toast, r.inset(6. * k), 14. * k, pal.fg);
            let _ = self.p.cr.pop_group_to_source();
            let _ = self.p.cr.paint_with_alpha(map::ease(
                (4. - self.time.duration_since(start).as_secs_f64()) / 0.22,
            ));
        }
        if let Some(drag) = &a.drag
            && drag.active
            && let Some(c) = a.candidate(drag.target)
        {
            let (x, y) = a.pointer;
            let name = c.tree.label(c.id);
            let bytes = size(c.tree.node(c.id).bytes);
            let w = self
                .p
                .measure(&name, 14. * k, false)
                .max(self.p.measure(&bytes, 14. * k, false))
                .min(235. * k)
                + 50. * k;
            let top = if self.tray_rect.has(x, y) {
                self.tray_rect.1 - 56. * k
            } else {
                y - 30. * k
            };
            let r = Rect(
                (x + 8. * k).min(g.width - w - 3.),
                top.max(4.).min(g.height - 50. * k),
                w,
                48. * k,
            );
            self.p.rect(r, self.a.corner(8.), pal.pop);
            self.p.stroke(r.inset(0.5), self.a.corner(8.), pal.line, 1.);
            let icon = if c.tree.node(c.id).dir() {
                Icon::Folder
            } else {
                Icon::File
            };
            self.icon(icon, r.0 + 18. * k, r.cy(), 16. * k, pal.sub);
            let line = |dy: f64| Rect(r.0 + 34. * k, r.1 + dy * k, w - 43. * k, 18. * k);
            self.p.left(&name, line(6.), 14. * k, pal.fg);
            self.p.left(&bytes, line(24.), 12.5 * k, pal.sub);
        }
        if a.drop_active {
            self.p.ink(pal.bg, 0.8);
            let _ = self.p.cr.paint();
            self.p.stroke(
                Rect(10., 10., g.width - 20., g.height - 20.),
                self.a.corner(10.),
                pal.accent,
                2.5,
            );
            if a.current.is_some() && a.preferences.is_none() {
                let over = a.drop_on_collector(a.pointer.0, a.pointer.1);
                let r = self.tray_rect;
                let ink = if over { pal.accent.ink() } else { pal.fg };
                self.p.rect(
                    r,
                    self.a.corner(12.),
                    if over { pal.accent } else { pal.pop },
                );
                self.p.stroke(r, self.a.corner(12.), pal.accent, 1.8 * k);
                self.p
                    .center("Drop here to add to the Collector", r, 15. * k, ink);
            }
            self.p.text(
                "Drop folders to scan",
                Rect(0., g.height / 2. - 30., g.width, 60.),
                21. * k,
                true,
                pal.fg,
                Align::Center,
            );
        }
    }
}
