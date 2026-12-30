//! COSMIC-style settings, drawn with the same Pango layout as the map.
use super::*;

#[derive(Clone, Copy)]
struct Style {
    bg: Color,
    rail: Color,
    card: Color,
    selected: Color,
    text: Color,
    label: Color,
    muted: Color,
    accent: Color,
}

impl Style {
    fn new(p: Palette) -> Self {
        if !p.orchid && !p.native {
            return Self {
                bg: C(0x1c1c1c),
                rail: C(0x272727),
                card: C(0x303030),
                selected: C(0x363636),
                text: C(0xf0f0f0),
                label: C(0xd6d6d6),
                muted: C(0xb1b1b1),
                accent: C(0x9ce6e5),
            };
        }
        let bg = p.bg;
        let rail = bg.mix(p.fg, 0.055);
        let card = bg.mix(p.fg, 0.095);
        let selected = bg.mix(p.fg, 0.13);
        Self {
            bg,
            rail,
            card,
            selected,
            text: p.fg.readable_on(card, 4.5),
            label: p.fg.mix(bg, 0.12).readable_on(card, 4.5),
            muted: p.sub.readable_on(card, 4.5),
            accent: p.accent.readable_on(selected, 4.5),
        }
    }
}

enum Control {
    Switch(bool),
    Choice(String),
    Link,
    Star(bool),
    Value(String),
    Slider,
}
struct Row {
    title: String,
    desc: Option<String>,
    item: Option<Pref>,
    control: Control,
}

impl Row {
    fn new(title: impl Into<String>, item: Pref, control: Control) -> Self {
        Self {
            title: title.into(),
            desc: None,
            item: Some(item),
            control,
        }
    }
    fn value(title: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            desc: None,
            item: None,
            control: Control::Value(value.into()),
        }
    }
    fn desc(mut self, s: impl Into<String>) -> Self {
        self.desc = Some(s.into());
        self
    }
    fn height(&self, narrow: bool) -> f64 {
        if self.desc.is_none() {
            55.
        } else if narrow && !matches!(self.control, Control::Star(_) | Control::Switch(_)) {
            84.
        } else {
            72.
        }
    }
}

type Groups = Vec<(&'static str, Vec<Row>)>;

fn groups(app: &App, page: Section) -> Groups {
    use Control::*;
    use Pref::*;
    use map::Theme;
    let settings = &app.settings;
    match page {
        Section::Appearance => {
            let native = settings.theme == Theme::Omarchy;
            let mut style = vec![];
            let choice = if native {
                Row::value("Active palette", "Omarchy")
            } else {
                Row::new(
                    "Color palette",
                    Palette,
                    Choice(
                        if settings.theme == Theme::Orchid {
                            "Orchid"
                        } else {
                            "Graphite"
                        }
                        .into(),
                    ),
                )
            };
            style.push(choice);
            style.push(Row::new("Follow Omarchy theme", Follow, Switch(native)));
            if native {
                style.push(Row::new(
                    "Theme the disk map",
                    ThemedMap,
                    Switch(settings.themed_map),
                ));
            }
            vec![
                ("Style", style),
                (
                    "Disk map",
                    vec![
                        Row::new("Detail level", Detail, Slider),
                        Row::new("Reduce motion", Reduced, Switch(settings.reduced)),
                    ],
                ),
            ]
        }
        Section::Scanning => {
            let mut g = vec![
                (
                    "File sizes",
                    vec![
                        Row::new("Use logical file sizes", Logical, Switch(settings.apparent))
                            .desc("Use file lengths on new scans."),
                    ],
                ),
                (
                    "Scan behavior",
                    vec![
                        Row::value(
                            "Scan workers",
                            format!("Automatic · up to {}", crate::scan::worker_count()),
                        ),
                        Row::value("Symbolic links", "Skip targets"),
                        Row::value("Hard links", "Count once"),
                    ],
                ),
            ];
            if !settings.apparent {
                g[0].1.push(
                    Row::new(
                        "Count full clones once",
                        Clones,
                        Switch(settings.check_clones),
                    )
                    .desc("Slower scan for Btrfs and XFS."),
                );
            }
            if let Some(s) = app.session() {
                let mut rows = vec![Row::new("Scan details", Details, Link)];
                if s.tree.issues + s.tree.omitted_mounts > 0 {
                    rows.push(Row::new(
                        "Unreadable paths and skipped mounts",
                        Coverage,
                        Link,
                    ));
                }
                if app.current.is_some_and(|i| !app.sources[i].disk.remote) {
                    rows.push(
                        Row::new("Scan as administrator…", Admin, Link)
                            .desc("Inspect restricted local folders with read-only access."),
                    );
                }
                g.push(("Current source", rows));
            }
            g
        }
        Section::Cleanup => {
            let desc = match settings.default_action {
                Action::Delete => "Permanently remove collected files and folders.",
                Action::Secure => "Overwrite file data once before permanent deletion.",
                Action::Trash => "Keep items in Trash until you empty it manually.",
            };
            vec![
                (
                    "Collector",
                    vec![
                        Row::new(
                            "Default action",
                            DefaultAction,
                            Choice(settings.default_action.label().into()),
                        )
                        .desc(desc),
                        Row::value("Countdown", "5 seconds"),
                        Row::new("About secure deletion", SecureInfo, Link),
                    ],
                ),
                (
                    "Trash",
                    vec![
                        Row::new("Open Trash", Trash, Link)
                            .desc("Restore items or empty Trash in the file manager."),
                        Row::new("Scan home Trash", ScanTrash, Link),
                    ],
                ),
            ]
        }
        Section::Locations => {
            let mut paths = vec![];
            for (i, s) in app
                .sources
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.disk.volume)
            {
                paths.push(
                    Row::new(
                        &s.disk.label,
                        Pref::Star(i),
                        Control::Star(settings.pins.contains(&s.disk.path)),
                    )
                    .desc(disk::display_name(s.disk.path.as_os_str())),
                );
            }
            paths.push(Row::new("Scan a folder…", Pick, Link));
            let mut tools = vec![Row::new("Open Disks utility", Inspector, Link)];
            if Path::new("/usr/bin/snapper").is_file() {
                tools.push(Row::new("System snapshots", Snapshots, Link));
            }
            vec![
                ("Starred and recent folders", paths),
                ("Storage tools", tools),
            ]
        }
        Section::Shortcuts => {
            let mut result = vec![];
            for (heading, rows) in [
                ("Navigation", &SHORTCUTS[..10]),
                ("Files and folders", &SHORTCUTS[10..16]),
                ("OmaDisk", &SHORTCUTS[16..]),
            ] {
                result.push((
                    heading,
                    rows.iter()
                        .map(|&(key, label)| Row::value(label, key))
                        .collect(),
                ));
            }
            result
        }
    }
}

