mod icons;
mod model;
mod paint;
mod preferences;
pub use model::*;
pub use preferences::{Pref, Preferences, SHORTCUTS, Section};

use crate::{
    cleanup::{Action, Candidate, Collector, Failure, Removal},
    disk,
    map::{Slice, Tween},
    scan::{Id, Progress, ROOT, Tree},
};
use paint::Rect;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

pub const COUNTDOWN: Duration = Duration::from_secs(5);

pub struct App {
    pub settings: Settings,
    pub preferences: Option<Preferences>,
    pub colors: crate::theme::Colors,
    pub sources: Vec<Source>,
    pub current: Option<usize>,
    pub last: Option<usize>,
    pub pending: Option<PathBuf>,
    pub collector: Collector,
    pub batch_action: Option<Action>,
    pub tray_open: bool,
    pub tray_scroll: usize,
    pub deleting: Option<Deletion>,
    pub overlay: Option<Overlay>,
    overlay_first: usize,
    overlay_max: usize,
    pub geometry: Geometry,
    pub(crate) display_scale: f64,
    /// Independent of the monitor scale. GTK handles monitor changes itself.
    pub text_scale: f64,
    pub rounding: Option<f64>,
    icons: icons::Icons,
    pub zones: Vec<(Rect, Target)>,
    pub hover: Target,
    pub focus: Option<Target>,
    pub pointer: (f64, f64),
    pub drag: Option<Drag>,
    pub overview_scroll: usize,
    pub overview_select: Option<usize>,
    pub effects: Vec<Effect>,
    pub toast: Option<(String, Instant)>,
    pub hover_since: Instant,
    pub checked_hover: bool,
    pub visible_rows: usize,
    pub visible_sources: usize,
    pub visible_tray: usize,
    pub tray_rect: Rect,
    pub created: Instant,
    pub switching: Option<Instant>,
    pub tray_motion: Option<Instant>,
    pub show_reserved: bool,
    pub drop_active: bool,
    pub staging: Option<Arc<Progress>>,
    staged_paths: Vec<PathBuf>,
    detached: Vec<PathBuf>,
    undo: Vec<(Collector, Option<Action>)>,
    redo: Vec<(Collector, Option<Action>)>,
}

impl App {
    pub fn new(settings: Settings, disks: Vec<Disk>) -> Self {
        let mut sources: Vec<_> = disks.into_iter().map(Source::new).collect();
        for p in &settings.pins {
            if !sources.iter().any(|s| s.disk.path == *p) {
                sources.push(Source::new(Disk::folder(p.clone())));
            }
        }
        Self {
            geometry: Geometry::new(960., 720., settings.theme),
            display_scale: 1.,
            text_scale: 1.,
            rounding: None,
            icons: Default::default(),
            settings,
            preferences: None,
            colors: crate::theme::Colors::current(),
            sources,
            current: None,
            last: None,
            pending: None,
            collector: Collector::default(),
            batch_action: None,
            tray_open: false,
            tray_scroll: 0,
            deleting: None,
            overlay: None,
            overlay_first: 0,
            overlay_max: 0,
            zones: vec![],
            hover: Target::None,
            focus: None,
            pointer: (-10., -10.),
            drag: None,
            overview_scroll: 0,
            overview_select: None,
            effects: vec![],
            toast: None,
            hover_since: Instant::now(),
            checked_hover: false,
            visible_rows: 1,
            visible_sources: 1,
            visible_tray: 1,
            tray_rect: Rect::default(),
            created: Instant::now(),
            switching: None,
            tray_motion: None,
            show_reserved: false,
            drop_active: false,
            staging: None,
            staged_paths: vec![],
            detached: vec![],
            undo: vec![],
            redo: vec![],
        }
    }

    pub(crate) fn clear_icons(&self) {
        self.icons.clear();
    }

    pub fn corner(&self, max: f64) -> f64 {
        let fallback = if self.settings.theme == crate::map::Theme::Omarchy {
            0.
        } else {
            10.
        };
        self.rounding.unwrap_or(fallback).clamp(0., max) * self.text_scale
    }

