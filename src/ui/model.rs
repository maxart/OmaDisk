use super::paint::Rect;
use crate::{
    cleanup::{Action, Candidate, Collector, Removal},
    disk::{self, Mount, Space},
    map::{Cuts, Focus, Map, Slice, Theme, Tween},
    scan::{Id, Progress, ROOT, Tree},
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub default_action: Action,
    pub pins: Vec<PathBuf>,
    pub theme: Theme,
    pub builtin: Theme,
    pub detail: i8,
    pub apparent: bool,
    pub check_clones: bool,
    pub themed_map: bool,
    pub reduced: bool,
}

impl Settings {
    pub fn path() -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| disk::home().join(".config"))
            .join("omadisk/settings.json")
    }

    pub fn load(path: &Path) -> Self {
        let Some(v) = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        else {
            return Self::default();
        };
        let pins = v["pins"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(PathBuf::from))
            .filter(|p| p.is_absolute())
            .collect();
        let theme = match v["theme"].as_str() {
            Some("orchid") => Theme::Orchid,
            Some("omarchy") => Theme::Omarchy,
            _ => Theme::Graphite,
        };
        Self {
            pins,
            default_action: Action::ALL
                .into_iter()
                .find(|a| v["default_action"] == a.key())
                .unwrap_or_default(),
            theme,
            builtin: if theme == Theme::Orchid
                || (theme == Theme::Omarchy && v["builtin"] == "orchid")
            {
                Theme::Orchid
            } else {
                Theme::Graphite
            },
            detail: v["detail"].as_i64().unwrap_or_default().clamp(-50, 50) as i8,
            apparent: v["apparent"] == true,
            check_clones: v["check_clones"] == true,
            themed_map: v["themed_map"] == true,
            reduced: v["reduced"] == true,
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let v = serde_json::json!({
            "theme":format!("{:?}",self.theme).to_lowercase(),
            "builtin":if self.builtin==Theme::Orchid {"orchid"} else {"graphite"},
            "detail":self.detail,
            "check_clones":self.check_clones,
            "pins":self.pins.iter().filter_map(|p| p.to_str()).collect::<Vec<_>>(),
            "themed_map":self.themed_map,
            "default_action":self.default_action.key(),
            "apparent":self.apparent,"reduced":self.reduced
        });
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| {
            serde_json::to_writer_pretty(&mut f, &v)?;
            f.flush()?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub path: PathBuf,
    pub label: String,
    pub space: Option<Space>,
    pub kind: String,
    pub remote: bool,
    pub volume: bool,
}

impl Disk {
    pub fn folder(path: PathBuf) -> Self {
        let label = if path == disk::home() {
            "Home".into()
        } else {
            disk::title(&path)
        };
        Self {
            path,
            label,
            space: None,
            kind: String::new(),
            remote: false,
            volume: false,
        }
    }

    /// Build the initial list without contacting a GVfs daemon. Discovering
    /// individual network shares can block and is done by the refresh worker.
    pub fn initial() -> Vec<Self> {
        Self::discover_volumes(false)
    }

    pub fn discover() -> Vec<Self> {
        Self::discover_volumes(true)
    }

    fn discover_volumes(with_gvfs: bool) -> Vec<Self> {
        let mounts = Mount::all();
        let system = mounts.iter().find(|m| m.path == Path::new("/"));
        let mut seen = HashSet::new();
        let mut out = vec![];
        for m in &mounts {
            if !m.is_volume() || !seen.insert(m.path.clone()) {
                continue;
            }
            if m.path != Path::new("/") && system.is_some_and(|s| s.same_pool(m)) {
                continue;
            }
            if mounts
                .iter()
                .any(|other| other.id != m.id && other.in_place(m))
            {
                continue;
            }
            let label = if m.path == Path::new("/boot") {
                "Boot".to_owned()
            } else {
                disk::title(&m.path)
            };
            let kind = if m.remote() {
                format!("{} network disk", m.kind)
            } else if m.source.starts_with("/dev/mapper/") {
                format!("{} local disk", m.kind.to_uppercase())
            } else {
                format!("{} volume", m.kind.to_uppercase())
            };
            let space = if m.remote() {
                None
            } else {
                Space::read(&m.path)
            };
            let kind = if m.read_only {
                format!("{kind} · read-only")
            } else {
                kind
            };
            out.push(Self {
                path: m.path.clone(),
                label,
                kind,
                space,
                remote: m.remote(),
                volume: true,
            });
        }
        // GVfs exposes multiple network and cloud locations under one
        // FUSE mount. Show each location separately, without querying the
        // capacity of a remote account on the UI thread.
        for root in mounts
            .iter()
            .filter(|m| with_gvfs && m.kind == "fuse.gvfsd-fuse")
        {
            if let Ok(entries) = std::fs::read_dir(&root.path) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !seen.insert(path.clone()) {
                        continue;
                    }
                    let name = disk::title(&path);
                    let (protocol, details) = name.split_once(':').unwrap_or(("gvfs", &name));
                    let label = details
                        .split(',')
                        .find_map(|s| s.strip_prefix("host="))
                        .unwrap_or(protocol);
                    out.push(Self {
                        label: label.to_owned(),
                        path,
                        kind: format!("{protocol} network disk"),
                        space: None,
                        remote: true,
                        volume: true,
                    });
                }
            }
        }
        if out.is_empty() {
            out.push(Self::folder("/".into()));
        }
        let home = disk::home();
        if !out.iter().any(|d| d.path == home) {
            out.push(Self::folder(home));
        }
        out
    }
}

