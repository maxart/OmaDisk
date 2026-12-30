//! Settings are a separate view. The scan, history and Collector stay alive
//! while the user browses, searches or changes a preference.
use super::*;
use crate::map::Theme;
use gtk::gdk::Key;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    Scanning,
    Cleanup,
    Locations,
    Shortcuts,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Scanning,
        Self::Cleanup,
        Self::Locations,
        Self::Shortcuts,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Scanning => "Scanning",
            Self::Cleanup => "Cleanup",
            Self::Locations => "Locations",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pref {
    Sidebar,
    Search,
    Clear,
    Back,
    Page(Section),
    Palette,
    Follow,
    ThemedMap,
    Reduced,
    Detail,
    Reset,
    Logical,
    Clones,
    Admin,
    DefaultAction,
    Snapshots,
    Inspector,
    Pick,
    Details,
    Coverage,
    Trash,
    ScanTrash,
    SecureInfo,
    Star(usize),
}

#[derive(Debug, Default)]
pub struct Preferences {
    pub page: Section,
    pub collapsed: bool,
    pub search: Option<String>,
    pub scroll: f64,
    pub(super) max_scroll: Cell<f64>,
    pub(super) slider: Cell<Rect>,
    pub(super) focused: Option<Pref>,
    pub switch: Option<(Pref, Instant, bool)>,
}
impl Preferences {
    fn top(&mut self) {
        self.scroll = 0.;
        self.focused = None;
    }
}

impl App {
    pub fn open_preferences(&mut self) {
        if self.deleting.is_some() {
            return;
        }
        self.cancel_drag();
        self.toast = None;
        self.overlay = None;
        self.hover = Target::None;
        self.zones.clear();
        self.focus = None;
        self.preferences = Some(Preferences::default());
    }

    pub fn close_preferences(&mut self) {
        if self.preferences.is_none() {
            return;
        }
        self.cancel_drag();
        self.preferences = None;
        self.overlay = None;
        self.drag = None;
        self.hover = Target::None;
        self.zones.clear();
        self.resize(self.geometry.width, self.geometry.height);
    }

    pub(super) fn slide_detail(&mut self, x: f64) {
        if let Some(p) = &self.preferences {
            let r = p.slider.get();
            if r.2 > 0. {
                self.settings.detail = (((x - r.0) / r.2).clamp(0., 1.) * 100. - 50.).round() as i8;
            }
        }
    }

    pub(super) fn preference_click(&mut self, item: Pref) {
        use Pref::*;
        let Some(view) = &mut self.preferences else {
            return;
        };
        view.focused = None;
        let mut switched = None;
        match item {
            Sidebar => view.collapsed = !view.collapsed,
            Page(page) => {
                view.page = page;
                view.search = None;
                view.top();
            }
            Search => {
                view.search.get_or_insert_with(String::new);
                view.top();
            }
            Clear => {
                view.search = None;
                view.top();
            }
            Back => {
                self.close_preferences();
                return;
            }
            Palette => self.menu(
                Some(Target::Pref(Palette)),
                vec![
                    ("Graphite".into(), Command::Theme(Theme::Graphite)),
                    ("Orchid".into(), Command::Theme(Theme::Orchid)),
                ],
            ),
            Follow => {
                let on = self.settings.theme != Theme::Omarchy;
                if on {
                    self.settings.builtin = self.settings.theme;
                }
                self.execute(Command::Theme(if on {
                    Theme::Omarchy
                } else {
                    self.settings.builtin
                }));
                switched = Some(on);
            }
            ThemedMap => {
                self.execute(Command::ThemedMap);
                switched = Some(self.settings.themed_map);
            }
            Reduced => {
                self.execute(Command::Reduced);
                switched = Some(self.settings.reduced);
            }
            Logical => {
                self.execute(Command::Apparent);
                switched = Some(self.settings.apparent);
            }
            Clones => {
                self.settings.check_clones = !self.settings.check_clones;
                self.save();
                switched = Some(self.settings.check_clones);
            }
            Detail => {}
            Reset => match view.page {
                Section::Appearance => {
                    self.settings.reduced = false;
                    self.settings.themed_map = false;
                    self.settings.detail = 0;
                    self.execute(Command::Theme(Theme::Graphite));
                }
                Section::Cleanup => self.execute(Command::DefaultAction(Action::Delete)),
                Section::Scanning => {
                    self.settings.apparent = false;
                    self.settings.check_clones = false;
                    self.save();
                }
                _ => {}
            },
            DefaultAction => self.execute(Command::ChooseDefault),
            Snapshots => self.execute(Command::Snapshots),
            Inspector => self.execute(Command::Inspector),
            Pick => self.execute(Command::Choose),
            Details => self.execute(Command::Details),
            Coverage => self.click(Target::ShowIssues, false),
            Admin => {
                if let Some(i) = self.current {
                    let path = self.sources[i].disk.path.clone();
                    self.close_preferences();
                    self.execute(Command::InspectRestricted(path));
                }
            }
            Star(i) => self.execute(Command::Pin(i)),
            Trash => self.execute(Command::OpenTrash),
            ScanTrash => {
                let path = crate::disk::trash().join("files");
                if path.is_dir() {
                    self.close_preferences();
                    self.request(path);
                } else {
                    self.notice("The home Trash is empty.");
                }
            }
            SecureInfo => self.overlay = Some(Overlay::SecureInfo),
        }
        if let Some(p) = &mut self.preferences {
            if let Some(on) = switched {
                p.switch = (!self.settings.reduced).then(|| (item, Instant::now(), on));
            }
            if matches!(item, Page(_) | Sidebar | Clear | Search | Follow | Logical) {
                self.hover = Target::None;
                self.zones.clear();
            }
        }
    }