    pub(crate) fn preview_css(&self) -> String {
        let p = paint::Palette::new(self.settings.theme, self.colors);
        let fg = p.fg.css();
        let bg = p.bg.css();
        let accent = p.accent.css();
        let pop = p.pop.css();
        let hover = p.pop.mix(p.fg, 0.09).css();
        let active = p.pop.mix(p.fg, 0.16).css();
        let border = p.bg.mix(p.fg, 0.25).css();
        let radius = self.corner(10.);
        let height = 32. * self.text_scale;
        let ink = p.selected_text.css();
        let selected = p.select.css();
        format!(
            r#"
            window.omadisk-preview, .omadisk-preview headerbar, .omadisk-preview textview,
            .omadisk-preview textview text {{
                color: {fg};
                background: {bg};
                caret-color: {accent};
            }}
            .omadisk-preview headerbar {{
                border-bottom: 1px solid {border};
                box-shadow: none;
            }}
            .omadisk-preview button {{
                background: {pop};
                color: {fg};
                border: 1px solid {border};
                border-radius: {radius}px;
                box-shadow: none;
                text-shadow: none;
                padding: 0 12px;
                min-height: {height}px;
            }}
            .omadisk-preview button.image-button {{ padding: 0 6px; }}
            .omadisk-preview button:hover {{ background: {hover}; }}
            .omadisk-preview button:active {{ background: {active}; }}
            .omadisk-preview button:focus-visible {{ outline-color: {accent}; }}
            .omadisk-preview text selection {{
                color: {ink};
                background: {selected};
            }}
        "#
        )
    }

    pub fn session(&self) -> Option<&Session> {
        self.sources.get(self.current?)?.result.as_ref()
    }
    pub fn session_mut(&mut self) -> Option<&mut Session> {
        self.sources.get_mut(self.current?)?.result.as_mut()
    }
    pub fn notice(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }
    pub fn save(&mut self) {
        self.effects.push(Effect::Save(self.settings.clone()));
    }

    fn reset(&mut self) {
        self.focus = None;
        self.hover = Target::None;
        self.drag = None;
        self.zones.clear();
        self.overlay = None;
        self.tray_open = false;
        self.tray_scroll = 0;
    }

    pub fn resize(&mut self, w: f64, h: f64) {
        let old_radius = self.geometry.radius;
        let revealing = self.switching.is_some();
        self.geometry = Geometry::at_scale(w, h, self.settings.theme, self.text_scale);
        let theme = self.settings.theme;
        let radius_changed = (self.geometry.radius - old_radius).abs() >= 0.75;
        let radius = self.geometry.radius * 2f64.powf(f64::from(self.settings.detail) / 50.);
        if let Some(s) = self.session_mut() {
            s.resize(theme, radius);
            if revealing
                && radius_changed
                && let Some((_, tween)) = &mut s.animation
            {
                *tween = Tween::reveal(&s.map);
            }
        }
    }

    /// Never show the old volume's tree for a new device mounted in its
    /// place. Keep source indices stable while a menu or gesture is open.
    pub fn disconnect(&mut self, mount: &Path) {
        let affected = self
            .collector
            .items
            .iter()
            .any(|c| c.path.starts_with(mount));
        let viewing = self
            .current
            .is_some_and(|i| self.sources[i].disk.path.starts_with(mount));
        if self.deleting.is_some() && (affected || viewing) {
            self.stop();
            if self.deleting.is_some() {
                // Keep the progress UI visible until an in-flight overwrite
                // finishes its file, then invalidate the old snapshot.
                self.detached.push(mount.to_owned());
                return;
            }
        }
        if viewing {
            self.overview();
        }
        for i in 0..self.sources.len() {
            if !self.sources[i].disk.path.starts_with(mount) {
                continue;
            }
            self.cancel(i);
            self.sources[i].error = Some("Disconnected".into());
            self.sources[i].result = None;
            self.sources[i].disk.space = None;
            if self.last == Some(i) {
                self.last = None;
            }
        }
        for history in [&mut self.undo, &mut self.redo] {
            history
                .retain(|(items, _)| !items.items.iter().any(|item| item.path.starts_with(mount)));
        }
        if affected {
            self.collector.items.retain(|c| !c.path.starts_with(mount));
            self.sync_collector(false);
            self.overlay = None;
            self.notice("Drive disconnected. Its items were removed from the Collector.");
        }
        if self.staged_paths.iter().any(|p| p.starts_with(mount))
            && let Some(job) = self.staging.take()
        {
            job.stop();
            self.staged_paths.clear();
        }
        self.cancel_drag();
        self.hover = Target::None;
        self.zones.clear();
    }

