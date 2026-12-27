//! Browse commands are a fixed set of keys, not a command language.
//! Availability here is advisory; the original handlers still validate on use.
use crate::fsx_func::{App, Mode};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{List, ListItem, ListState},
};
mod editor;
mod layout;
pub use layout::{footer, row};

#[derive(Clone, Copy)]
enum Needs {
    Always,
    Targets,
    Listing,
    Undo,
    Regular,
    Folder,
    Selection,
    Directory,
    File,
    Parent,
    Clipboard,
    Staged,
}

struct Action {
    code: KeyCode,
    keys: &'static str,
    name: &'static str,
    detail: &'static str,
    needs: Needs,
}

const fn action(
    code: KeyCode,
    keys: &'static str,
    name: &'static str,
    detail: &'static str,
    needs: Needs,
) -> Action {
    Action {
        code,
        keys,
        name,
        detail,
        needs,
    }
}

const ACTIONS: &[Action] = {
    use KeyCode::*;
    use Needs::*;
    &[
        action(
            Char('?'),
            "?",
            "Keyboard help",
            "Search shortcuts with /",
            Always,
        ),
        action(
            Char(':'),
            ":",
            "Command palette",
            "Find and run a command",
            Always,
        ),
        action(
            Char('g'),
            "g",
            "Jump to directory",
            "Go to path · Tab completes",
            Always,
        ),
        action(Char('/'), "/", "Filter", "Blank clears name filter", Always),
        action(Char('s'), "s", "Sort", "Name → size → modified", Always),
        action(
            Char('.'),
            ". Ctrl+h",
            "Toggle hidden",
            "Show or hide dotfiles",
            Always,
        ),
        action(
            Char('r'),
            "r F5",
            "Refresh",
            "Reload and clear marks",
            Always,
        ),
        action(Char('a'), "a", "New file", "Create empty file here", Always),
        action(
            Char('A'),
            "A",
            "New folder",
            "Create directory here",
            Always,
        ),
        action(
            Char('R'),
            "R",
            "Rename current",
            "New name · no overwrite",
            Selection,
        ),
        action(Char('e'), "e", "Edit file", "Launch external editor", File),
        action(Char('o'), "o", "Open file", "Launch default opener", File),
        action(
            Char(' '),
            "Space",
            "Mark",
            "Toggle mark and advance",
            Selection,
        ),
        action(Char('y'), "y", "Copy", "Stage marks or current", Targets),
        action(Char('x'), "x", "Cut", "Stage move · no change yet", Targets),
        action(
            Char('p'),
            "p",
            "Paste",
            "Into this folder · no merge",
            Clipboard,
        ),
        action(
            Char('u'),
            "u",
            "Clear clipboard",
            "Clear marks and clipboard",
            Staged,
        ),
        action(
            Char('D'),
            "D",
            "Trash",
            "Review first · y confirms",
            Targets,
        ),
        action(Char('t'), "t", "New tab", "Copy view without marks", Always),
        action(Char('w'), "w", "Close tab", "Close both sides", Always),
        action(Char('['), "[", "Previous tab", "Cycle tabs left", Always),
        action(Char(']'), "]", "Next tab", "Cycle tabs right", Always),
        action(
            Char('\\'),
            "\\",
            "Split view",
            "Show or hide second pane",
            Always,
        ),
        action(
            Tab,
            "Tab",
            "Focus pane",
            "Switch sides in split view",
            Always,
        ),
        action(
            Char('-'),
            "-",
            "Back",
            "Previous folder in this pane",
            Always,
        ),
        action(
            Char('+'),
            "+",
            "Forward",
            "Next folder in this pane",
            Always,
        ),
        action(
            Char('B'),
            "B",
            "Bookmark folder",
            "Save current location",
            Always,
        ),
        action(
            Char('b'),
            "b",
            "Places",
            "Visit, d remove, s swap panes",
            Always,
        ),
        action(Char('V'), "V", "Viewer", "Text or hex · / search", Regular),
        action(
            Char('I'),
            "I",
            "Properties",
            "Inspect selected object",
            Selection,
        ),
        action(
            Char('z'),
            "z",
            "Disk usage",
            "Rank folder contents by bytes",
            Folder,
        ),
        action(
            Char('l'),
            "l → Enter",
            "Enter folder",
            "Browse selected directory",
            Directory,
        ),
        action(
            Char('h'),
            "h ← Backspace",
            "Parent",
            "Go up one directory",
            Parent,
        ),
        action(
            Char('j'),
            "j ↓",
            "Next row",
            "Down · wrap at end",
            Selection,
        ),
        action(
            Char('k'),
            "k ↑",
            "Previous row",
            "Up · wrap at start",
            Selection,
        ),
        action(Home, "Home", "First row", "Start of listing", Selection),
        action(End, "End", "Last row", "End of listing", Selection),
        action(
            PageUp,
            "PageUp",
            "Page up",
            "Previous screen of rows",
            Selection,
        ),
        action(
            PageDown,
            "PageDown",
            "Page down",
            "Next screen of rows",
            Selection,
        ),
        action(
            Char('f'),
            "f",
            "Find name",
            "Recursive · * wildcard",
            Always,
        ),
        action(
            Char('F'),
            "F",
            "Find text",
            "Literal content · Tab case",
            Always,
        ),
        action(Char('*'), "*", "Mark all", "All visible entries", Listing),
        action(
            Char('i'),
            "i",
            "Invert marks",
            "Visible entries only",
            Listing,
        ),
        action(
            Char('v'),
            "v",
            "Range selection",
            "Move then v or Enter",
            Selection,
        ),
        action(
            Char('m'),
            "m",
            "Glob selection",
            "Mark by pattern · * and ?",
            Listing,
        ),
        action(
            Char('M'),
            "M",
            "Batch rename",
            "Preview before applying",
            Targets,
        ),
        action(
            Char('U'),
            "U",
            "Undo batch rename",
            "Review last batch here",
            Undo,
        ),
        action(
            Char('P'),
            "P",
            "Review transfer",
            "Resolve conflicts before paste",
            Clipboard,
        ),
        action(
            Char('C'),
            "C",
            "Duplicate",
            "Review a local copy",
            Selection,
        ),
        action(
            Char('J'),
            "J",
            "Transfer history",
            "Session progress and errors",
            Always,
        ),
        action(
            Char('q'),
            "q Esc",
            "Quit",
            "Esc cancels · Ctrl+C exits",
            Always,
        ),
    ]
};