impl Frame<'_, '_> {
    fn pref_hot(&self, item: Pref) -> bool {
        self.hot == Target::Pref(item)
    }

    fn pref_chrome(&mut self, prefs: &Preferences, s: Style, k: f64, rail: f64) {
        let g = self.g;
        let cy = Geometry::TOOLBAR * k * 0.5;
        let side = Rect(
            6. * k,
            2. * cy + 6. * k,
            rail - 6. * k,
            g.height - 2. * cy - 12. * k,
        );
        self.divider(0., cy * 2. - 1., g.width);
        let back = Rect(10. * k, cy - 18. * k, 119. * k, 36. * k);
        if self.pref_hot(Pref::Back) {
            self.p.rect(back, self.a.corner(9.), s.card);
        }
        self.icon(Icon::Back, back.0 + 17. * k, cy, 15. * k, s.text);
        self.p.text(
            "Settings",
            Rect(back.0 + 36. * k, back.1, 81. * k, back.3),
            15.5 * k,
            true,
            s.text,
            Align::Left,
        );
        self.zone(back, Target::Pref(Pref::Back));
        self.icon_button(
            Target::Pref(Pref::Sidebar),
            Icon::Sidebar,
            g.width - 28. * k,
            cy,
            true,
        );
        let end = g.width - 52. * k;
        if let Some(search) = &prefs.search {
            let w = (340. * k).min(end - 136. * k);
            let field = Rect(end - w, cy - 17. * k, w, 34. * k);
            self.p.rect(field, self.a.corner(8.), s.card);
            self.p
                .stroke(field.inset(0.5), self.a.corner(8.), s.accent, 1.);
            self.icon(Icon::Find, field.0 + 17. * k, cy, 15. * k, s.accent);
            self.p.left(
                if search.is_empty() {
                    "Search settings"
                } else {
                    search
                },
                Rect(field.0 + 35. * k, field.1, field.2 - 70. * k, field.3),
                14. * k,
                if search.is_empty() { s.muted } else { s.text },
            );
            let caret = field.0
                + 34. * k
                + self
                    .p
                    .measure(search, 14. * k, false)
                    .min(field.2 - 68. * k);
            self.p
                .polyline(&[(caret, cy - 8. * k), (caret, cy + 8. * k)], s.accent, 1.);
            self.zone(field, Target::Pref(Pref::Search));
            self.icon_button(
                Target::Pref(Pref::Clear),
                Icon::Close,
                end - 18. * k,
                cy,
                true,
            );
        } else {
            self.icon_button(
                Target::Pref(Pref::Search),
                Icon::Find,
                g.width - 68. * k,
                cy,
                true,
            );
        }
        if prefs.collapsed {
            return;
        }
        self.p.rect(side, self.a.corner(10.), s.rail);
        for (i, page) in Section::ALL.iter().copied().enumerate() {
            let item = Pref::Page(page);
            let r = Rect(
                side.0 + 8. * k,
                side.1 + (8. + 40. * i as f64) * k,
                side.2 - 16. * k,
                32. * k,
            );
            let active = page == prefs.page && prefs.search.as_ref().is_none_or(|q| q.is_empty());
            if active || self.pref_hot(item) {
                self.p.rect(
                    r,
                    self.a.corner(10.),
                    if active {
                        s.selected
                    } else {
                        s.rail.mix(s.text, 0.06)
                    },
                );
            }
            let ink = if active { s.accent } else { s.text };
            let icon = match page {
                Section::Appearance => Icon::Display,
                Section::Scanning => Icon::Drive,
                Section::Cleanup => Icon::Trash,
                Section::Locations => Icon::Folder,
                Section::Shortcuts => Icon::Keyboard,
            };
            if active && self.a.corner(10.) < 1. {
                self.p.rect(Rect(r.0, r.1, 2. * k, r.3), 0., s.accent);
            }
            if g.narrow() {
                self.icon(icon, r.cx(), r.cy(), 16. * k, ink);
            } else {
                self.icon(icon, r.0 + 21. * k, r.cy(), 16. * k, ink);
                self.p.left(
                    page.title(),
                    Rect(r.0 + 40. * k, r.1, r.2 - 46. * k, r.3),
                    14. * k,
                    ink,
                );
            }
            self.zone(r, Target::Pref(item));
        }
    }

