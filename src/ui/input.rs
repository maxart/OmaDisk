use super::*;
use crate::{cleanup::eligible, map::Theme};
use gtk::gdk::Key;

impl App {
    /// Button menus stay attached when the window is resized. Context
    /// menus open at the supplied pointer position.
    pub(super) fn menu(&mut self, anchor: Option<Target>, choices: Vec<(String, Command)>) {
        if choices.is_empty() {
            return;
        }
        let (x, y) = self.pointer;
        self.overlay_first = 0;
        self.focus = None;
        self.drag = None;
        self.hover = Target::None;
        self.zones.clear();
        self.overlay = Some(Overlay::Menu(Menu {
            x,
            y,
            anchor,
            choices,
            selected: None,
        }));
    }

    fn action_menu(&mut self, default: bool) {
        if !default && self.collector.items.is_empty() {
            return;
        }
        self.menu(
            Some(if default {
                Target::Pref(Pref::DefaultAction)
            } else {
                Target::ActionMenu
            }),
            Action::ALL
                .into_iter()
                .map(|action| {
                    (
                        action.label().to_owned(),
                        if default {
                            Command::DefaultAction(action)
                        } else {
                            Command::BatchAction(action)
                        },
                    )
                })
                .collect(),
        );
    }

    fn source_menu(&mut self, i: usize, anchor: Option<Target>) {
        let Some(s) = self.sources.get(i) else { return };
        let path = s.disk.path.clone();
        if s.error.as_deref() == Some("Disconnected") && s.disk.volume {
            self.menu(
                anchor,
                vec![("Remove from list".into(), Command::RemoveSource(i))],
            );
            return;
        }
        let mut choices = vec![
            (
                if s.result.is_some() { "Rescan" } else { "Scan" }.into(),
                Command::Rescan(i),
            ),
            ("Show in file manager".into(), Command::Reveal(path.clone())),
            ("Open in Terminal".into(), Command::Terminal(path.clone())),
            ("Copy path".into(), Command::Copy(path.clone())),
        ];
        if !s.disk.remote {
            choices.insert(
                1,
                (
                    "Scan as administrator…".into(),
                    Command::InspectRestricted(path.clone()),
                ),
            );
        }
        if !s.disk.volume {
            let pin = self.settings.pins.contains(&path);
            choices.push((
                if pin { "Unpin folder" } else { "Pin folder" }.into(),
                Command::Pin(i),
            ));
            if path != disk::home() {
                choices.push(("Remove from list".into(), Command::RemoveSource(i)));
            }
        }
        if s.result.is_some() {
            choices.push(("Forget scan results".into(), Command::Forget(i)));
        }
        self.menu(anchor, choices);
    }

    pub fn context(&mut self, t: Target) {
        if self.deleting.is_some() || self.preferences.is_some() {
            return;
        }
        if let Target::Source(i) | Target::SourceMenu(i) | Target::Pin(i) = t {
            self.source_menu(i, None);
            return;
        }
        if t == Target::Collector && !self.collector.items.is_empty() {
            self.menu(None, vec![("Clear Collector".into(), Command::Clear)]);
            return;
        }
        let Some(c) = self.candidate(t) else { return };
        let id = c.id;
        let mut choices = vec![("Preview".into(), Command::Preview(c.clone()))];
        if !c.tree.node(id).read_only() {
            choices.push((
                "Show in file manager".into(),
                Command::Reveal(c.path.clone()),
            ));
            let directory = if c.tree.node(id).dir() {
                c.path.as_path()
            } else {
                c.path.parent().unwrap_or(&c.path)
            };
            choices.push((
                "Open in Terminal".into(),
                Command::Terminal(directory.to_owned()),
            ));
            choices.push(("Copy path".into(), Command::Copy(c.path.clone())));
            if c.tree.node(id).dir() {
                choices.push(("Scan this folder".into(), Command::Scan(c.path.clone())));
            } else if c.tree.node(id).kind == crate::scan::Kind::File {
                choices.push((
                    "Open with default app".into(),
                    Command::Open(c.path.clone()),
                ));
            }
            if let Some(i) = self.collector.index(&c.path) {
                choices.push(("Remove from Collector".into(), Command::Uncollect(i)));
            } else if eligible(&c.tree, id).is_ok() {
                choices.push(("Move to Collector".into(), Command::Collect(id)));
            }
        }
        if matches!(t, Target::Map(_))
            && let Some(s) = self.session()
            && c.tree.node(id).parent != s.id()
        {
            choices.push((
                "Show enclosing folder".into(),
                Command::GoTo(c.tree.node(id).parent),
            ));
        }
        self.menu(None, choices);
    }