impl Action {
    fn disabled(&self, app: &App) -> Option<&'static str> {
        use Needs::*;
        match (self.needs, app.current()) {
            (Undo, _) if !app.organize.has_undo() => Some("Nothing to undo"),
            (Targets, _) if !app.marked.is_empty() => None,
            (Selection | Targets | File | Directory | Listing | Regular | Folder, None)
                if app.items.is_empty() =>
            {
                Some("No visible entries")
            }
            (Selection | Targets | File | Directory | Regular | Folder, None) => {
                Some("Reselect with ↑↓")
            }
            (Regular, Some(e)) if !e.regular => Some("Select a regular file"),
            (Folder, Some(e)) if !e.directory => Some("Select a directory"),
            (File, Some(e)) if !e.regular && !e.link => Some("Select a regular file"),
            (Directory, Some(e)) if !e.directory && !e.link => Some("Select a directory"),
            (Parent, _) if app.dir.parent().is_none() => Some("At filesystem root"),
            (Clipboard, _) if app.clipboard.is_none() => Some("Clipboard empty"),
            (Staged, _) if app.clipboard.is_none() && app.marked.is_empty() => {
                Some("Nothing staged")
            }
            _ => None,
        }
    }
}

// The original Help offset and Prompt string stay in Mode. This transient
// editor state belongs to just the active modal and is reset on Browse input.
#[derive(Default)]
pub struct Commands {
    pub editor: editor::Editor,
    query: String,
    searching: bool,
}

