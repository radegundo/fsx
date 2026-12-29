use std::{io, mem, path::PathBuf};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, List, ListState, Paragraph},
};

mod commands;
mod config;
mod finder;
mod fsx_func;
mod graphics;
mod inspect;
mod launch;
mod navigation;
mod organize;
mod session;
mod theme;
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

impl App {
    fn run(&mut self, terminal: &mut DefaultTerminal, session: &Session) -> io::Result<()> {
        let mut images = graphics::Graphics::new();
        let mut last_area = None;
        loop {
            if let Some(view) = &mut self.inspect {
                view.prepare(terminal.size()?);
            }
            let scanning =
                self.finder_tick() || self.inspect.as_ref().is_some_and(inspect::Inspect::busy);
            images.begin_frame();
            let area = terminal
                .draw(|frame| {
                    // A draw can see the new dimensions before SIGWINCH or a key.
                    let size = frame.area();
                    if last_area.replace(size).is_some_and(|old| old != size) {
                        self.interrupt_input(None);
                    }
                    if compact(size) && matches!(self.mode, Mode::Trash(_) | Mode::Places(_)) {
                        self.mode = Mode::Browse;
                    }
                    theme::begin(match &self.mode {
                        Mode::Themes(picker) => picker.selected().unwrap_or(self.theme),
                        _ => self.theme,
                    });
                    self.render(frame, &mut images);
                })?
                .area;
            images.paint()?;
            if (scanning || images.loading()) && session.busy_timeout()? {
                continue;
            }
            let Some(event) = session.next_event(area)? else {
                return Ok(());
            };
            // Remove the placement before any prompt, child process or resize.
            images.clear()?;
            if self.transfers.active() {
                if self.transfer_event(event, area, terminal, session)? {
                    return Ok(());
                }
                continue;
            }
            let key = match event {
                Event::Key(key) => key,
                Event::Resize(..) if self.interrupt_input(None) => continue,
                Event::Paste(_)
                    if self.organize.editing() && terminal.size()? != area.as_size() =>
                {
                    self.interrupt_input(None);
                    continue;
                }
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
                if key.kind == KeyEventKind::Press
                    && key.modifiers.is_empty()
                    && matches!(key.code, KeyCode::Esc | KeyCode::Char('q'))
                {
                    return Ok(());
                }
                self.interrupt_input(Some(key));
                continue;
            }
            // SIGWINCH can arrive after a key has already been queued.
            if terminal.size()? != area.as_size() {
                if !self.interrupt_input(Some(key)) {
                    self.cancel_organize();
                    self.mode = Mode::Browse;
                }
                continue;
            }
            if let Mode::Trash(items) = &self.mode {
                if review_rows(items, area).is_none() {
                    self.mode = Mode::Browse;
                    self.message = "Trash cancelled · enlarge window or select fewer items".into();
                    continue;
                }
            }
            self.message.clear();
            // A range or rename review owns its raw input, even repeats.
            // Only a Browse action (direct or from the palette) can open a tool.
            if self.organize.active() {
                self.organize_key(key, area);
                continue;
            }
            let Some(key) = self.command_key(key, area) else {
                continue;
            };
            if matches!(self.mode, Mode::Browse) {
                if self.organize_key(key, area) {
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
                if transfers::shortcut(&Event::Key(key)) {
                    if self.transfer_event(Event::Key(key), area, terminal, session)? {
                        return Ok(());
                    }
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
            Mode::Themes(mut picker) => match key.code {
                Esc => (),
                Enter => {
                    if let Some(selected) = picker.selected() {
                        self.theme = selected;
                        let name = theme::name(selected);
                        self.message = if theme::save(selected).is_ok() {
                            format!("Theme: {name} · saved")
                        } else {
                            format!("session only: {name} · check config")
                        };
                    } else {
                        self.mode = Mode::Themes(picker);
                    }
                }
                _ => {
                    picker.key(key, area);
                    self.mode = Mode::Themes(picker);
                }
            },
            Mode::Compare(mut comparison) => {
                if !comparison.key(self, key, area)? {
                    self.mode = Mode::Compare(comparison);
                }
            }
            Mode::Pick(mut pick) => {
                if !pick.key(self, key, area)? {
                    self.mode = Mode::Pick(pick);
                }
            }
            Mode::Places(places) => self.places_key(places, key, area)?,
            Mode::Commands(_) | Mode::Help(_) | Mode::Interrupted => (), // consumed by command_key
            Mode::Prompt(input, mut name) => match key.code {
                Esc => (),
                Enter
                    if matches!(input, Input::Rename)
                        && review_rows(self.current(), area).is_none() =>
                {
                    self.message = "Rename cancelled · source does not fit".into();
                }
                Enter => self.submit(input, &name)?,
                _ => {
                    self.edit_prompt(input, &mut name, key.code);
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
                Char('=') => self.mode = Mode::Compare(commands::compare::Comparison::open(self)?),
                Char('Z') => {
                    if self.split_visible(area) {
                        self.message = "Close split with \\ for Details".into();
                    } else {
                        self.details = !self.details;
                    }
                }
                Char('T') => self.mode = Mode::Themes(theme::Picker::new(self.theme)),
                Char(';') => self.mode = Mode::Pick(commands::picker::Picker::new(self)),
                Char(':') => self.mode = Mode::Commands(0),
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

    fn render(&mut self, frame: &mut Frame, images: &mut graphics::Graphics) {
        frame.render_widget(
            Block::default().bg(theme::canvas()).fg(theme::ink()),
            frame.area(),
        );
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
        if let Mode::Themes(picker) = &self.mode {
            picker.draw(self, frame);
            return;
        }
        if let Mode::Compare(comparison) = &self.mode {
            comparison.draw(self, frame);
            return;
        }
        if let Mode::Pick(pick) = &self.mode {
            pick.draw(self, frame);
            return;
        }
        if let Mode::Commands(index) | Mode::Help(index) = self.mode {
            self.commands.draw(self, frame, usize::from(index));
            return;
        }
        let [header, body, status, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        commands::header(self, frame, header);
        if let Mode::Places(places) = &self.mode {
            places.render(frame, body, status, keys);
            return;
        }
        if let Mode::Trash(items) = &self.mode {
            let rows = review_rows(items, area);
            let block = Block::bordered()
                .fg(theme::danger())
                .title(format!(" Trash {}? ", items.len()));
            let msg = if let Some(rows) = rows {
                frame.render_widget(Paragraph::new(rows).block(block), body);
                " y confirm · other: cancel"
            } else {
                frame.render_widget(block, body);
                " Blocked: names do not fit"
            };
            frame.render_widget(
                Paragraph::new(msg).fg(theme::inverse()).bg(theme::danger()),
                status,
            );
            return;
        }
        if let Mode::Prompt(Input::Rename, name) = &self.mode {
            let rows = review_rows(self.current(), area)
                .unwrap_or_else(|| " Blocked: enlarge window".into());
            frame.render_widget(
                Paragraph::new(rows).block(Block::bordered().title(" Rename from ")),
                body,
            );
            self.commands
                .editor
                .render(Input::Rename, name, frame, status, keys);
            return;
        }
        let details = self.details && !self.split_visible(area);
        let [left, mut center, right] = self.split_areas(frame, body).unwrap_or_else(|| {
            if details {
                return [Rect::default(), body, Rect::default()];
            }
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
                Pane::Side,
            );
        }
        if details && area.height >= 8 {
            let [header, list] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(center);
            frame.render_widget(commands::detail_header(header.width), header);
            center = list;
        }
        let label = format!(
            " {}{:?} · {}{}{} ",
            if details { "Details  ·  " } else { "" },
            self.sort,
            self.items.len(),
            if self.hidden { " · all" } else { "" },
            if self.filter.is_empty() {
                String::new()
            } else {
                format!(" /{}", self.filter.escape_debug())
            }
        );
        listing(
            frame,
            center,
            &label,
            &self.items,
            &mut self.cursor,
            Some(&self.marked),
            if details { Pane::Details } else { Pane::Main },
        );
        if right.width > 0 {
            let title = self.current().map_or_else(
                || " Preview ".into(),
                |item| format!(" Preview  ·  {} ", item.label),
            );
            frame.render_widget(
                commands::preview(self, images.preview(self, right), right).block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .title(Span::raw(title).fg(theme::sky()).bold())
                        .border_style(Style::new().fg(theme::edge())),
                ),
                right,
            );
        }
        match &self.mode {
            Mode::Prompt(input, name) => self
                .commands
                .editor
                .render(*input, name, frame, status, keys),
            Mode::Interrupted => {
                let mut notice = String::from(" Input cancelled · resized");
                if let Some(clip) = &self.clipboard {
                    notice.push_str(&format!(" · {}", clip.label()));
                }
                frame.render_widget(Line::from(notice).fg(theme::gold()).bold(), status);
                frame.render_widget(
                    Line::from(" Esc back to files")
                        .fg(theme::ink())
                        .bg(theme::band()),
                    keys,
                );
            }
            Mode::Browse => commands::footer(self, frame, status, keys),
            _ => (),
        }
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

// Entry labels already escape literal backslashes, controls and invalid bytes.
// Escape remaining Unicode scalars *before* grapheme segmentation: even a
// transmitted zero-width symbol need not paint a distinguishable cell.
fn review_rows<'a>(items: impl IntoIterator<Item = &'a Entry>, area: Rect) -> Option<String> {
    use std::fmt::Write;
    let width = usize::from(area.width).checked_sub(2).filter(|w| *w > 4)?;
    let height = usize::from(area.height).checked_sub(5)?;
    let mut rows = Vec::new();
    for item in items {
        // Keep the single-row limit for the original label. Only expansion
        // from Unicode escapes may occupy additional, explicitly delimited rows.
        let original = Span::raw(&item.label);
        let painted: usize = original
            .styled_graphemes(Style::default())
            .map(|g| Span::raw(g.symbol).width())
            .sum();
        if painted.max(original.width()) + 3 > width || rows.len() >= height {
            return None;
        }
        let mut label = String::new();
        let mut chars = item.label.chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_ascii() {
                label.push(c);
            } else {
                // Compact runs retain exact code points even on narrow screens.
                write!(label, "\\u{{{:x}", c as u32).ok()?;
                while let Some(next) = chars.next_if(|c| !c.is_ascii()) {
                    write!(label, ",{:x}", next as u32).ok()?;
                }
                label.push('}');
            }
        }
        while label.len() + 3 > width {
            let rest = label.split_off(width - 4);
            rows.push(format!(" \"{label}\"+"));
            label = rest;
        }
        rows.push(format!(" \"{label}\""));
    }
    (!rows.is_empty() && rows.len() <= height).then(|| rows.join("\n"))
}

enum Pane {
    Side,
    Main,
    Details,
}

fn listing(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    items: &[Entry],
    state: &mut ListState,
    marked: Option<&std::collections::BTreeSet<PathBuf>>,
    pane: Pane,
) {
    let active = !matches!(pane, Pane::Side);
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
        let row = if matches!(pane, Pane::Details) {
            commands::detail_row(item, selected, area.width)
        } else {
            commands::row(item, selected, area.width)
        };
        if selected {
            row.fg(theme::gold()).bold()
        } else if item.directory {
            row.fg(theme::sky()).bold()
        } else if item.link {
            row.fg(theme::plum())
        } else {
            row
        }
    });
    let border = if active { theme::mint() } else { theme::edge() };
    let title_color = if active {
        theme::mint()
    } else {
        theme::muted()
    };
    let list = List::new(rows)
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .bg(if active {
                    theme::panel()
                } else {
                    theme::canvas()
                })
                .title(Span::raw(label).fg(title_color).bold())
                .border_style(Style::default().fg(border)),
        )
        .highlight_symbol("›")
        .highlight_style(if active {
            theme::focus()
        } else {
            theme::parked()
        });
    frame.render_stateful_widget(list, area, &mut visible);
    if active && items.is_empty() {
        let empty = if label.contains(" /") {
            "No matches · / Enter"
        } else {
            "Empty · a file  A folder"
        };
        frame.render_widget(
            Line::from(empty).fg(theme::muted()).centered(),
            Rect::new(area.x + 1, area.y + area.height / 2, area.width - 2, 1),
        );
    }
}