    pub(super) fn execute(&mut self, cmd: Command) {
        self.overlay = None;
        self.overlay_first = 0;
        self.hover = Target::None;
        self.zones.clear();
        match cmd {
            Command::ChooseDefault => self.action_menu(true),
            Command::DefaultAction(mode) => {
                // An explicit action belongs to the current batch. Changing
                // preferences must never silently replace a Trash selection.
                self.settings.default_action = mode;
                self.save();
            }
            Command::BatchAction(mode) => {
                self.batch_action = Some(mode);
            }
            Command::OpenTrash => self.effects.push(Effect::OpenTrash),
            Command::OpenNetwork => self.effects.push(Effect::OpenNetwork),
            Command::CloudInfo => self.overlay = Some(Overlay::Cloud),
            Command::Collect(id) => self.collect(id),
            Command::Uncollect(i) => self.uncollect(i),
            Command::Clear => {
                let before = std::mem::take(&mut self.collector);
                self.remember(before);
            }
            Command::Copy(p) => self.effects.push(Effect::Copy(p)),
            Command::Reveal(p) => self.effects.push(Effect::Reveal(p)),
            Command::Open(p) => self.effects.push(Effect::Open(p)),
            Command::Terminal(p) => self.effects.push(Effect::Terminal(p)),
            Command::Preview(c) => self.effects.push(Effect::Preview(c)),
            Command::Choose => self.effects.push(Effect::Pick),
            Command::Scan(p) => self.request(p),
            Command::InspectRestricted(p) => self.request_mode(p, true),
            Command::Rescan(i) => {
                if let Some(s) = self.sources.get(i) {
                    self.request(s.disk.path.clone());
                }
            }
            Command::Forget(i) | Command::RemoveSource(i) => {
                if i >= self.sources.len() {
                    return;
                }
                if self.collector.items.iter().any(|item| {
                    self.sources[i]
                        .result
                        .as_ref()
                        .is_some_and(|r| Arc::ptr_eq(&item.tree, &r.tree))
                }) {
                    self.notice("Remove the scan’s items from the Collector first.");
                    return;
                }
                self.cancel(i);
                self.undo.clear();
                self.redo.clear();
                if self.last == Some(i) {
                    self.last = None;
                }
                if matches!(cmd, Command::RemoveSource(_)) {
                    let src = self.sources.remove(i);
                    self.settings.pins.retain(|p| *p != src.disk.path);
                    self.overview_select = None;
                    if let Some(j) = self.last
                        && j > i
                    {
                        self.last = Some(j - 1);
                    }
                    self.save();
                } else {
                    self.sources[i].result = None;
                }
            }
            Command::Pin(i) => {
                let Some(source) = self.sources.get(i) else {
                    return;
                };
                let p = &source.disk.path;
                if p.to_str().is_none() {
                    self.notice("This folder name cannot be saved to settings.");
                    return;
                }
                if self.settings.pins.contains(p) {
                    self.settings.pins.retain(|v| v != p);
                } else {
                    self.settings.pins.push(p.clone());
                }
                self.save();
            }
            Command::Theme(theme) => {
                self.settings.theme = theme;
                if theme != Theme::Omarchy {
                    self.settings.builtin = theme;
                }
                self.resize(self.geometry.width, self.geometry.height);
                self.sync_collector(false);
                self.save();
            }
            Command::ThemedMap => {
                self.settings.themed_map = !self.settings.themed_map;
                self.save();
            }
            Command::Apparent => {
                self.settings.apparent = !self.settings.apparent;
                self.save();
            }
            Command::Reduced => {
                self.settings.reduced = !self.settings.reduced;
                self.save();
            }
            Command::Help => self.overlay = Some(Overlay::Help),
            Command::Details => self.overlay = Some(Overlay::Details),
            Command::GoTo(id) => self.go(id),
            Command::Snapshots => self.effects.push(Effect::Report(None)),
            Command::Inspector => self.effects.push(Effect::Inspector),
        }
    }