    fn pref_row(&mut self, prefs: &Preferences, s: Style, r: Rect, row: &Row, k: f64) {
        let compact = r.2 < 380. * k;
        let left = r.0 + if compact { 14. * k } else { 22. * k };
        let right = r.right() - if compact { 16. * k } else { 30. * k };
        let hover = row.item.is_some_and(|item| self.pref_hot(item));
        if hover {
            self.p.rect(
                r.inset(3. * k),
                self.a.corner(6.),
                s.card.mix(
                    s.text,
                    if row.item.is_some_and(|i| self.pressed(Target::Pref(i))) {
                        0.1
                    } else {
                        0.055
                    },
                ),
            );
        }
        let cy = r.cy();
        let mut label_end = right;
        let fs = 14. * k;
        let mut hit = r;
        match &row.control {
            Control::Switch(on) => {
                let track = Rect(right - 46. * k, cy - 11. * k, 46. * k, 22. * k);
                let mut t = if *on { 1. } else { 0. };
                if let Some((item, start, value)) = prefs.switch
                    && Some(item) == row.item
                {
                    let f = map::ease(self.time.duration_since(start).as_secs_f64() / 0.15);
                    t = if value { f } else { 1. - f };
                }
                let base = s.card.mix(s.text, 0.31);
                let fill = base.mix(s.accent, t);
                self.p.rect(track, 11. * k, fill);
                self.p.dot(
                    track.0 + (11. + 24. * t) * k,
                    cy,
                    9. * k,
                    s.bg.readable_on(fill, 2.75),
                );
                label_end = track.0 - 13. * k;
            }
            Control::Slider => {
                let length = (r.2 * 0.29).min(192. * k);
                let track = Rect(
                    right - length - if compact { 8. * k } else { 48. * k },
                    cy - 2. * k,
                    length,
                    4. * k,
                );
                let pct = (f64::from(self.a.settings.detail) + 50.) / 100.;
                let x = track.0 + length * pct;
                if !compact {
                    self.p.right(
                        "Less",
                        Rect(track.0 - 66. * k, r.1, 48. * k, r.3),
                        14. * k,
                        s.label,
                    );
                    self.p.left(
                        "More",
                        Rect(track.right() + 17. * k, r.1, 50. * k, r.3),
                        14. * k,
                        s.label,
                    );
                }
                self.p.rect(track, 2. * k, s.card.mix(s.text, 0.4));
                self.p.rect(
                    Rect(track.0, track.1, length * pct, track.3),
                    2. * k,
                    s.accent,
                );
                self.p.polyline(
                    &[(track.cx(), cy + 6. * k), (track.cx(), cy + 12. * k)],
                    s.muted,
                    1.3 * k,
                );
                self.p
                    .dot(x, cy, if hover { 11. * k } else { 10. * k }, s.accent);
                label_end = track.0 - if compact { 18. * k } else { 78. * k };
                hit = Rect(track.0 - 10. * k, cy - 19. * k, track.2 + 20. * k, 38. * k);
                prefs.slider.set(track);
            }
            Control::Value(v) | Control::Choice(v) => {
                let choice = matches!(row.control, Control::Choice(_));
                let x = if choice { right - 22. * k } else { right };
                let w = (self.p.measure(v, fs, false) + 4. * k).min(r.2 * 0.51);
                self.p.right(
                    v,
                    Rect(
                        x - w,
                        if row.desc.is_some() {
                            r.1 + 6. * k
                        } else {
                            r.1
                        },
                        w,
                        if row.desc.is_some() { 31. * k } else { r.3 },
                    ),
                    fs,
                    s.label,
                );
                label_end = x - w - 15. * k;
                if row.item == Some(Pref::Palette) || row.title == "Active palette" {
                    let colors = if self.a.settings.theme == map::Theme::Omarchy {
                        let c = self.a.colors;
                        [c.red, c.yellow, c.green, c.accent]
                    } else if self.p.pal.orchid {
                        [C(0x915bff), C(0xe763cb), C(0xff905d), C(0xe5e16a)]
                    } else {
                        [C(0x85f746), C(0x53cfff), C(0x9151ff), C(0xff60c6)]
                    };
                    for (i, c) in colors.into_iter().enumerate() {
                        let dx = x - w - (44. - 10. * i as f64) * k;
                        self.p.dot(dx, cy, 6.7 * k, s.card);
                        self.p.dot(dx, cy, 5.3 * k, c);
                    }
                    label_end -= 58. * k;
                }
                if choice {
                    let y = if row.desc.is_some() {
                        r.1 + 21. * k
                    } else {
                        cy
                    };
                    self.icon(Icon::Down, right - 7. * k, y, 12. * k, s.label);
                }
            }
            Control::Link => {
                self.icon(Icon::Forward, right - 7. * k, cy, 12. * k, s.label);
                label_end -= 26. * k;
            }
            Control::Star(on) => {
                self.icon(
                    if *on { Icon::Star } else { Icon::StarOutline },
                    right - 8. * k,
                    cy,
                    16. * k,
                    if *on { s.accent } else { s.muted },
                );
                label_end -= 28. * k;
            }
        }
        if let Some(desc) = &row.desc {
            self.p.left(
                &row.title,
                Rect(left, r.1 + 6. * k, label_end - left, 31. * k),
                fs,
                s.text,
            );
            if r.3 > 80. * k {
                let width = right - left;
                for (i, line) in self
                    .p
                    .wrap(desc, width - 2. * k, 13.1 * k)
                    .into_iter()
                    .take(2)
                    .enumerate()
                {
                    self.p.left(
                        &line,
                        Rect(left, r.1 + (34. + 18. * i as f64) * k, width, 18. * k),
                        13.1 * k,
                        s.muted,
                    );
                }
            } else {
                self.p.left(
                    desc,
                    Rect(
                        left,
                        r.1 + 34. * k,
                        if matches!(row.control, Control::Switch(_)) {
                            label_end - left
                        } else {
                            right - left - 16. * k
                        },
                        25. * k,
                    ),
                    13.1 * k,
                    s.muted,
                );
            }
        } else {
            self.p.left(
                &row.title,
                Rect(left, r.1, label_end - left, r.3),
                fs,
                s.label,
            );
        }
        if let Some(item) = row.item {
            self.zone(hit, Target::Pref(item));
            if prefs.focused == Some(item) {
                self.p
                    .stroke(hit.inset(2. * k), self.a.corner(6.), s.accent, 1.3 * k);
            }
        }
    }