impl Commands {
    fn matches(&self) -> Vec<&'static Action> {
        let term = self.query.trim();
        let lower = term.to_lowercase();
        let mut results: Vec<_> = ACTIONS
            .iter()
            .filter(|a| {
                let text = format!("{} {} {}", a.name, a.keys, a.detail).to_lowercase();
                lower.split_whitespace().all(|word| text.contains(word))
            })
            .collect();
        results.sort_by_key(|a| {
            if a.keys.split_whitespace().any(|k| k == term) {
                0
            } else if a.name.to_lowercase().starts_with(&lower) {
                1
            } else {
                2
            }
        });
        results
    }

    fn navigate(&mut self, selected: &mut u16, key: KeyCode, page: u16, help: bool) {
        use KeyCode::*;
        let last = self.matches().len().saturating_sub(1) as u16;
        let browsing = help && !self.searching;
        match key {
            Down => *selected = selected.saturating_add(1).min(last),
            Up => *selected = selected.saturating_sub(1),
            PageDown => *selected = selected.saturating_add(page).min(last),
            PageUp => *selected = selected.saturating_sub(page),
            Char('j') if browsing => *selected = selected.saturating_add(1).min(last),
            Char('k') if browsing => *selected = selected.saturating_sub(1),
            Char('/') if browsing => self.searching = true,
            _ => {
                self.searching = true;
                if self.editor.edit(&mut self.query, key) {
                    *selected = 0;
                }
            }
        }
    }

    pub fn draw(&self, app: &App, frame: &mut Frame, selected: usize) {
        let help_mode = matches!(app.mode, Mode::Help(_));
        let [title, body, detail, search, hints] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let results = self.matches();
        let current = results.get(selected);
        let index = current.map_or(0, |_| selected + 1);
        let heading = if help_mode { "Shortcuts" } else { "Commands" };
        let current_name = app.current().map_or("No visible entries", |e| &e.label);
        let mut context = format!(" {heading} {index}/{}", results.len());
        if let Some(clipboard) = &app.clipboard {
            context.push_str(&format!(" · {}", clipboard.label()));
        }
        if !app.marked.is_empty() || title.width >= 48 {
            context.push_str(&format!(" · {} marked", app.marked.len()));
        }
        if cells(&context) + 4 <= usize::from(title.width) {
            context.push_str(&format!(" · {current_name}"));
        }
        let context = clip(&context, usize::from(title.width), false);
        frame.render_widget(Line::from(context).black().on_cyan().bold(), title);
        let rows = results.iter().map(|a| {
            let disabled = a.disabled(app).is_some();
            let marker = if disabled { "×" } else { " " };
            let text = if body.width >= 68 {
                format!("{marker} {:14} {:20} {}", a.keys, a.name, a.detail)
            } else {
                format!("{marker} {}  {}", a.keys, a.name)
            };
            let row = ListItem::new(text);
            if disabled { row.dark_gray() } else { row }
        });
        let height = usize::from(body.height);
        let offset = selected
            .saturating_sub(height / 2)
            .min(results.len().saturating_sub(height));
        let mut state = ListState::default()
            .with_offset(offset)
            .with_selected(current.map(|_| selected));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_symbol("›")
                .highlight_style(Style::new().black().on_light_cyan().bold()),
            body,
            &mut state,
        );
        let info = match current {
            None => Line::from(" No matches").yellow(),
            Some(_) if help_mode && selected == 0 && !self.searching => {
                Line::from(" j/k  Down/up · / search").light_cyan()
            }
            Some(a) => match a.disabled(app) {
                Some(why) => Line::from(format!(" × {why}")).yellow(),
                None => Line::from(format!(" {}", a.detail)).light_cyan(),
            },
        };
        frame.render_widget(info, detail);
        self.editor.draw(&self.query, frame, search, "Search");
        let help = if help_mode && !self.searching && hints.width >= 58 {
            " j/k ↑↓ move  PgUp/PgDn page  / search  Esc or q close"
        } else if help_mode && !self.searching {
            " j/k move  / search  q close"
        } else if help_mode {
            " ↑↓ move  Esc close"
        } else if hints.width >= 60 {
            " ↑↓ move  PgUp/PgDn page  Enter run  Esc back  × unavailable"
        } else {
            " ↑↓ move  Enter run Esc back"
        };
        frame.render_widget(Line::from(help).black().on_gray(), hints);
    }
}

// Raw uppercase letters arrive with SHIFT on Unix. Accept shifted text,
// but never treat Shift+Enter or modified navigation as plain activation.
fn plain(key: KeyEvent, typing: bool) -> bool {
    key.kind == KeyEventKind::Press
        && (key.modifiers.is_empty()
            || (key.modifiers == KeyModifiers::SHIFT
                && matches!(key.code, KeyCode::Char(c) if typing || c.is_uppercase() || matches!(c, ':' | '?' | '*' | '+'))))
}