    pub fn click(&mut self, t: Target, ctrl: bool) {
        if self.deleting.is_some() && t != Target::Stop {
            return;
        }
        if matches!(self.overlay, Some(Overlay::SecureWarning))
            && t == Target::ConfirmSecure
            && self.action() == Action::Secure
        {
            self.begin_countdown();
            return;
        }
        if self.overlay.is_some() && t == Target::None {
            return;
        }
        if self.overlay.is_some() && !matches!(t, Target::Menu(_)) {
            self.overlay = None;
            self.zones.clear();
            self.hover = Target::None;
            return;
        }
        if self.preferences.is_some()
            && !matches!(t, Target::Pref(_) | Target::ShowIssues | Target::Menu(_))
        {
            self.toast = None;
            return;
        }
        if ctrl
            && let Some(c) = self.candidate(t)
            && !c.tree.node(c.id).read_only()
        {
            self.effects.push(Effect::Reveal(c.path));
            return;
        }
        match t {
            Target::None => {
                self.tray_open = false;
                self.toast = None;
            }
            Target::Back => self.history(-1),
            Target::Forward => self.history(1),
            Target::Overview => self.overview(),
            Target::Crumb(id) => self.go(id),
            Target::Ancestors(id) => {
                if let Some(session) = self.session() {
                    let choices = session
                        .tree
                        .chain(id)
                        .into_iter()
                        .map(|id| (session.tree.label(id), Command::GoTo(id)))
                        .collect();
                    self.menu(Some(t), choices);
                }
            }
            Target::Hub => self.up(),
            Target::Help => self.overlay = Some(Overlay::Help),
            Target::Details => self.overlay = Some(Overlay::Details),
            Target::ShowIssues => {
                if let Some(s) = self.session() {
                    self.effects.push(Effect::Report(Some(s.tree.clone())));
                }
            }
            Target::Refresh => {
                if let Some(i) = self.current {
                    self.execute(Command::Rescan(i))
                }
            }
            Target::Settings => self.open_preferences(),
            Target::Pref(item) => self.preference_click(item),
            Target::Folder => self.effects.push(Effect::Pick),
            Target::Network => {
                let mut choices: Vec<_> = self
                    .sources
                    .iter()
                    .filter(|s| s.disk.remote && s.disk.volume && s.error.is_none())
                    .take(9)
                    .map(|s| {
                        (
                            format!("Scan {}", s.disk.label),
                            Command::Scan(s.disk.path.clone()),
                        )
                    })
                    .collect();
                choices.extend([
                    ("Browse Network…".into(), Command::OpenNetwork),
                    ("Scan a mounted folder…".into(), Command::Choose),
                    ("About cloud scans".into(), Command::CloudInfo),
                ]);
                self.menu(Some(t), choices);
            }
            Target::Places => {
                let home = disk::home();
                let mut choices = vec![("Home".into(), Command::Scan(home.clone()))];
                for name in [
                    "Downloads",
                    "Documents",
                    "Videos",
                    "Pictures",
                    "Music",
                    "Work",
                    ".cache",
                    ".local/share/Trash",
                ] {
                    let p = home.join(name);
                    if p.is_dir() {
                        choices.push((name.to_owned(), Command::Scan(p)));
                    }
                }
                choices.push(("Other folder…".into(), Command::Choose));
                self.menu(Some(t), choices);
            }
            Target::Source(i) => {
                if let Some(s) = self.sources.get(i) {
                    if s.result.is_some() {
                        self.show(i);
                    } else {
                        self.request(s.disk.path.clone());
                    }
                }
            }
            Target::SourceMenu(i) => self.source_menu(i, Some(t)),
            Target::Cancel(i) => self.cancel(i),
            Target::Pin(i) => self.execute(Command::Pin(i)),
            Target::Collector => {
                if self.current.is_none()
                    && let Some(i) = self.last
                {
                    self.show(i);
                }
                if self.collector.items.is_empty() {
                    self.notice("Drag slices here, or point and press Delete.");
                } else {
                    self.toggle_tray();
                }
            }
            Target::Tray(_) => self.preview(t),
            Target::Uncollect(i) => self.uncollect(i),
            Target::Delete => self.start_delete(),
            Target::ActionMenu => self.action_menu(false),
            Target::ConfirmSecure => {}
            Target::Stop => self.stop(),
            Target::Row(key) | Target::Map(key) => match key {
                Slice::Entry(id) => {
                    if let Some(s) = self.session() {
                        if s.tree.node(id).dir() && !s.missing.contains(&id) {
                            self.go(id);
                        } else {
                            self.preview(t);
                        }
                    }
                }
                Slice::Small(id) => {
                    self.go(id);
                    let n = self.visible_rows;
                    if let Some(s) = self.session_mut() {
                        let i = if matches!(t, Target::Row(_)) {
                            s.rows(id).limit
                        } else {
                            s.map.tails.get(&id).map_or(0, |tail| tail.start)
                        }
                        .min(s.tree.children(id).len().saturating_sub(1));
                        s.expanded = true;
                        s.scroll = i
                            .saturating_sub(n / 3)
                            .min(s.tree.children(id).len().saturating_sub(n));
                        s.selection = Some(i);
                    }
                }
                Slice::Hidden => self.overlay = Some(Overlay::Hidden),
                Slice::Free => self.overlay = Some(Overlay::Details),
            },
            Target::Menu(i) => {
                if let Some(Overlay::Menu(m)) = &self.overlay
                    && let Some((_, cmd)) = m.choices.get(i)
                {
                    self.execute(cmd.clone());
                }
            }
            Target::Dismiss | Target::Backdrop => self.overlay = None,
        }
    }

