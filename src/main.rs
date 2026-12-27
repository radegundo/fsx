use std::{io, mem, path::PathBuf};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};

mod finder;
mod fsx_func;
mod inspect;
mod launch;
mod navigation;
mod organize;
mod session;
mod transfer;
mod transfers;
use fsx_func::{App, Entry, Input, Mode};
use session::Session;

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let Some(mut app) = launch::start()? else {
        return Ok(());
    };
    let session = Session::new()?;
    let mut terminal = session.enter()?;
    Ok(app.run(&mut terminal, &session)?)
}

fn compact(area: Rect) -> bool {
    area.height < 6 || area.width < 28
}

const HELP: &str = "j/k  Down/up · ↓/↑
h    Parent · ←/Backspace
l    Enter folder · →/Enter
Home/End  First/last
e/o  Edit/open file
V    Text/hex viewer
I    Properties
z    Folder disk usage
g    Go to directory
/    Filter · blank clears
f/F  Find name/text
s    Name/size/modified
.    Toggle hidden
r    Refresh · F5
a/A  New file/folder
R    Rename current
Space  Mark and advance
* / i  Mark all / invert
v / m  Range / glob marks
M / U  Batch rename / undo
y/x  Copy/cut selection
p    Paste into this folder
P    Review transfer
C    Duplicate current
J    Transfer history
u    Clear marks + clipboard
D    Trash · only y confirms
t/w  New/close tab
[ ]  Prev/next tab
\\    Split · Tab focus
b s  Swap panes
- +  Back/forward
B    Bookmark folder
b    Places · d remove
q    Quit · Esc cancels";