    pub fn request(&mut self, path: PathBuf) {
        self.request_mode(path, false);
    }
    fn request_mode(&mut self, path: PathBuf, admin: bool) {
        if self.deleting.is_some() || path.as_os_str().is_empty() {
            return;
        }
        let index = self
            .sources
            .iter()
            .position(|s| s.disk.path == path)
            .unwrap_or_else(|| {
                self.sources.push(Source::new(Disk::folder(path.clone())));
                self.sources.len() - 1
            });
        if self.sources[index].disk.volume
            && self.sources[index].error.as_deref() == Some("Disconnected")
        {
            self.notice("Reconnect this drive to scan it.");
            return;
        }
        self.pending = Some(path.clone());
        let source = &mut self.sources[index];
        if source.scan.is_some() {
            return;
        }
        let progress = Arc::new(Progress {
            look_for_clones: self.settings.check_clones
                && !self.settings.apparent
                && !source.disk.remote,
            ..Progress::default()
        });
        self.effects.push(if admin {
            Effect::InspectRestricted(path, progress.clone(), self.settings.apparent)
        } else {
            Effect::Scan(
                path,
                progress.clone(),
                self.settings.apparent || source.disk.remote,
            )
        });
        source.scan = Some(progress);
        source.error = None;
        if self.current.is_none() {
            self.overview_scroll = self
                .overview_scroll
                .min(index)
                .max((index + 1).saturating_sub(self.visible_sources));
        }
    }

    pub fn refresh_here(&mut self) {
        let Some(i) = self.current else { return };
        if self.deleting.is_some() || self.sources[i].scan.is_some() {
            return;
        }
        let Some(s) = self.session() else { return };
        let job = Arc::new(Progress {
            look_for_clones: self.settings.check_clones && !s.tree.apparent,
            ..Progress::default()
        });
        let path = self.sources[i].disk.path.clone();
        self.effects.push(Effect::Refresh(
            path.clone(),
            job.clone(),
            s.tree.clone(),
            s.id(),
        ));
        self.pending = Some(path);
        self.sources[i].scan = Some(job);
        self.sources[i].error = None;
    }

    pub fn cancel(&mut self, i: usize) {
        if let Some(s) = self.sources.get_mut(i)
            && let Some(p) = s.scan.take()
        {
            p.stop();
            if self.pending.as_ref() == Some(&s.disk.path) {
                self.pending = None;
            }
        }
    }

    pub fn scanned(&mut self, path: &Path, job: &Arc<Progress>, tree: Result<Arc<Tree>, String>) {
        let Some(i) = self.sources.iter().position(|s| {
            s.disk.path == path && s.scan.as_ref().is_some_and(|p| Arc::ptr_eq(p, job))
        }) else {
            return;
        };
        let requested = self.pending.as_deref() == Some(path);
        if requested {
            self.pending = None;
        }
        let slot = &mut self.sources[i];
        slot.scan = None;
        match tree {
            Err(e) => {
                slot.error = Some(e.clone());
                self.notice(format!("Could not scan {} — {e}", disk::title(path)));
            }
            Ok(t) => {
                if slot.disk.volume {
                    slot.disk.space = t.space;
                }
                let mut result = Session::new(t.clone(), self.settings.theme, self.geometry.radius);
                if let Some(old) = &slot.result {
                    let mut location = old.tree.path(old.id());
                    while location != t.path && location.starts_with(&t.path) {
                        if let Some(id) = t.find(&location)
                            && t.node(id).dir()
                        {
                            result.navigate(result.focus_for(id), true, false);
                            break;
                        }
                        location.pop();
                    }
                }
                slot.result = Some(result);
                if requested && self.deleting.is_none() {
                    self.show(i);
                } else if self.current == Some(i) {
                    // Old hover, gesture and menu IDs belong to the old arena.
                    self.reset();
                    self.sync_collector(false);
                }
            }
        }
    }