    pub fn motion(&mut self, x: f64, y: f64) -> bool {
        self.pointer = (x, y);
        let mut had_focus = self.focus.take().is_some();
        if let Some(p) = &mut self.preferences {
            had_focus |= p.focused.take().is_some();
            if self
                .drag
                .as_ref()
                .is_some_and(|d| d.target == Target::Pref(Pref::Detail))
            {
                self.slide_detail(x);
                return true;
            }
        }
        if let Some(d) = &mut self.drag {
            if !d.active
                && (x - d.start.0).hypot(y - d.start.1) > 5.
                && (d.target.entry().is_some() || matches!(d.target, Target::Tray(_)))
            {
                d.active = true;
                self.sync_collector(true);
            }
            if self.drag.as_ref().is_some_and(|d| d.active) {
                self.hover = Target::None;
                return true;
            }
        }
        let hit = self.target(x, y);
        if hit == self.hover
            && !had_focus
            && self.overview_select.is_none()
            && self.session().is_none_or(|s| s.selection.is_none())
        {
            return false;
        }
        self.hover = hit;
        self.hover_since = Instant::now();
        self.checked_hover = false;
        if let Some(Overlay::Menu(m)) = &mut self.overlay {
            m.selected = None;
        }
        if let Some(s) = self.session_mut() {
            s.selection = None;
        }
        self.overview_select = None;
        true
    }

    pub fn press(&mut self, x: f64, y: f64, button: u32) {
        self.motion(x, y);
        let hit = self.target(x, y);
        if self.deleting.is_some() {
            // Stop on press. A release after the deadline would be too late.
            if button == 1 && hit == Target::Stop {
                self.click(hit, false);
            }
            return;
        }
        if button == 1 && hit == Target::Pref(Pref::Detail) {
            self.slide_detail(x);
        }
        match button {
            1 => {
                self.drag = Some(Drag {
                    target: hit,
                    start: (x, y),
                    active: false,
                })
            }
            3 => self.context(hit),
            8 if self.preferences.is_some() => self.close_preferences(),
            8 | 9 if self.deleting.is_none() && self.preferences.is_none() => {
                self.history(if button == 8 { -1 } else { 1 })
            }
            _ => {}
        }
    }

