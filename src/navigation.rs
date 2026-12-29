//! Park just enough state to return to a view. Only the focused pane uses the
//! App's normal editing, transfer, preview and modal machinery.
mod store;

use crate::fsx_func::{App, Entry, Mode, Sort, directory_id, escaped, read_items};
use crate::{listing, tail};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Stylize,
    widgets::{Block, List, ListState, Paragraph},
};
use std::{
    collections::BTreeSet,
    fs::File,
    io, mem,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use store::Store;

const MAX_TABS: usize = 12;
const HISTORY: usize = 16;
const SPLIT_WIDTH: u16 = 60;

// Keeping the directory alive prevents inode reuse during the session. A
// location holds neither a directory listing nor a copy of the clipboard.
struct Location {
    dir: PathBuf,
    handle: Arc<File>,
    focus: Option<Entry>,
    hidden: bool,
    filter: String,
    sort: Sort,
}

impl Location {
    fn capture(app: &App) -> Self {
        Self {
            dir: app.dir.clone(),
            handle: app.directory.clone(),
            focus: app.current().cloned(),
            hidden: app.hidden,
            filter: app.filter.clone(),
            sort: app.sort,
        }
    }

    fn check(&self) -> io::Result<(u64, u64)> {
        let m = self.handle.metadata()?;
        let id = (m.dev(), m.ino());
        if directory_id(&self.dir)? != id {
            return Err(io::Error::other("directory changed"));
        }
        Ok(id)
    }
}

#[derive(Default)]
struct History {
    back: Vec<Location>,
    forward: Vec<Location>,
}

fn push(stack: &mut Vec<Location>, location: Location) {
    if stack.len() == HISTORY {
        stack.remove(0);
    }
    stack.push(location);
}

struct Pane {
    at: Location,
    marks: Vec<Entry>,
    history: History,
}

impl Pane {
    fn duplicate(app: &App) -> Self {
        Self {
            at: Location::capture(app),
            marks: vec![],
            history: History::default(),
        }
    }

    fn park(app: &mut App) -> Self {
        Self {
            at: Location::capture(app),
            marks: if app.marked.is_empty() {
                vec![]
            } else {
                app.targets()
            },
            history: mem::take(&mut app.navigation.history),
        }
    }
}

#[derive(Default)]
struct Pair {
    other: Option<Pane>,
    right: bool,
    split: bool,
}

struct Tab {
    focused: Pane,
    pair: Pair,
}

// Marks are saved in the same display order as the sorted snapshot. A
// replacement or a missing entry invalidates the batch, never just one row.
fn validated_marks(marks: &[Entry], items: &[Entry]) -> Option<BTreeSet<PathBuf>> {
    let mut saved = marks.iter().peekable();
    let mut paths = BTreeSet::new();
    if !marks.is_empty() {
        for entry in items {
            if saved.next_if(|m| m.same_entry(entry)).is_some() {
                paths.insert(entry.path.clone());
            }
        }
    }
    (paths.len() == marks.len()).then_some(paths)
}

#[derive(Default)]
struct PeerList {
    marked: BTreeSet<PathBuf>,
    items: Vec<Entry>,
    cursor: ListState,
    unavailable: bool,
}

#[derive(Default)]
pub struct Navigation {
    // The active tab is the gap at index, not a second copy of active state.
    parked: Vec<Tab>,
    index: usize,
    pair: Pair,
    history: History,
    peer: PeerList,
}

impl Navigation {
    fn refresh_peer(&mut self) {
        let Some(pane) = self.pair.other.as_ref().filter(|_| self.pair.split) else {
            self.peer = PeerList::default();
            return;
        };
        let at = &pane.at;
        let result = at
            .check()
            .and_then(|_| read_items(&at.dir, at.hidden, &at.filter, at.sort, usize::MAX));
        self.peer = match result {
            Ok(items) => {
                let row = at
                    .focus
                    .as_ref()
                    .and_then(|old| items.iter().position(|e| old.same_entry(e)));
                PeerList {
                    marked: validated_marks(&pane.marks, &items).unwrap_or_default(),
                    items,
                    cursor: ListState::default().with_selected(row),
                    unavailable: false,
                }
            }
            Err(_) => PeerList {
                unavailable: true,
                ..Default::default()
            },
        };
    }
}

impl App {
    // Ordinary navigation records only successful directory changes. Replays
    // use load_snapshot directly, otherwise back would clear its own forward stack.
    pub(crate) fn load(
        &mut self,
        dir: PathBuf,
        focus: Option<&Path>,
        hidden: bool,
        filter: &str,
    ) -> io::Result<()> {
        self.visit(dir, focus, hidden, filter, None)
    }

    fn visit(
        &mut self,
        dir: PathBuf,
        focus: Option<&Path>,
        hidden: bool,
        filter: &str,
        expected: Option<(u64, u64)>,
    ) -> io::Result<()> {
        let old = (self.dir != dir).then(|| Location::capture(self));
        self.load_snapshot(dir, focus, hidden, filter, expected)?;
        self.record_change(old);
        self.navigation.refresh_peer();
        Ok(())
    }

    // Finder jumps validate the prospective row before changing the active
    // pane. Do not trigger an unbounded peer rescan on a bounded reveal.
    pub(crate) fn reveal_hit(
        &mut self,
        dir: PathBuf,
        path: &Path,
        limit: usize,
        verify: impl FnOnce(&File, Option<&Entry>) -> io::Result<()>,
    ) -> io::Result<()> {
        let old = (self.dir != dir).then(|| Location::capture(self));
        self.checked_snapshot(dir, Some(path), self.hidden, "", limit, verify)?;
        self.record_change(old);
        Ok(())
    }

    fn record_change(&mut self, old: Option<Location>) {
        if let Some(old) = old {
            push(&mut self.navigation.history.back, old);
            self.navigation.history.forward.clear();
        }
    }

    fn restore(&mut self, at: &Location, marks: Vec<Entry>) -> io::Result<()> {
        let id = at.check()?;
        let previous = mem::replace(&mut self.sort, at.sort);
        if let Err(e) = self.load_snapshot(
            at.dir.clone(),
            at.focus.as_ref().map(|e| e.path.as_path()),
            at.hidden,
            &at.filter,
            Some(id),
        ) {
            self.sort = previous;
            return Err(e);
        }
        // Never translate a saved selection into the new first row. If any
        // mark went stale, drop the entire set AND the fallback single target.
        let checked = validated_marks(&marks, &self.items);
        let stale_marks = checked.is_none();
        self.marked = checked.unwrap_or_default();
        let stale_focus = at
            .focus
            .as_ref()
            .is_some_and(|old| !self.current().is_some_and(|e| old.same_entry(e)));
        if at.focus.is_none() || stale_marks || stale_focus {
            self.select(self.items.len());
        }
        if stale_marks || stale_focus {
            self.message = if stale_marks {
                "Marks changed · reselect"
            } else {
                "Entry changed · reselect"
            }
            .into();
        }
        Ok(())
    }

    fn activate(&mut self, pane: Pane) {
        self.navigation.history = pane.history;
        if let Err(e) = self.restore(&pane.at, pane.marks) {
            // Focus the unavailable view, not the previous pane: a following
            // paste or create must never land in the pane we just left.
            self.dir = pane.at.dir;
            self.directory = pane.at.handle;
            self.sort = pane.at.sort;
            self.hidden = pane.at.hidden;
            self.filter = pane.at.filter;
            self.items.clear();
            self.parent.clear();
            self.marked.clear();
            self.parent_cursor = ListState::default();
            self.cursor = ListState::default();
            self.preview.clear();
            self.message = format!("Unavailable · r retry: {e}");
        }
        self.navigation.refresh_peer();
    }

    fn travel(&mut self, forward: bool) -> io::Result<()> {
        let h = &mut self.navigation.history;
        let stack = if forward { &mut h.forward } else { &mut h.back };
        let Some(at) = stack.pop() else {
            self.message = "No more history".into();
            return Ok(());
        };
        let old = Location::capture(self);
        self.restore(&at, vec![])?;
        let h = &mut self.navigation.history;
        push(if forward { &mut h.back } else { &mut h.forward }, old);
        self.navigation.refresh_peer();
        Ok(())
    }

    fn park_tab(&mut self) {
        let tab = Tab {
            focused: Pane::park(self),
            pair: mem::take(&mut self.navigation.pair),
        };
        let nav = &mut self.navigation;
        nav.parked.insert(nav.index, tab);
    }

    fn tab_key(&mut self, key: char) -> io::Result<()> {
        let count = self.navigation.parked.len() + 1;
        let i = self.navigation.index;
        if key == 't' {
            self.check_dir()?;
            if count == MAX_TABS {
                return Err(io::Error::other("tab limit reached"));
            }
            let pane = Pane::duplicate(self);
            self.park_tab();
            self.navigation.index += 1;
            self.activate(pane);
        } else if count == 1 {
            self.message = "Only tab · t new · q quit".into();
        } else {
            let next = match key {
                'w' => i.min(count - 2),
                '[' => (i + count - 1) % count,
                '1'..='9' => {
                    let n = (key as u8 - b'1') as usize;
                    if n >= count {
                        self.message = format!("No tab {key} · t new");
                        return Ok(());
                    }
                    if n == i {
                        return Ok(());
                    }
                    n
                }
                _ => (i + 1) % count,
            };
            if key != 'w' {
                self.park_tab();
            }
            let tab = self.navigation.parked.remove(next);
            self.navigation.index = next;
            self.navigation.pair = tab.pair;
            self.activate(tab.focused);
        }
        Ok(())
    }

    pub fn navigation_key(&mut self, key: KeyEvent) -> io::Result<bool> {
        use KeyCode::*;
        if key.kind != KeyEventKind::Press
            || !(key.modifiers.is_empty()
                || (key.modifiers == KeyModifiers::SHIFT && matches!(key.code, Char('B' | '+'))))
        {
            return Ok(false);
        }
        match key.code {
            Char(c @ ('t' | 'w' | '[' | ']' | '1'..='9')) => self.tab_key(c)?,
            Char('\\') => {
                if self.navigation.pair.other.is_none() {
                    self.check_dir()?;
                    self.navigation.pair.other = Some(Pane::duplicate(self));
                }
                self.navigation.pair.split = !self.navigation.pair.split;
                self.navigation.refresh_peer();
            }
            Tab if self.navigation.pair.split => {
                let current = Pane::park(self);
                let pair = &mut self.navigation.pair;
                pair.right = !pair.right;
                let other = pair.other.replace(current).expect("split has two panes");
                self.activate(other);
            }
            Tab => self.message = "Use \\ to split first".into(),
            Char('-' | '+') => self.travel(key.code == Char('+'))?,
            Char('B') => {
                self.check_dir()?;
                let path = self.dir.canonicalize()?;
                let id = Location::capture(self).check()?;
                if directory_id(&path)? != id {
                    return Err(io::Error::other("bookmark target changed"));
                }
                Store::add(&path, id)?;
                self.message = "Bookmarked · b places".into();
            }
            Char('b') => self.mode = Mode::Places(Places::open()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn tab_names(&self) -> (usize, Vec<String>) {
        let nav = &self.navigation;
        let mut names: Vec<_> = nav
            .parked
            .iter()
            .map(|tab| crate::fsx_func::display_name(&tab.focused.at.dir))
            .collect();
        if !names.is_empty() {
            names.insert(nav.index, crate::fsx_func::display_name(&self.dir));
        }
        (nav.index, names)
    }

    pub fn navigation_title(&self, area: Rect) -> String {
        let width = area.width.saturating_sub(6);
        let nav = &self.navigation;
        let mut badge = String::new();
        if !nav.parked.is_empty() {
            badge = format!("[{}/{}] ", nav.index + 1, nav.parked.len() + 1);
        }
        if nav.pair.split {
            badge.push_str(if nav.pair.right { "R* " } else { "L* " });
            if area.width < SPLIT_WIDTH || area.height < 7 {
                badge.push_str("solo ");
            }
        }
        let remain = width.saturating_sub(badge.len() as u16);
        badge + &tail(&escaped(self.dir.as_os_str()), remain)
    }

    pub(crate) fn compare_peer(&self) -> io::Result<&Path> {
        let pair = &self.navigation.pair;
        let other = pair
            .other
            .as_ref()
            .filter(|_| pair.split)
            .ok_or_else(|| io::Error::other("Open a split with \\ first"))?;
        other.at.check()?;
        Ok(&other.at.dir)
    }

    pub fn split_visible(&self, area: Rect) -> bool {
        self.navigation.pair.split && area.width >= SPLIT_WIDTH && area.height >= 7
    }

    // Two directory columns replace parent/preview only when both can fit.
    pub fn split_areas(&mut self, frame: &mut Frame, body: Rect) -> Option<[Rect; 3]> {
        let nav = &mut self.navigation;
        if !nav.pair.split || body.width < SPLIT_WIDTH || body.height < 4 {
            return None;
        }
        let other = nav.pair.other.as_ref()?;
        let [left, right] = Layout::horizontal([Constraint::Fill(1); 2]).areas(body);
        let (active, passive, a, b) = if nav.pair.right {
            (right, left, "R", "L")
        } else {
            (left, right, "L", "R")
        };
        let column =
            |rect: Rect| Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(rect);
        let [head, main] = column(active);
        let [peer_head, peer] = column(passive);
        let label = |side: &str, path: &Path, width: u16| {
            format!(
                " {side}  {}",
                tail(&escaped(path.as_os_str()), width.saturating_sub(4))
            )
        };
        frame.render_widget(
            Paragraph::new(label(a, &self.dir, head.width))
                .fg(crate::theme::inverse())
                .bg(crate::theme::mint())
                .bold(),
            head,
        );
        frame.render_widget(
            Paragraph::new(label(b, &other.at.dir, peer_head.width)).style(crate::theme::parked()),
            peer_head,
        );
        let title = if nav.peer.unavailable {
            " Unavailable ".to_owned()
        } else {
            format!(
                " {:?} · {}{}{} ",
                other.at.sort,
                nav.peer.items.len(),
                if other.at.hidden { " · all" } else { "" },
                if other.at.filter.is_empty() {
                    String::new()
                } else {
                    format!(" /{}", escaped(other.at.filter.as_ref()))
                }
            )
        };
        listing(
            frame,
            peer,
            &title,
            &nav.peer.items,
            &mut nav.peer.cursor,
            Some(&nav.peer.marked),
            crate::Pane::Side,
        );
        Some([Rect::default(), main, Rect::default()])
    }

    pub fn places_key(&mut self, mut places: Places, key: KeyEvent, area: Rect) -> io::Result<()> {
        use KeyCode::*;
        if key.code == Esc {
            return Ok(());
        }
        if key.kind != KeyEventKind::Press || !key.modifiers.is_empty() {
            if !places.confirm {
                self.mode = Mode::Places(places);
            }
            return Ok(());
        }
        let i = places.index;
        if places.confirm {
            if key.code == Char('y') && places.review(area).is_some() {
                places.store.remove(i)?;
                self.message = "Bookmark removed".into();
            } else {
                self.message = "Removal cancelled".into();
            }
            return Ok(());
        }
        let n = places.store.paths.len();
        match key.code {
            Char('s') if self.navigation.pair.split => {
                self.navigation.pair.right = !self.navigation.pair.right;
                self.message = "Panes swapped".into();
                return Ok(());
            }
            Char('q') => return Ok(()),
            Enter if n > 0 => {
                let path = &places.store.paths[i];
                let id = places.store.ids[i];
                if places.store != Store::read()?
                    || path.canonicalize()? != *path
                    || directory_id(path)? != id
                {
                    return Err(io::Error::other("bookmark changed; check path"));
                }
                return self.visit(path.clone(), None, self.hidden, "", Some(id));
            }
            Char('d') if n > 0 => places.confirm = true,
            Char('j') | Down if n > 0 => places.index = (i + 1) % n,
            Char('k') | Up if n > 0 => places.index = (i + n - 1) % n,
            Home => places.index = 0,
            End => places.index = n.saturating_sub(1),
            _ => (),
        }
        self.mode = Mode::Places(places);
        Ok(())
    }
}

pub struct Places {
    store: Store,
    error: Option<String>,
    index: usize,
    confirm: bool,
}

impl Places {
    fn open() -> Self {
        let mut error = None;
        let store = Store::read().unwrap_or_else(|e| {
            error = Some(format!("Cannot load: {e}"));
            Store::default()
        });
        Self {
            store,
            error,
            index: 0,
            confirm: false,
        }
    }

    // Byte escapes and hard wrapping give an exact ASCII cell budget even
    // for paths with bidi controls, combining marks, or unprintable bytes.
    fn review(&self, area: Rect) -> Option<String> {
        let path = self.store.paths.get(self.index)?;
        let text = format!("\"{}\"", path.as_os_str().as_encoded_bytes().escape_ascii());
        let width = usize::from(area.width.saturating_sub(2));
        if width == 0 || text.len().div_ceil(width) > usize::from(area.height.saturating_sub(5)) {
            return None;
        }
        Some(
            text.as_bytes()
                .chunks(width)
                .map(String::from_utf8_lossy)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    pub fn render(&self, frame: &mut Frame, body: Rect, status: Rect, keys: Rect) {
        if self.confirm {
            let text = self.review(frame.area());
            let hint = if text.is_some() {
                " y remove · other cancel"
            } else {
                " Blocked: path does not fit"
            };
            frame.render_widget(
                Paragraph::new(text.unwrap_or_default()).block(
                    Block::bordered()
                        .fg(crate::theme::gold())
                        .title(" Remove bookmark? "),
                ),
                body,
            );
            frame.render_widget(
                Paragraph::new(hint)
                    .fg(crate::theme::inverse())
                    .bg(crate::theme::gold()),
                status,
            );
            return;
        }
        let paths = &self.store.paths;
        let block = Block::bordered()
            .fg(crate::theme::mint())
            .title(format!(" Places · {} ", paths.len()));
        if paths.is_empty() {
            let msg = self.error.as_deref().unwrap_or("No bookmarks · Esc then B");
            frame.render_widget(Paragraph::new(msg).block(block), body);
        } else {
            let width = body.width.saturating_sub(4);
            let rows = paths.iter().map(|p| tail(&escaped(p.as_os_str()), width));
            let list = List::new(rows)
                .block(block)
                .highlight_symbol("› ")
                .highlight_style(crate::theme::focus());
            frame.render_stateful_widget(
                list,
                body,
                &mut ListState::default().with_selected(Some(self.index)),
            );
        }
        frame.render_widget(
            Paragraph::new(" ↑↓ choose · Esc cancel · s swap split panes").fg(crate::theme::mint()),
            status,
        );
        frame.render_widget(
            Paragraph::new(" Enter open · d remove · B in browse to bookmark")
                .fg(crate::theme::ink())
                .bg(crate::theme::band()),
            keys,
        );
    }
}