#[derive(Debug)]
pub struct Source {
    pub disk: Disk,
    pub scan: Option<Arc<Progress>>,
    pub result: Option<Session>,
    pub error: Option<String>,
}

impl Source {
    pub fn new(disk: Disk) -> Self {
        Self {
            disk,
            scan: None,
            result: None,
            error: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Geometry {
    pub width: f64,
    pub height: f64,
    pub panel: Rect,
    pub tray: Rect,
    pub cx: f64,
    pub cy: f64,
    pub radius: f64,
    pub scale: f64,
    pub stacked: bool,
}

/// Width and height are GTK logical pixels. Only the desktop's text-size
/// preference changes control metrics. Device density belongs to the renderer.
impl Geometry {
    pub const TOOLBAR: f64 = 52.;
    pub const MIN_WIDTH: f64 = 384.;
    pub const MIN_HEIGHT: f64 = 324.;

    pub fn narrow(self) -> bool {
        self.width < 600. * self.scale
    }

    pub fn new(w: f64, h: f64, theme: Theme) -> Self {
        Self::at_scale(w, h, theme, 1.)
    }

    pub fn at_scale(w: f64, h: f64, theme: Theme, scale: f64) -> Self {
        let orchid = theme == Theme::Orchid;
        let narrow = w < 600. * scale;
        let stacked = narrow && h >= (544. * scale).max(w * 1.15);
        let side = if narrow {
            (w * 0.47).clamp(202. * scale, 244. * scale)
        } else {
            (w * if orchid { 0.355 } else { 0.325 }).clamp(244. * scale, 372. * scale)
        };
        let top = Self::TOOLBAR * scale;
        let pad = if !orchid {
            0.
        } else if narrow {
            6. * scale
        } else {
            14. * scale
        };
        // A narrow tile uses one full-width Collector below the map and list.
        // When tall enough, place the list under the chart as well.
        let panel_end = h - if narrow { 78. * scale } else { pad };
        let panel = if stacked {
            let y = (h * 0.50).min(panel_end - 212. * scale).min(top + w);
            Rect(pad, y, w - 2. * pad, panel_end - y)
        } else {
            Rect(
                w - side - pad,
                top + pad,
                side,
                (panel_end - top - pad).max(1.),
            )
        };
        let avail = if stacked { w } else { panel.0 };
        let tray_space = if narrow { w } else { avail };
        let tray_w = (tray_space - 32. * scale).min(572. * scale).max(1.);
        let tray = Rect(
            (tray_space - tray_w) * 0.5,
            h - 68. * scale,
            tray_w,
            52. * scale,
        );
        let cx = avail / 2.;
        let map_end = if stacked { panel.1 } else { tray.1 };
        let cy = (top + map_end) / 2.;
        let radius = if orchid {
            (avail * 0.453).min((map_end - top) * 0.48)
        } else {
            (avail * 0.418).min((map_end - top) * 0.475)
        }
        .max(20.);
        Self {
            width: w,
            height: h,
            panel,
            tray,
            cx,
            cy,
            radius,
            scale,
            stacked,
        }
    }
}

#[derive(Debug)]
pub struct Session {
    pub tree: Arc<Tree>,
    pub map: Map,
    pub animation: Option<(Instant, Tween)>,
    pub history: Vec<Focus>,
    pub at: usize,
    pub expanded: bool,
    pub scroll: usize,
    pub selection: Option<usize>,
    pub missing: HashSet<Id>,
    pub marked: Vec<(Id, usize)>,
    pub(super) cache: std::cell::RefCell<Option<super::render::CachedChart>>,
    radius: f64,
}

impl Session {
    pub fn new(tree: Arc<Tree>, theme: Theme, radius: f64) -> Self {
        let map = Map::new(&tree, Focus::default(), Cuts::default(), theme, radius);
        Self {
            tree,
            map,
            animation: None,
            history: vec![Focus::default()],
            at: 0,
            expanded: false,
            scroll: 0,
            selection: None,
            missing: HashSet::new(),
            marked: vec![],
            cache: Default::default(),
            radius,
        }
    }

    pub fn id(&self) -> Id {
        self.map.focus.id
    }

    pub fn navigate(&mut self, focus: Focus, record: bool, animate: bool) {
        if focus.id == self.id() {
            return;
        }
        if record {
            self.history.truncate(self.at + 1);
            self.history.push(focus);
            self.at += 1;
        }
        self.expanded = false;
        self.scroll = 0;
        self.selection = None;
        self.refresh(focus, self.map.cuts.clone(), animate);
    }

    pub fn focus_for(&self, id: Id) -> Focus {
        if id == ROOT {
            return Focus::default();
        }
        if self.map.theme == Theme::Orchid {
            return Focus {
                id,
                start: -0.25,
                ..Focus::default()
            };
        }
        if let Some(p) = self.map.get(Slice::Entry(id)).and_then(|p| p.focus()) {
            return p;
        }
        if let Some(&existing) = self.history.iter().rev().find(|f| f.id == id) {
            return existing;
        }
        let hue = self.map.focus.hue + self.map.focus.spread * 0.45;
        Focus {
            id,
            start: self.map.focus.start,
            hue: hue - 0.08,
            spread: 0.16,
            color: Some(crate::map::color(&self.tree, id, hue, 0, self.map.theme)),
        }
    }

    pub fn refresh(&mut self, focus: Focus, cuts: Cuts, animate: bool) {
        let map = Map::new(&self.tree, focus, cuts, self.map.theme, self.radius);
        self.animation = animate.then(|| (Instant::now(), Tween::between(&self.map, &map)));
        self.cache.take();
        self.map = map;
    }

    pub fn resize(&mut self, theme: Theme, radius: f64) {
        if (self.radius - radius).abs() < 0.75 && self.map.theme == theme {
            return;
        }
        self.radius = radius;
        self.cache.take();
        if self.map.theme != theme {
            self.animation = None;
            for f in &mut self.history {
                if f.id != ROOT {
                    *f = Focus {
                        id: f.id,
                        start: if theme == Theme::Orchid { -0.25 } else { 0. },
                        ..Focus::default()
                    };
                }
            }
            self.map.focus = self.history[self.at];
        }
        self.map.theme = theme;
        self.map = Map::new(
            &self.tree,
            self.map.focus,
            self.map.cuts.clone(),
            theme,
            radius,
        );
    }

    pub fn adjust(&mut self, collector: &Collector, drag: Option<Id>, animate: bool) {
        self.marked.clear();
        let mut cuts = Cuts::default();
        for (idx, item) in collector.items.iter().enumerate() {
            let target = if Arc::ptr_eq(&self.tree, &item.tree) {
                Some(item.id)
            } else {
                self.tree.find(&item.path)
            };
            if let Some(id) = target {
                self.marked.push((id, idx));
                if self.map.theme != Theme::Orchid {
                    cuts.add(&self.tree, id);
                }
            }
        }
        if let Some(id) = drag
            && self.map.theme != Theme::Orchid
            && !self.marked.iter().any(|(i, _)| self.tree.under(id, *i))
        {
            cuts.add(&self.tree, id);
        }
        self.refresh(self.map.focus, cuts, animate);
    }

    pub fn marked(&self, id: Id) -> Option<usize> {
        self.marked
            .iter()
            .find_map(|&(i, idx)| self.tree.under(id, i).then_some(idx))
    }

    // When every child is below the chart threshold the sidebar still shows
    // the six largest. Subtract them once, in constant time, from the tail.
    pub fn smaller_bytes(&self, parent: Id) -> u64 {
        let Some(tail) = self.map.tails.get(&parent) else {
            return 0;
        };
        let children = self.tree.children(parent);
        let end = self.rows(parent).limit;
        let mut remain = tail.bytes;
        for &i in &children[tail.start..end] {
            remain = remain.saturating_sub(self.map.cuts.bytes(&self.tree, i));
        }
        remain
    }

    pub fn rows(&self, parent: Id) -> Rows<'_> {
        let children = self.tree.children(parent);
        let tail = self.map.tails.get(&parent);
        let limit = if parent == self.id() && self.expanded {
            children.len()
        } else {
            tail.map_or(children.len(), |t| t.start.max(6).min(children.len()))
        };
        Rows {
            parent,
            children,
            limit,
            hidden: parent == ROOT && self.tree.hidden() > 0,
        }
    }
}

pub struct Rows<'a> {
    parent: Id,
    children: &'a [Id],
    pub(super) limit: usize,
    hidden: bool,
}

impl Rows<'_> {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn len(&self) -> usize {
        self.limit + usize::from(self.children.len() > self.limit) + usize::from(self.hidden)
    }
    pub fn get(&self, i: usize) -> Option<Slice> {
        if i < self.limit {
            Some(Slice::Entry(self.children[i]))
        } else if i == self.limit && self.children.len() > self.limit {
            Some(Slice::Small(self.parent))
        } else if i < self.len() {
            Some(Slice::Hidden)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Target {
    #[default]
    None,
    Back,
    Forward,
    Overview,
    Crumb(Id),
    Ancestors(Id),
    Hub,
    Refresh,
    Settings,
    Pref(super::Pref),
    Help,
    Folder,
    Places,
    Network,
    Source(usize),
    SourceMenu(usize),
    Pin(usize),
    Cancel(usize),
    Map(Slice),
    Row(Slice),
    Collector,
    Tray(usize),
    Uncollect(usize),
    Delete,
    ActionMenu,
    ConfirmSecure,
    Stop,
    Menu(usize),
    Backdrop,
    Dismiss,
    Details,
    ShowIssues,
}

// Keep an arrow-key selection visible across window and text-size changes.
pub(super) fn list_start(len: usize, rows: usize, first: usize, selection: Option<usize>) -> usize {
    let start = if let Some(i) = selection {
        first.min(i).max((i + 1).saturating_sub(rows))
    } else {
        first
    };
    start.min(len.saturating_sub(rows))
}

impl Target {
    /// A row and its primary button can invoke one action. Focus the button,
    /// keeping the extra row-sized click target out of the tab order.
    pub(super) fn control_rect(self, zones: &[(Rect, Self)]) -> Option<Rect> {
        let mut matches = zones.iter().filter(|(_, t)| *t == self);
        if matches!(self, Self::Collector | Self::Folder) {
            matches.next()
        } else {
            matches.next_back()
        }
        .map(|(r, _)| *r)
    }

    pub fn entry(self) -> Option<Id> {
        match self {
            Self::Row(Slice::Entry(i)) | Self::Map(Slice::Entry(i)) => Some(i),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Drag {
    pub target: Target,
    pub start: (f64, f64),
    pub active: bool,
}

#[derive(Clone, Debug)]
pub enum Command {
    Collect(Id),
    Uncollect(usize),
    Clear,
    ChooseDefault,
    DefaultAction(Action),
    BatchAction(Action),
    OpenTrash,
    OpenNetwork,
    CloudInfo,
    Copy(PathBuf),
    Reveal(PathBuf),
    Open(PathBuf),
    Terminal(PathBuf),
    Preview(Candidate),
    Rescan(usize),
    InspectRestricted(PathBuf),
    Scan(PathBuf),
    Forget(usize),
    Pin(usize),
    RemoveSource(usize),
    Theme(Theme),
    ThemedMap,
    Apparent,
    Reduced,
    Help,
    Details,
    GoTo(Id),
    Choose,
    Snapshots,
    Inspector,
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub x: f64,
    pub y: f64,
    pub anchor: Option<Target>,
    pub choices: Vec<(String, Command)>,
    pub selected: Option<usize>,
}

#[derive(Clone, Debug)]
pub enum Overlay {
    SecureWarning,
    SecureInfo,
    Menu(Menu),
    Help,
    Details,
    Cloud,
    Hidden,
}

#[derive(Debug)]
pub enum Effect {
    Scan(PathBuf, Arc<Progress>, bool),
    InspectRestricted(PathBuf, Arc<Progress>, bool),
    Refresh(PathBuf, Arc<Progress>, Arc<Tree>, Id),
    Stage(Vec<PathBuf>, Arc<Progress>, bool),
    Report(Option<Arc<Tree>>),
    Failure(String, String),
    Delete(Collector, Arc<Removal>),
    Preview(Candidate),
    Reveal(PathBuf),
    Open(PathBuf),
    Terminal(PathBuf),
    Copy(PathBuf),
    Pick,
    OpenTrash,
    OpenNetwork,
    Check(PathBuf, Arc<Tree>, Id),
    Save(Settings),
    Close,
    Inspector,
}

#[derive(Debug)]
pub enum Deletion {
    Countdown(Instant),
    Running(Arc<Removal>),
}