    pub fn release(&mut self, x: f64, y: f64, ctrl: bool) {
        let Some(d) = self.drag.take() else { return };
        if d.target == Target::Pref(Pref::Detail) {
            self.slide_detail(x);
            self.save();
            return;
        }
        if d.active {
            if let Some(id) = d.target.entry()
                && self.tray_rect.has(x, y)
            {
                self.collect(id);
            } else if let Target::Tray(i) = d.target
                && !self.tray_rect.has(x, y)
            {
                self.uncollect(i);
            } else {
                self.sync_collector(true);
            }
        } else if d.target == self.target(x, y) {
            self.click(d.target, ctrl);
        }
    }

    pub fn cancel_drag(&mut self) {
        if let Some(d) = self.drag.take() {
            if d.target == Target::Pref(Pref::Detail) {
                self.save();
            } else if d.active {
                self.sync_collector(true);
            }
        }
    }

    pub fn scroll(&mut self, amount: isize) {
        self.focus = None;
        if self.deleting.is_some() {
            return;
        }
        if self.overlay.is_some() {
            self.overlay_first = self
                .overlay_first
                .saturating_add_signed(amount)
                .min(self.overlay_max);
            self.hover = Target::None;
            if let Some(Overlay::Menu(m)) = &mut self.overlay {
                m.selected = None;
            }
            return;
        }
        if let Some(p) = &mut self.preferences {
            p.scroll = (p.scroll + amount as f64 * 18.).clamp(0., p.max_scroll.get());
            self.hover = Target::None;
            p.focused = None;
            return;
        }
        if self.tray_open && self.tray_rect.has(self.pointer.0, self.pointer.1) {
            self.tray_scroll = self
                .tray_scroll
                .saturating_add_signed(amount)
                .min(self.collector.items.len().saturating_sub(self.visible_tray));
        } else if self.current.is_some() {
            let n = self.visible_rows;
            if let Some(s) = self.session_mut() {
                let max = s.rows(s.id()).len().saturating_sub(n);
                s.scroll = s.scroll.saturating_add_signed(amount).min(max);
                s.selection = None;
            }
        } else {
            self.overview_scroll = self
                .overview_scroll
                .saturating_add_signed(amount)
                .min(self.sources.len().saturating_sub(self.visible_sources));
            self.overview_select = None;
        }
        self.hover = Target::None;
    }

    fn arrow_key(&mut self, key: Key) {
        let advance = |prev: Option<usize>, len: usize, page: usize| {
            let last = len.saturating_sub(1);
            let curr = prev.unwrap_or(0);
            match key {
                Key::Up => prev.map_or(last, |i| i.saturating_sub(1)),
                Key::Down => prev.map_or(0, |i| (i + 1).min(last)),
                Key::Page_Up => curr.saturating_sub(page),
                Key::Page_Down => (curr + page).min(last),
                Key::End => last,
                _ => 0,
            }
        };
        let scroll = |i: usize, y: usize, n: usize| y.min(i).max((i + 1).saturating_sub(n));
        if let Some(Overlay::Menu(m)) = &mut self.overlay {
            m.selected = Some(advance(m.selected, m.choices.len(), 5));
        } else if self.current.is_some() {
            let n = self.visible_rows;
            if let Some(s) = self.session_mut() {
                let len = s.rows(s.id()).len();
                if len == 0 {
                    return;
                }
                let i = advance(s.selection, len, n);
                s.selection = Some(i);
                s.scroll = scroll(i, s.scroll, n);
            }
        } else {
            let n = self.visible_sources;
            let i = advance(self.overview_select, self.sources.len(), n);
            self.overview_select = Some(i);
            self.overview_scroll = scroll(i, self.overview_scroll, n);
        }
        self.hover = Target::None;
    }