    pub fn show(&mut self, index: usize) {
        if self.deleting.is_some()
            || self
                .sources
                .get(index)
                .and_then(|s| s.result.as_ref())
                .is_none()
        {
            return;
        }
        let intro = self.current.is_none();
        if let Some(s) = self.session_mut() {
            s.cache.take();
        }
        self.reset();
        self.pending = None;
        self.last = Some(index);
        self.current = Some(index);
        self.overview_select = None;
        self.resize(self.geometry.width, self.geometry.height);
        self.sync_collector(false);
        if !self.settings.reduced {
            let now = Instant::now();
            if intro {
                self.switching = Some(now);
            }
            if let Some(s) = self.session_mut() {
                s.animation = Some((now, Tween::reveal(&s.map)));
            }
        }
    }

    pub fn overview(&mut self) {
        if self.deleting.is_some() {
            return;
        }
        if let Some(s) = self.session_mut() {
            s.cache.take();
        }
        self.reset();
        self.current = None;
        self.pending = None;
        self.switching = None;
    }

    pub fn go(&mut self, id: Id) {
        let animated = !self.settings.reduced;
        if let Some(s) = self.session_mut() {
            if !s.tree.node(id).dir() {
                return;
            }
            let f = s.focus_for(id);
            s.navigate(f, true, animated);
        }
        self.reset();
    }

    pub fn history(&mut self, dir: isize) {
        let animated = !self.settings.reduced;
        if let Some(s) = self.session_mut() {
            if dir < 0 && s.at == 0 {
                self.overview();
                return;
            }
            s.at = s.at.saturating_add_signed(dir).min(s.history.len() - 1);
            s.navigate(s.history[s.at], false, animated);
            self.reset();
        } else if dir > 0
            && let Some(i) = self.last
        {
            self.show(i);
        }
    }

    pub fn up(&mut self) {
        if let Some(s) = self.session() {
            if s.id() == ROOT {
                self.overview();
            } else {
                self.go(s.tree.node(s.id()).parent);
            }
        }
    }