    pub(super) fn preferences(&mut self, prefs: &Preferences) {
        let g = self.g;
        let k = g.scale;
        let s = Style::new(self.p.pal);
        // Popovers use the same surface and accent as the settings page.
        self.p.pal = Palette {
            bg: s.bg,
            pane: s.rail,
            pop: s.card,
            fg: s.text,
            accent: s.accent,
            sub: s.muted,
            line: s.bg.mix(s.text, 0.13),
            select: s.selected,
            selected_text: s.text,
            ..self.p.pal
        };
        let cr = self.p.cr;
        self.p.ink(s.bg, 1.);
        let _ = cr.paint();
        let rail = if prefs.collapsed {
            0.
        } else if g.narrow() {
            58. * k
        } else {
            (g.width * 0.267).clamp(166. * k, 248. * k)
        };
        self.pref_chrome(prefs, s, k, rail);
        let gap = (g.width * 0.06 - 20. * k).clamp(14. * k, 58. * k);
        let width = (g.width - rail - gap * 2.).min(720. * k);
        let left = rail + (g.width - rail - width) * 0.5;
        let query = prefs
            .search
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        self.p.text(
            if query.is_empty() {
                prefs.page.title()
            } else {
                "Search results"
            },
            Rect(left, 69. * k, width, 36. * k),
            22. * k,
            true,
            s.text,
            Align::Left,
        );
        let mut content = vec![];
        for page in Section::ALL {
            if query.is_empty() && page != prefs.page {
                continue;
            }
            for (name, mut rows) in groups(self.a, page) {
                if !query.is_empty() {
                    rows.retain(|row| {
                        let value = match &row.control {
                            Control::Choice(v) | Control::Value(v) => v.as_str(),
                            _ => "",
                        };
                        format!(
                            "{} {name} {} {} {value}",
                            page.title(),
                            row.title,
                            row.desc.as_deref().unwrap_or("")
                        )
                        .to_lowercase()
                        .contains(&query)
                    });
                }
                if page == Section::Shortcuts && width < 535. * k {
                    for row in &mut rows {
                        if let Control::Value(key) = &row.control {
                            *row = Row::value(key, "").desc(&row.title);
                        }
                    }
                }
                if !rows.is_empty() {
                    content.push((page, name, rows));
                }
            }
        }
        let reset = query.is_empty()
            && matches!(
                prefs.page,
                Section::Appearance | Section::Cleanup | Section::Scanning
            );
        let top = 109. * k;
        let height = |row: &Row| row.height(width < 380. * k);
        let total = content
            .iter()
            .map(|(_, _, rows)| 56. + rows.iter().map(height).sum::<f64>())
            .sum::<f64>()
            * k
            + (if reset { 74. } else { 22. }) * k;
        let max = (top + total - g.height).max(0.);
        prefs.max_scroll.set(max);
        let scroll = prefs.scroll.min(max);
        let mut y = top - scroll;
        let first = self.zones.len();
        let _ = cr.save();
        cr.rectangle(left - 3., top, width + 6., (g.height - top).max(0.));
        cr.clip();
        if content.is_empty() {
            self.p.left(
                "No matching settings",
                Rect(left, y + 15. * k, width, 28. * k),
                15. * k,
                s.muted,
            );
        }
        for (page, name, rows) in content {
            let caption = if query.is_empty() {
                name.into()
            } else {
                format!("{}   ·   {name}", page.title())
            };
            self.p.text(
                &caption,
                Rect(left, y + 16. * k, width, 24. * k),
                14.7 * k,
                true,
                s.text,
                Align::Left,
            );
            let group_h = rows.iter().map(height).sum::<f64>() * k;
            y += 46. * k;
            self.p
                .rect(Rect(left, y, width, group_h), self.a.corner(10.), s.card);
            for (j, row) in rows.iter().enumerate() {
                let h = height(row) * k;
                if y + h > top && y < g.height {
                    if j > 0 {
                        self.p.polyline(
                            &[(left + 16. * k, y), (left + width - 16. * k, y)],
                            s.bg,
                            1.,
                        );
                    }
                    self.pref_row(prefs, s, Rect(left, y, width, h), row, k);
                }
                y += h;
            }
            y += 10. * k;
        }
        if reset {
            let text = "Reset to default";
            let w = self.p.measure(text, 13.5 * k, true) + 32. * k;
            let b = Rect(left, y + 13. * k, w, 36. * k);
            self.button(
                b,
                Target::Pref(Pref::Reset),
                text,
                Button::Tonal,
                None,
                None,
            );
        }
        let _ = cr.restore();
        // Clip hit testing together with the scrollable content.
        for (r, _) in &mut self.zones[first..] {
            let end = r.bottom().min(g.height);
            r.1 = r.1.max(top);
            r.3 = (end - r.1).max(0.);
        }
        self.zones.retain(|(r, _)| r.3 > 0.);
        if max > 0. {
            let track = g.height - top - 12. * k;
            let thumb = (track * track / total).max(22. * k);
            self.p.rect(
                Rect(
                    g.width - 7. * k,
                    top + (track - thumb) * scroll / max,
                    3. * k,
                    thumb,
                ),
                2. * k,
                s.card.mix(s.text, 0.3),
            );
        }
    }
}