    fn tab(&mut self, backwards: bool) {
        // Only visible controls participate. Arrow keys handle the long data lists.
        let mut controls = Vec::new();
        for &(_, t) in &self.zones {
            if matches!(
                t,
                Target::None | Target::Backdrop | Target::Row(_) | Target::Map(_)
            ) || controls.iter().any(|(_, _, prev)| *prev == t)
            {
                continue;
            }
            if let Some(r) = t.control_rect(&self.zones) {
                controls.push((r.cy().round() as i32, r.0.round() as i32, t));
            }
        }
        let count = controls.len();
        if count == 0 {
            return;
        }
        controls.sort_by_key(|&(y, x, _)| (y, x));
        let prev = self
            .focus
            .or_else(|| self.overview_select.map(|_| self.selected()));
        let i = controls.iter().position(|(_, _, t)| Some(*t) == prev);
        let next = if backwards {
            i.map_or(count - 1, |i| (i + count - 1) % count)
        } else {
            i.map_or(0, |i| (i + 1) % count)
        };
        self.focus = Some(controls[next].2);
        self.hover = Target::None;
        self.overview_select = None;
        if let Some(s) = self.session_mut() {
            s.selection = None;
        }
    }

    // Use the same popup placement as a pointer click, without moving the cursor.
    fn activate_control(&mut self, target: Target, context: bool) {
        let previous = self.pointer;
        if let Some(r) = target.control_rect(&self.zones) {
            self.pointer = (r.cx(), r.cy());
        } else if !context {
            return;
        }
        if context {
            self.context(target);
        } else {
            self.click(target, false);
        }
        self.pointer = previous;
        if let Some(Overlay::Menu(menu)) = &mut self.overlay {
            menu.selected = Some(0);
            if let Target::Source(i) | Target::Pin(i) | Target::SourceMenu(i) = target {
                menu.anchor = Some(Target::SourceMenu(i));
            }
        }
    }