    pub fn sync_collector(&mut self, animate: bool) {
        let drag = self
            .drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| d.target.entry());
        if let Some(s) = self.current.and_then(|i| self.sources[i].result.as_mut()) {
            s.adjust(&self.collector, drag, animate && !self.settings.reduced);
        }
        if self.collector.items.is_empty() {
            self.batch_action = None;
            self.tray_open = false;
        }
        self.tray_scroll = self
            .tray_scroll
            .min(self.collector.items.len().saturating_sub(1));
    }

    fn remember(&mut self, before: Collector) {
        self.redo.clear();
        self.undo.push((before, self.batch_action));
        if self.undo.len() > 32 {
            self.undo.remove(0);
        }
        self.sync_collector(true);
    }

    pub fn drop_on_collector(&self, x: f64, y: f64) -> bool {
        self.current.is_some()
            && self.overlay.is_none()
            && self.preferences.is_none()
            && self.deleting.is_none()
            && self.tray_rect.has(x, y)
    }

    pub fn drop_paths(&mut self, paths: Vec<PathBuf>, x: f64, y: f64) {
        self.drop_active = false;
        if paths.is_empty() || self.deleting.is_some() || self.overlay.is_some() {
            return;
        }
        if self.drop_on_collector(x, y) {
            if self.staging.is_some() {
                self.notice("Wait for the current selection or press Esc to cancel.");
                return;
            }
            if paths.iter().any(|p| {
                self.sources
                    .iter()
                    .any(|s| s.result.as_ref().is_some_and(|r| r.tree.path == *p))
            }) {
                self.notice("A scanned root is protected. Collect an item inside it.");
                return;
            }
            let job = Arc::new(Progress::default());
            self.staged_paths = paths.clone();
            self.effects
                .push(Effect::Stage(paths, job.clone(), self.settings.apparent));
            self.staging = Some(job);
        } else {
            self.close_preferences();
            self.overview();
            for path in paths {
                self.request(path);
            }
        }
    }

    pub fn staged(&mut self, job: &Arc<Progress>, result: Result<Collector, Failure>) {
        if !self.staging.as_ref().is_some_and(|p| Arc::ptr_eq(p, job)) {
            return;
        }
        self.staging = None;
        self.staged_paths.clear();
        match result {
            Ok(staged) => {
                let before = self.collector.clone();
                let mut changed = false;
                for item in staged.items {
                    changed |= self.collector.add(item.tree, item.id).is_ok();
                }
                if changed {
                    self.remember(before);
                    self.tray_scroll = 0;
                    self.tray_open = self.current.is_some();
                } else {
                    self.notice("Already in the Collector.");
                }
            }
            Err(e) => self.effects.push(Effect::Failure(
                "Nothing added to the Collector".into(),
                format!("{}\n\n{}", disk::display_name(e.path.as_os_str()), e.error),
            )),
        }
    }

    pub fn collect(&mut self, id: Id) {
        if self.deleting.is_some() {
            return;
        }
        let Some(tree) = self.session().map(|s| s.tree.clone()) else {
            return;
        };
        let before = self.collector.clone();
        match self.collector.add(tree, id) {
            Ok(()) => {
                self.remember(before);
                self.tray_scroll = 0;
            }
            Err(e) => {
                self.notice(e);
                self.sync_collector(true);
            }
        }
    }

    pub fn uncollect(&mut self, i: usize) {
        if self.deleting.is_some() || i >= self.collector.items.len() {
            return;
        }
        let before = self.collector.clone();
        self.collector.items.remove(i);
        self.remember(before);
    }

    pub fn toggle_tray(&mut self) {
        if !self.collector.items.is_empty() {
            self.tray_open = !self.tray_open;
            self.tray_motion = (!self.settings.reduced).then(Instant::now);
        }
    }

    pub fn action(&self) -> Action {
        self.batch_action.unwrap_or(self.settings.default_action)
    }

    pub fn start_delete(&mut self) {
        if self.staging.is_some() {
            self.notice("Wait for the dropped files to be checked.");
            return;
        }
        if self.collector.items.is_empty() || self.deleting.is_some() {
            return;
        }
        self.reset();
        self.toast = None;
        if self.action() == Action::Secure {
            self.overlay = Some(Overlay::SecureWarning);
        } else {
            self.begin_countdown();
        }
    }

    fn begin_countdown(&mut self) {
        if self.collector.items.is_empty() || self.deleting.is_some() {
            return;
        }
        self.reset();
        self.deleting = Some(Deletion::Countdown(Instant::now()));
    }

    pub fn stop(&mut self) {
        match &self.deleting {
            Some(Deletion::Countdown(_)) => {
                self.deleting = None;
                self.notice("Canceled. No files were removed.");
            }
            Some(Deletion::Running(p)) => p.stopped.store(true, Relaxed),
            None => {}
        }
    }

    pub fn deleted(&mut self, result: Result<(), Failure>) {
        let Some(Deletion::Running(p)) = self.deleting.take() else {
            return;
        };
        let n = p.removed.load(Relaxed);
        let affected: Vec<_> = self
            .collector
            .items
            .iter()
            .map(|i| i.path.clone())
            .collect();
        for mount in std::mem::take(&mut self.detached) {
            self.disconnect(&mount);
        }
        match result {
            Ok(()) => {
                let count = format!(
                    "{} {}",
                    disk::number(n),
                    if n == 1 { "item" } else { "items" }
                );
                self.notice(match p.action {
                    Action::Delete => format!("Deleted {count}"),
                    Action::Trash => format!("Moved {count} to Trash. Empty Trash to free space."),
                    Action::Secure => format!(
                        "Deleted {count} · {} overwritten",
                        disk::size(p.bytes_written.load(Relaxed))
                    ),
                });
            }
            Err(f)
                if f.error.kind() == std::io::ErrorKind::Interrupted
                    && n == 0
                    && !p.modifying.load(Relaxed) =>
            {
                self.notice("Canceled. No files were removed.");
                return;
            }
            Err(f) => {
                let message = if p.modifying.load(Relaxed) {
                    "Overwrite interrupted. File data may have changed.".into()
                } else if p.action == Action::Trash {
                    format!("Stopped after moving {} items to Trash", disk::number(n))
                } else if n == 0 {
                    "Stopped before deleting any files".into()
                } else {
                    format!("Stopped after removing {} entries", disk::number(n))
                };
                self.effects.push(Effect::Failure(
                    message,
                    format!(
                        "{}\n\n{}\n\nReview the refreshed scan before trying again.",
                        disk::display_name(f.path.as_os_str()),
                        f.error
                    ),
                ));
            }
        }
        self.collector.items.clear();
        self.undo.clear();
        self.redo.clear();
        self.sync_collector(false);
        for (i, s) in self.sources.iter_mut().enumerate() {
            if self.current != Some(i)
                && s.result.as_ref().is_some_and(|r| {
                    affected
                        .iter()
                        .any(|p| p.starts_with(&r.tree.path) || r.tree.path.starts_with(p))
                })
            {
                s.result = None;
            }
        }
        if let Some(i) = self.current {
            self.cancel(i);
            self.request(self.sources[i].disk.path.clone());
        }
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        if let Some(Deletion::Countdown(start)) = self.deleting
            && now.duration_since(start) >= COUNTDOWN
        {
            let removal = Arc::new(Removal {
                action: self.action(),
                ..Default::default()
            });
            self.effects
                .push(Effect::Delete(self.collector.clone(), removal.clone()));
            self.deleting = Some(Deletion::Running(removal));
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, t)| now.duration_since(*t).as_secs_f64() >= 4.)
        {
            self.toast = None;
        }
        if self
            .switching
            .is_some_and(|t| now.duration_since(t).as_secs_f64() > 0.32)
        {
            self.switching = None;
        }
        if self
            .tray_motion
            .is_some_and(|t| now.duration_since(t).as_secs_f64() > 0.19)
        {
            self.tray_motion = None;
        }
        if let Some(s) = self.session_mut()
            && s.animation
                .as_ref()
                .is_some_and(|(t, tween)| now.duration_since(*t).as_secs_f64() >= tween.duration)
        {
            s.animation = None;
        }
        if let Some(p) = &mut self.preferences
            && p.switch
                .is_some_and(|(_, start, _)| now.duration_since(start).as_secs_f64() > 0.17)
        {
            p.switch = None;
        }
        if !self.checked_hover && now.duration_since(self.hover_since) > Duration::from_millis(350)
        {
            self.checked_hover = true;
            if let Some(id) = self.hover.entry()
                && let Some(s) = self.session()
                && !s.tree.node(id).read_only()
            {
                self.effects
                    .push(Effect::Check(s.tree.path(id), s.tree.clone(), id));
            }
        }
        self.active()
    }

    pub fn active(&self) -> bool {
        self.preferences
            .as_ref()
            .is_some_and(|p| p.switch.is_some())
            || self.deleting.is_some()
            || self.staging.is_some()
            || self.toast.is_some()
            || self.switching.is_some()
            || self.tray_motion.is_some()
            || (!self.checked_hover && self.hover.entry().is_some())
            || self.session().is_some_and(|s| s.animation.is_some())
            || self.sources.iter().any(|s| s.scan.is_some())
    }

    fn candidate(&self, t: Target) -> Option<Candidate> {
        match t {
            Target::Tray(i) | Target::Uncollect(i) => self.collector.items.get(i).cloned(),
            _ => {
                let s = self.session()?;
                let id = if t == Target::Hub { s.id() } else { t.entry()? };
                Some(Candidate {
                    tree: s.tree.clone(),
                    id,
                    path: s.tree.path(id),
                })
            }
        }
    }

    pub fn selected(&self) -> Target {
        if self.overlay.is_some() {
            return self.hover;
        }
        if let Some(p) = &self.preferences {
            return p.focused.map(Target::Pref).unwrap_or(self.hover);
        }
        if let Some(t) = self.focus {
            return t;
        }
        if self.current.is_none()
            && let Some(i) = self.overview_select
            && let Some(source) = self.sources.get(i)
        {
            return if source.scan.is_some() {
                Target::Cancel(i)
            } else {
                Target::Source(i)
            };
        }
        if let Some(s) = self.session()
            && let Some(i) = s.selection
            && let Some(key) = s.rows(s.id()).get(i)
        {
            return Target::Row(key);
        }
        self.hover
    }

    pub fn target(&self, x: f64, y: f64) -> Target {
        for (rect, hit) in self.zones.iter().rev() {
            if rect.has(x, y) {
                return *hit;
            }
        }
        if self.overlay.is_some() {
            return Target::Dismiss;
        }
        if self.preferences.is_some() {
            return Target::None;
        }
        let g = self.geometry;
        if let Some(s) = self.session() {
            let (a, b) = ((x - g.cx) / g.radius, (y - g.cy) / g.radius);
            if a.hypot(b) < s.map.center {
                return Target::Hub;
            }
            if let Some(key) = s.map.hit(a, b) {
                return Target::Map(key);
            }
        }
        Target::None
    }

    pub fn hint(&self, t: Target) -> Option<String> {
        let label = match t {
            Target::Ancestors(_) => "Show parent folders",
            Target::Crumb(id) => {
                return Some(disk::display_name(
                    self.session()?.tree.path(id).as_os_str(),
                ));
            }
            Target::Overview => "Disks and folders   D",
            Target::Folder => "Scan a folder   Ctrl O",
            Target::Refresh => "Rescan the whole disk or source folder   F5",
            Target::Back => "Go back   Alt ←",
            Target::Forward => "Go forward   Alt →",
            Target::Settings => "Settings   Ctrl ,",
            Target::Pref(Pref::Page(page)) => page.title(),
            Target::Pref(Pref::Search) => "Search settings   Ctrl F",
            Target::Pref(Pref::Sidebar) => "Show or hide the sidebar",
            Target::Pref(Pref::Detail) => "Adjust how many small objects get their own slices",
            Target::Pref(Pref::Follow) => "Update the interface when the Omarchy theme changes",
            Target::Pref(Pref::ThemedMap) => "Use colors from the current theme for the sunburst",
            Target::Pref(Pref::DefaultAction) => "Choose the default action for the Collector",
            Target::Pref(Pref::Back) => "Return to OmaDisk   Esc",
            Target::Help => "Keyboard shortcuts   F1",
            Target::ShowIssues => "Show unreadable files and skipped mounts",
            Target::Details => "Scan details   Ctrl I",
            Target::Hub => "Go to the enclosing folder",
            Target::Places => "Common folders and Trash",
            Target::Network => "Browse the network or scan a mounted cloud drive",
            Target::Pin(i) => {
                if self.settings.pins.contains(&self.sources.get(i)?.disk.path) {
                    "Unpin folder"
                } else {
                    "Pin folder"
                }
            }
            Target::Cancel(_) => "Cancel scan",
            Target::SourceMenu(_) => "Scan options",
            Target::Source(i) if self.geometry.narrow() => {
                let disk = &self.sources.get(i)?.disk;
                let path = disk::display_name(disk.path.as_os_str());
                return Some(if let Some(space) = disk.space {
                    format!("{path}\n{}  ·  {}", disk::size(space.total), disk.kind)
                } else {
                    path
                });
            }
            Target::Collector if !self.collector.items.is_empty() => "Review the Collector   C",
            Target::ActionMenu => "Choose the action for this batch   F10",
            Target::Delete => match self.action() {
                Action::Delete => {
                    "Permanently delete collected items after a five-second countdown"
                }
                Action::Secure => "Review the limits of secure deletion before overwriting",
                Action::Trash => "Move to Trash. Empty it separately to reclaim space.",
            },
            Target::Stop => "Stop   Esc",
            Target::Uncollect(_) => "Remove from Collector",
            Target::Tray(_) | Target::Row(Slice::Entry(_)) => {
                let c = self.candidate(t)?;
                let mut detail = disk::display_name(c.path.as_os_str());
                let n = c.tree.node(c.id);
                if n.read_only() {
                    detail.push_str("\nAdministrator scan · metadata only");
                } else if let Some(owner) = c.tree.clone_owner(c.id) {
                    detail.push_str("\nFull clone · counted under ");
                    detail.push_str(&disk::display_name(c.tree.path(owner).as_os_str()));
                } else if n.hard_linked() {
                    detail.push_str("\nHard link · removing this name may free no space.");
                } else if n.kind == crate::scan::Kind::Symlink {
                    detail.push_str("\nSymbolic link · target excluded");
                }
                return Some(detail);
            }
            _ => return None,
        };
        Some(label.into())
    }

    pub fn preview(&mut self, t: Target) {
        if let Some(c) = self.candidate(t) {
            self.effects.push(Effect::Preview(c));
        }
    }
}
mod input;
mod render;