impl App {
    /// After visibility checks, consume modal input or return one canonical
    /// Browse key. Only the existing handlers perform actions.
    pub fn command_key(&mut self, mut key: KeyEvent, area: Rect) -> Option<KeyEvent> {
        use KeyCode::*;
        let help = matches!(self.mode, Mode::Help(_));
        let typing = matches!(
            self.mode,
            Mode::Help(_) | Mode::Commands(_) | Mode::Prompt(..)
        );
        match &mut self.mode {
            Mode::Trash(_) | Mode::Places(_) => return Some(key), // even a repeat must cancel
            Mode::Browse
                if key.kind == KeyEventKind::Press
                    && key.modifiers == KeyModifiers::CONTROL
                    && key.code == Char('h') =>
            {
                return Some(key);
            }
            _ if !plain(key, typing) => return None,
            Mode::Help(index) | Mode::Commands(index) => match key.code {
                Esc => {
                    self.mode = Mode::Browse;
                    return None;
                }
                Char(c) if help && !self.commands.searching && !matches!(c, 'j' | 'k' | '/') => {
                    self.mode = Mode::Browse;
                    return None;
                }
                Enter => {
                    if help {
                        self.mode = Mode::Browse;
                        return None;
                    }
                    let action = *self.commands.matches().get(usize::from(*index))?;
                    if action.disabled(self).is_some() {
                        return None;
                    }
                    self.mode = Mode::Browse;
                    key = KeyEvent::new(action.code, KeyModifiers::NONE);
                }
                _ => {
                    self.commands
                        .navigate(index, key.code, area.height - 4, help);
                    return None;
                }
            },
            Mode::Browse => (),
            _ => return Some(key),
        }
        self.commands = Commands::default();
        if matches!(key.code, PageUp | PageDown) {
            let page = usize::from(area.height - if self.split_visible(area) { 6 } else { 5 });
            let row = self.cursor.selected()?;
            self.select(if key.code == PageUp {
                row.saturating_sub(page)
            } else {
                (row + page).min(self.items.len() - 1)
            });
            return None;
        }
        Some(key)
    }
}

fn cells(text: &str) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    Span::raw(text)
        .styled_graphemes(Style::default())
        .map(|g| Span::raw(g.symbol).width())
        .sum()
}

fn clip(text: &str, width: usize, tail: bool) -> String {
    if cells(text) <= width {
        return text.into();
    }
    if width == 0 {
        return String::new();
    }
    let mut remaining = width - 1;
    let ends = boundaries(text);
    let mut parts = ends.windows(2);
    let mut kept = 0;
    while let Some(p) = if tail {
        parts.next_back()
    } else {
        parts.next()
    } {
        let part = &text[p[0]..p[1]];
        let Some(rest) = remaining.checked_sub(Span::raw(part).width()) else {
            break;
        };
        remaining = rest;
        kept += part.len();
    }
    if tail {
        format!("…{}", &text[text.len() - kept..])
    } else {
        format!("{}…", &text[..kept])
    }
}

fn boundaries(text: &str) -> Vec<usize> {
    let mut ends = vec![0];
    let mut pos = 0;
    for g in Span::raw(text).styled_graphemes(Style::default()) {
        pos += g.symbol.len();
        ends.push(pos);
    }
    ends
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_names_and_primary_shortcuts_find_their_own_handler() {
        for action in ACTIONS {
            for query in [action.name, action.keys.split_whitespace().next().unwrap()] {
                let menu = Commands {
                    query: query.into(),
                    ..Commands::default()
                };
                assert_eq!(menu.matches()[0].code, action.code, "{query}");
            }
        }
    }

    #[test]
    fn clipping_keeps_whole_graphemes_within_cell_budget() {
        for text in ["A界B", "a👩‍💻b", "e\u{301} xyz", "لا xyz"] {
            for width in 0..=8 {
                for tail in [true, false] {
                    assert!(cells(&clip(text, width, tail)) <= width);
                }
            }
        }
        assert_eq!(clip("e\u{301} xyz", 2, false), "e\u{301}…");
        assert_eq!(clip("a👩‍💻b", 3, true), "…b");
    }
}