    pub fn key(&mut self, key: Key, ctrl: bool, shift: bool, alt: bool) {
        if self.preferences.is_some() && self.overlay.is_none() {
            self.preference_key(key, ctrl, shift);
            return;
        }
        let key = key.to_lower();
        if key == Key::Escape {
            if self.deleting.is_some() {
                self.stop();
            } else if self.overlay.take().is_some() {
                self.zones.clear();
                self.hover = Target::None;
            } else if self.drag.is_some() {
                self.cancel_drag();
            } else if self.focus.take().is_some() {
                self.hover = Target::None;
            } else if let Some(staging) = self.staging.take() {
                staging.stop();
                self.staged_paths.clear();
                self.notice("Stopped checking dropped files.");
            } else if self.tray_open {
                self.tray_open = false;
            } else if let Some(path) = &self.pending
                && let Some(i) = self.sources.iter().position(|s| &s.disk.path == path)
            {
                self.cancel(i);
            } else if self.current.is_some() {
                self.history(-1);
            }
            return;
        }
        if self.deleting.is_some() {
            return;
        }
        if key == Key::q || (key == Key::w && ctrl) {
            self.effects.push(Effect::Close);
            return;
        }
        if key == Key::question || key == Key::F1 {
            self.overlay_first = 0;
            self.overlay = if matches!(self.overlay, Some(Overlay::Help)) {
                None
            } else {
                Some(Overlay::Help)
            };
            return;
        }
        if matches!(self.overlay, Some(Overlay::Menu(_))) {
            match key {
                Key::Up | Key::Down | Key::Home | Key::End | Key::Page_Up | Key::Page_Down => {
                    self.arrow_key(key)
                }
                Key::Return | Key::KP_Enter => {
                    if let Some(Overlay::Menu(m)) = &self.overlay
                        && let Some(i) = m.selected
                    {
                        self.click(Target::Menu(i), false);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.overlay.is_some() {
            if ctrl && key == Key::Return && matches!(self.overlay, Some(Overlay::SecureWarning)) {
                self.click(Target::ConfirmSecure, false);
                return;
            }
            match key {
                Key::Return | Key::space => self.overlay = None,
                Key::Up => self.scroll(-1),
                Key::Down => self.scroll(1),
                Key::Page_Up => self.scroll(-8),
                Key::Page_Down => self.scroll(8),
                Key::Home => self.overlay_first = 0,
                Key::End => self.overlay_first = self.overlay_max,
                _ => {}
            }
            return;
        }
        if matches!(key, Key::Tab | Key::ISO_Left_Tab) {
            self.tab(shift || key == Key::ISO_Left_Tab);
            return;
        }
        let selected = self.selected();
        if key == Key::Menu || (key == Key::F10 && shift) {
            self.activate_control(selected, true);
            return;
        }
        if !ctrl
            && matches!(key, Key::Return | Key::KP_Enter | Key::space)
            && let Some(target) = self.focus.take()
        {
            self.activate_control(target, false);
            return;
        }
        if !matches!(
            key,
            Key::Shift_L | Key::Shift_R | Key::Control_L | Key::Control_R | Key::Alt_L | Key::Alt_R
        ) {
            self.focus = None;
        }
        match key {
            Key::comma if ctrl => {
                self.pointer = (self.geometry.width - 26., 38.);
                self.open_preferences();
            }
            Key::F10 if self.current.is_some() && !self.collector.items.is_empty() => {
                self.pointer = (self.geometry.tray.right() - 40., self.geometry.tray.cy());
                self.action_menu(false);
            }
            Key::Return if ctrl && self.tray_open => self.start_delete(),
            Key::Up if ctrl => self.up(),
            Key::Up | Key::Down | Key::Home | Key::End | Key::Page_Down | Key::Page_Up => {
                self.arrow_key(key)
            }
            Key::Left if alt => self.history(-1),
            Key::Right if alt => self.history(1),
            Key::bracketleft if ctrl => self.history(-1),
            Key::bracketright if ctrl => self.history(1),
            Key::Return | Key::KP_Enter | Key::Right => {
                if self.current.is_none() && !self.sources.is_empty() {
                    let i = self.overview_select.unwrap_or(match self.hover {
                        Target::Source(i)
                        | Target::SourceMenu(i)
                        | Target::Pin(i)
                        | Target::Cancel(i) => i,
                        _ => 0,
                    });
                    if self.sources[i].scan.is_none() {
                        self.click(Target::Source(i), false);
                    }
                } else if matches!(selected, Target::Map(_) | Target::Row(_) | Target::Tray(_)) {
                    self.click(selected, ctrl);
                }
            }
            Key::o if ctrl => self.effects.push(Effect::Pick),
            Key::d => self.overview(),
            Key::c | Key::e if ctrl => {
                if let Some(c) = self
                    .candidate(selected)
                    .or_else(|| self.candidate(Target::Hub))
                    && !c.tree.node(c.id).read_only()
                {
                    self.effects.push(if key == Key::e {
                        Effect::Reveal(c.path)
                    } else {
                        Effect::Copy(c.path)
                    });
                }
            }
            Key::c => self.click(Target::Collector, false),
            Key::space => {
                if self.current.is_some() {
                    self.preview(selected);
                } else if let Some(i) = self.last {
                    self.show(i);
                }
            }
            Key::r | Key::F5 => {
                if let Some(i) = self.current {
                    let s = self.session().unwrap();
                    if shift || key == Key::F5 || s.id() == ROOT {
                        self.execute(Command::Rescan(i));
                    } else {
                        self.refresh_here();
                    }
                }
            }
            Key::i if ctrl => self.overlay = Some(Overlay::Details),
            Key::z if ctrl => {
                let (from, to) = if shift {
                    (&mut self.redo, &mut self.undo)
                } else {
                    (&mut self.undo, &mut self.redo)
                };
                if let Some((c, action)) = from.pop() {
                    let before = std::mem::replace(&mut self.collector, c);
                    let previous = self.batch_action;
                    // Undoing an item in a live batch must not also undo a
                    // more recent action choice. Only restore the stored
                    // choice when bringing an emptied batch back.
                    if before.items.is_empty() {
                        self.batch_action = action;
                    }
                    to.push((before, previous));
                    self.sync_collector(true);
                }
            }
            Key::Delete | Key::BackSpace if ctrl || key == Key::Delete => {
                if let Some(c) = self.candidate(selected) {
                    if let Some(i) = self.collector.index(&c.path) {
                        self.uncollect(i);
                    } else if selected.entry().is_some() {
                        self.collect(c.id);
                    }
                }
            }
            Key::BackSpace | Key::Left => self.up(),
            _ => {}
        }
    }
}