impl App {
    fn run(&mut self, terminal: &mut DefaultTerminal, session: &Session) -> io::Result<()> {
        loop {
            if let Some(view) = &mut self.inspect {
                view.prepare(terminal.size()?);
            }
            let scanning =
                self.finder_tick() || self.inspect.as_ref().is_some_and(inspect::Inspect::busy);
            let area = terminal.draw(|frame| self.render(frame))?.area;
            if compact(area) {
                self.mode = Mode::Browse;
            }
            if scanning && session.busy_timeout()? {
                continue;
            }
            let Some(event) = session.next_event()? else {
                return Ok(());
            };
            if self.transfers.active() {
                if self.transfer_event(event, area, terminal, session)? {
                    return Ok(());
                }
                continue;
            }
            let key = match event {
                Event::Key(key) => key,
                Event::Resize(..) | Event::Paste(_) if self.cancel_organize() => continue,
                Event::Resize(..) | Event::Paste(_) if matches!(self.mode, Mode::Places(_)) => {
                    self.mode = Mode::Browse;
                    self.message = "Places cancelled".into();
                    continue;
                }
                Event::Resize(..) | Event::Paste(_) if matches!(self.mode, Mode::Trash(_)) => {
                    self.mode = Mode::Browse;
                    self.message = "Trash cancelled".into();
                    continue;
                }
                _ => continue,
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                return Ok(());
            }
            if let Some(view) = &mut self.inspect {
                if view.key(key, compact(area)) {
                    self.inspect = None;
                }
                continue;
            }
            if self.finder.is_some() {
                if terminal.size()? == area.as_size() || key.code == KeyCode::Esc {
                    self.finder_key(key, area);
                }
                continue;
            }
            // Never act on a destructive prompt that was not visible.
            if compact(area) {
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                    return Ok(());
                }
                continue;
            }
            // SIGWINCH can arrive after a key has already been queued.
            if terminal.size()? != area.as_size() {
                self.cancel_organize();
                self.mode = Mode::Browse;
                continue;
            }
            if let Mode::Trash(items) = &self.mode {
                if !trash_fits(items, area) {
                    self.mode = Mode::Browse;
                    self.message = "Trash cancelled · enlarge window or select fewer items".into();
                    continue;
                }
            }
            self.message.clear();
            if matches!(self.mode, Mode::Browse) && self.organize_key(key, area) {
                continue;
            }
            if matches!(self.mode, Mode::Browse) {
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL)
                    && key.code != KeyCode::Char('h')
                {
                    continue;
                }
                if transfers::shortcut(&Event::Key(key)) {
                    if self.transfer_event(Event::Key(key), area, terminal, session)? {
                        return Ok(());
                    }
                    continue;
                }
                // Restoring a stale pane deliberately leaves no row selected.
                // Do not open a tool on a replacement or capture subsequent keys.
                if !self.items.is_empty()
                    && self.current().is_none()
                    && matches!(key.code, KeyCode::Char('V' | 'I' | 'z' | 'C'))
                {
                    self.message = "Entry changed · reselect with ↑↓".into();
                    continue;
                }
                if let Some(view) = inspect::Inspect::open(self, key) {
                    self.inspect = Some(view);
                    continue;
                }
                if matches!(key.code, KeyCode::Char('e' | 'o')) {
                    session.launch(self, terminal, key.code == KeyCode::Char('e'))?;
                    continue;
                }
            }
            match self.handle(key, area) {
                Ok(true) => return Ok(()),
                Ok(false) => (),
                Err(error) => self.message = format!("Error: {error}"),
            }
        }
    }

    fn handle(&mut self, key: KeyEvent, area: Rect) -> io::Result<bool> {
        use KeyCode::*;
        match mem::replace(&mut self.mode, Mode::Browse) {
            Mode::Places(places) => self.places_key(places, key, area)?,
            Mode::Help(offset) => match key.code {
                Char('j') | Down => {
                    self.mode = Mode::Help((offset + 1).min(HELP.lines().count() as u16 - 1))
                }
                Char('k') | Up => self.mode = Mode::Help(offset.saturating_sub(1)),
                _ => (),
            },
            Mode::Prompt(input, mut name) => match key.code {
                Esc => (),
                Enter => self.submit(input, &name)?,
                _ => {
                    match key.code {
                        Backspace => {
                            name.pop();
                        }
                        Char(ch)
                            if !ch.is_control()
                                && name.len() < 4096
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            name.push(ch)
                        }
                        _ => (),
                    }
                    self.mode = Mode::Prompt(input, name);
                }
            },
            Mode::Trash(mut items) => {
                if key.code == Char('y')
                    && key.modifiers.is_empty()
                    && key.kind == KeyEventKind::Press
                {
                    self.trash(&mut items)?;
                } else {
                    self.message = "Trash cancelled".into();
                }
            }
            Mode::Browse if self.navigation_key(key)? => (),
            Mode::Browse => match key.code {
                Char('q') | Esc => return Ok(true),
                Char('h') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.refresh(!self.hidden)?
                }
                Char('f' | 'F')
                    if key.kind == KeyEventKind::Press
                        && (key.modifiers.is_empty()
                            || (key.modifiers == KeyModifiers::SHIFT && key.code == Char('F'))) =>
                {
                    self.finder = Some(finder::Finder::new(key.code == Char('F')));
                }
                Char('?') => self.mode = Mode::Help(0),
                Char('/') => self.mode = Mode::Prompt(Input::Filter, String::new()),
                Char('g') => self.mode = Mode::Prompt(Input::Jump, String::new()),
                Char('s') => self.cycle_sort()?,
                Home => self.select(0),
                End => self.select(self.items.len().saturating_sub(1)),
                Char('j') | Down => self.step(true),
                Char('k') | Up => self.step(false),
                Char('l') | Right | Enter => self.enter()?,
                Char('h') | Left | Backspace => self.up()?,
                Char(' ') => self.mark(),
                Char('.') => self.refresh(!self.hidden)?,
                Char('r') | F(5) => self.refresh(self.hidden)?,
                Char('a') => self.mode = Mode::Prompt(Input::File, String::new()),
                Char('A') => self.mode = Mode::Prompt(Input::Folder, String::new()),
                Char('R') if self.current().is_some() => {
                    self.mode = Mode::Prompt(Input::Rename, String::new())
                }
                Char('y') => self.stage(false)?,
                Char('x') => self.stage(true)?,
                Char('p') => self.paste()?,
                Char('u') => {
                    self.clipboard = None;
                    self.marked.clear();
                    self.message = "Clipboard and marks cleared".into();
                }
                Char('D') if key.kind == KeyEventKind::Press => self.ask_trash(),
                _ => (),
            },
        }
        Ok(false)
    }

    fn render(&mut self, frame: &mut Frame) {
        if let Some(finder) = &self.finder {
            finder.render(frame, self.hidden);
            return;
        }
        let area = frame.area();
        if self.draw_organize(frame) {
            return;
        }
        if compact(area) {
            frame.render_widget(Paragraph::new("FSX · resize or q"), area);
            return;
        }
        if self.transfers.active() {
            self.transfers.draw(frame);
            return;
        }
        if let Some(view) = &self.inspect {
            view.draw(frame);
            return;
        }
        let [header, body, status, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let title = self.navigation_title(area);
        frame.render_widget(
            Line::from(vec![
                Span::styled(" FSX ", Style::new().black().on_cyan().bold()),
                Span::raw(format!(" {}", title)),
            ]),
            header,
        );
        if let Mode::Places(places) = &self.mode {
            places.render(frame, body, status, keys);
            return;
        }
        if let Mode::Help(offset) = self.mode {
            let block = Block::bordered().cyan().title(" Shortcuts ");
            frame.render_widget(Paragraph::new(HELP).block(block).scroll((offset, 0)), body);
            frame.render_widget(
                Paragraph::new(" ↑↓ scroll · other: close")
                    .black()
                    .on_cyan(),
                keys,
            );
            return;
        }
        if let Mode::Trash(items) = &self.mode {
            let fits = trash_fits(items, area);
            let block = Block::bordered()
                .red()
                .title(format!(" Trash {}? ", items.len()));
            let list = List::new(items.iter().map(trash_row)).block(block);
            frame.render_widget(list, body);
            let msg = if fits {
                " y confirm · other: cancel"
            } else {
                " Blocked: names do not fit"
            };
            frame.render_widget(Paragraph::new(msg).black().on_light_red(), status);
            return;
        }
        let [left, center, right] = self.split_areas(frame, body).unwrap_or_else(|| {
            Layout::horizontal([
                Constraint::Percentage(if body.width >= 90 { 20 } else { 0 }),
                Constraint::Fill(1),
                Constraint::Percentage(if body.width >= 58 { 42 } else { 0 }),
            ])
            .areas(body)
        });
        if left.width > 0 {
            listing(
                frame,
                left,
                " Parent ",
                &self.parent,
                &mut self.parent_cursor,
                None,
                false,
            );
        }
        let label = format!(
            " {:?} · {}{}{} ",
            self.sort,
            self.items.len(),
            if self.hidden { " · all" } else { "" },
            if self.filter.is_empty() {
                String::new()
            } else {
                format!(" /{}", self.filter)
            }
        );
        listing(
            frame,
            center,
            &label,
            &self.items,
            &mut self.cursor,
            Some(&self.marked),
            true,
        );
        if right.width > 0 {
            let title = self
                .current()
                .map_or_else(|| " Preview ".into(), |item| format!(" {} ", item.label));
            frame.render_widget(
                Paragraph::new(self.preview.as_str()).block(
                    Block::bordered()
                        .title(title)
                        .border_style(Style::new().dark_gray()),
                ),
                right,
            );
        }
        let (info, legend) = match &self.mode {
            Mode::Prompt(input, name) => {
                let prompt = match input {
                    Input::Filter => "Filter",
                    Input::Jump => "Go to",
                    Input::File => "New file",
                    Input::Folder => "New folder",
                    Input::Rename => "Rename current to",
                };
                let text = format!(" {prompt}: {name}▏");
                let visible = tail(&text, status.width);
                (visible, " Enter apply · Esc cancel")
            }
            Mode::Help(_) | Mode::Trash(_) | Mode::Places(_) => return,
            Mode::Browse => {
                let info = if self.message.is_empty() {
                    format!(
                        " {}{} marked · {}",
                        self.clipboard
                            .as_ref()
                            .map_or_else(String::new, |c| format!("{} · ", c.label())),
                        self.marked.len(),
                        self.current().map_or_else(
                            || if self.items.is_empty() {
                                "No visible entries"
                            } else {
                                "Select with ↑↓"
                            },
                            |entry| entry.label.as_str(),
                        )
                    )
                } else {
                    format!(" {}", self.message)
                };
                (info, self.navigation_hints())
            }
        };
        frame.render_widget(Paragraph::new(info).light_cyan(), status);
        frame.render_widget(Paragraph::new(legend).black().on_gray(), keys);
    }
}