    pub(super) fn preference_key(&mut self, key: Key, ctrl: bool, shift: bool) {
        use Pref::*;
        let Some(view) = &mut self.preferences else {
            return;
        };
        if ctrl && key == Key::f {
            view.search.get_or_insert_with(String::new);
            view.top();
            return;
        }
        if ctrl && matches!(key, Key::q | Key::w) {
            self.effects.push(Effect::Close);
            return;
        }
        if ctrl && key == Key::comma {
            self.close_preferences();
            return;
        }
        if key == Key::Escape {
            if view.search.take().is_some() {
                view.top();
            } else {
                self.close_preferences();
            }
            return;
        }
        if let Some(text) = &mut view.search {
            if key == Key::BackSpace {
                text.pop();
                view.top();
                return;
            }
            if !ctrl
                && (key != Key::space || view.focused.is_none())
                && let Some(c) = key.to_unicode()
                && !c.is_control()
            {
                if text.chars().count() < 64 {
                    text.push(c);
                }
                view.top();
                return;
            }
        }
        let selected = view.focused;
        match key {
            Key::Tab | Key::ISO_Left_Tab | Key::Down | Key::Up => {
                let targets: Vec<_> = self
                    .zones
                    .iter()
                    .filter_map(|(_, t)| {
                        if let Target::Pref(i) = t {
                            Some(*i)
                        } else {
                            None
                        }
                    })
                    .collect();
                let mut targets = targets;
                targets.dedup();
                if targets.is_empty() {
                    return;
                }
                let rev = key == Key::Up || key == Key::ISO_Left_Tab || shift;
                let n = targets.len();
                let i = targets.iter().position(|i| Some(*i) == selected);
                let next = if rev {
                    i.map_or(n - 1, |k| (k + n - 1) % n)
                } else {
                    i.map_or(0, |k| (k + 1) % n)
                };
                view.focused = Some(targets[next]);
                self.hover = Target::None;
            }
            Key::Return | Key::KP_Enter | Key::space => {
                if let Some(t) = selected {
                    if let Some((rect, _)) = self
                        .zones
                        .iter()
                        .find(|(_, target)| *target == Target::Pref(t))
                    {
                        self.pointer = (rect.right() - 20., rect.cy());
                    }
                    self.preference_click(t);
                }
            }
            Key::Left | Key::Right if selected == Some(Detail) => {
                let d = if key == Key::Left { -5 } else { 5 };
                self.settings.detail = (self.settings.detail + d).clamp(-50, 50);
                self.save();
            }
            Key::Home => view.scroll = 0.,
            Key::End => view.scroll = view.max_scroll.get(),
            Key::Page_Up => self.scroll(-12),
            Key::Page_Down => self.scroll(12),
            Key::BackSpace | Key::Left => self.close_preferences(),
            Key::F1 | Key::question => self.preference_click(Page(Section::Shortcuts)),
            Key::q => self.effects.push(Effect::Close),
            _ => {}
        }
    }
}

pub const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl O", "Scan a folder"),
    ("Tab   Shift Tab", "Move between controls"),
    ("Menu   Shift F10", "Open the selected item’s menu"),
    ("Hold Alt", "Include reserved blocks in free space"),
    ("↑   ↓   Home   End", "Select an item"),
    ("PgUp   PgDn", "Scroll a page"),
    ("Enter", "Open the selected folder or group"),
    ("Space", "Preview the pointed item"),
    ("Backspace   Ctrl ↑", "Go to the parent folder"),
    ("Alt ←   Alt →", "Back or forward"),
    (
        "Ctrl R   Ctrl Shift R",
        "Scan this folder or rescan the disk",
    ),
    ("Ctrl click   Ctrl E", "Reveal in the file manager"),
    ("Ctrl C", "Copy the path"),
    (
        "Delete   Ctrl Backspace",
        "Add to or remove from the Collector",
    ),
    ("Ctrl Z   Ctrl Shift Z", "Undo or redo collection"),
    ("C", "Show the Collector"),
    ("F10", "Choose this batch’s action"),
    ("Ctrl ,", "Settings and default action"),
    ("Ctrl Enter", "Start the action in the open Collector"),
    ("D", "Show disks and folders"),
    ("Esc", "Stop, dismiss or go back"),
    ("?   F1", "Show shortcuts"),
    ("Q   Ctrl Q", "Quit OmaDisk"),
];