fn tail(text: &str, width: u16) -> String {
    if Line::from(text).width() <= usize::from(width) {
        return text.to_owned();
    }
    let mut used = 1;
    let mut start = text.len();
    for (i, ch) in text.char_indices().rev() {
        used += Line::from(ch.to_string()).width();
        if used > usize::from(width) {
            break;
        }
        start = i;
    }
    format!("…{}", &text[start..])
}

fn trash_row(item: &Entry) -> String {
    format!(" \"{}\"", item.label)
}

fn trash_fits(items: &[Entry], area: Rect) -> bool {
    // Header, status, key bar and two border rows are unavailable.
    items.len() + 5 <= usize::from(area.height)
        && items.iter().all(|item| {
            // Ratatui paints grapheme by grapheme. Whole-string width can
            // contract adjacent symbols (e.g. Arabic lam + alef). Require the
            // actual quoted row, including its closing quote and both borders.
            let row = Span::raw(trash_row(item));
            let painted: usize = row
                .styled_graphemes(Style::default())
                .map(|g| Span::raw(g.symbol).width())
                .sum();
            painted.max(row.width()) + 2 <= usize::from(area.width)
        })
}

fn listing(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    items: &[Entry],
    state: &mut ListState,
    marked: Option<&std::collections::BTreeSet<PathBuf>>,
    active: bool,
) {
    // Build widgets only for the visible window, keeping the logical cursor
    // in the complete snapshot across both scrolling and terminal resizes.
    let height = usize::from(area.height.saturating_sub(2));
    let selected = state.selected().unwrap_or_default();
    let start = state
        .offset()
        .min(selected)
        .max((selected + 1).saturating_sub(height))
        .min(items.len().saturating_sub(height));
    *state.offset_mut() = start;
    let mut visible = ListState::default().with_selected(state.selected().map(|i| i - start));
    let rows = items.iter().skip(start).take(height).map(|item| {
        let selected = marked.is_some_and(|set| set.contains(&item.path));
        let prefix = if selected { "* " } else { "  " };
        let suffix = if item.directory {
            "/"
        } else if item.link {
            "@"
        } else {
            ""
        };
        let row = ListItem::new(format!("{prefix}{}{suffix}", item.label));
        if selected {
            row.yellow().bold()
        } else if item.directory {
            row.cyan()
        } else if item.link {
            row.magenta()
        } else {
            row
        }
    });
    let border = if active { Color::Cyan } else { Color::DarkGray };
    let list = List::new(rows)
        .block(
            Block::bordered()
                .title(label)
                .border_style(Style::default().fg(border)),
        )
        .highlight_symbol("›")
        .highlight_style(if active {
            Style::new().black().on_light_cyan().bold()
        } else {
            Style::new().on_dark_gray()
        });
    frame.render_stateful_widget(list, area, &mut visible);
}
