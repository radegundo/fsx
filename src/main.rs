use std::{env, io, mem, path::PathBuf};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};

mod fsx_func;
mod transfer;
use fsx_func::{App, Entry, Input, Mode, escaped};

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let cwd = env::current_dir()?;
    let start = env::args_os()
        .nth(1)
        .map_or(cwd.clone(), |dir| cwd.join(dir));
    let mut app = App::new(start.canonicalize()?)?;
    let mut terminal = ratatui::init();
    let result = app.run(&mut terminal);
    ratatui::restore();
    Ok(result?)
}

fn compact(area: Rect) -> bool {
    area.height < 5 || area.width < 18
}

impl App {
    fn run(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        loop {
            let area = terminal.draw(|frame| self.render(frame))?.area;
            if compact(area) {
                self.mode = Mode::Browse;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                return Ok(());
            }
            // Never act on a destructive prompt that was not visible.
            if compact(area) {
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                    return Ok(());
                }
                continue;
            }
            self.message.clear();
            match self.handle(key) {
                Ok(true) => return Ok(()),
                Ok(false) => (),
                Err(error) => self.message = format!("Error: {error}"),
            }
        }
    }

    fn handle(&mut self, key: KeyEvent) -> io::Result<bool> {
        use KeyCode::*;
        match mem::replace(&mut self.mode, Mode::Browse) {
            Mode::Prompt(input, mut name) => match key.code {
                Esc => (),
                Enter => self.submit(input, &name)?,
                _ => {
                    match key.code {
                        Backspace => {
                            name.pop();
                        }
                        Char(ch)
                            if !key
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
            Mode::Trash(items) => {
                if key.code == Char('y')
                    && key.modifiers.is_empty()
                    && key.kind == KeyEventKind::Press
                {
                    self.trash(&items)?;
                } else {
                    self.message = "Trash cancelled".into();
                }
            }
            Mode::Browse => match key.code {
                Char('q') | Esc => return Ok(true),
                Char('h') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.refresh(!self.hidden)?
                }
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
        let area = frame.area();
        if compact(area) {
            frame.render_widget(Paragraph::new("FSX · resize or q"), area);
            return;
        }
        let [header, body, status, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let title = escaped(self.dir.as_os_str());
        frame.render_widget(
            Line::from(vec![
                Span::styled(" FSX ", Style::new().black().on_cyan().bold()),
                Span::raw(format!(" {}", title)),
            ]),
            header,
        );
        let [left, center, right] = Layout::horizontal([
            Constraint::Percentage(if body.width >= 90 { 20 } else { 0 }),
            Constraint::Fill(1),
            Constraint::Percentage(if body.width >= 58 { 42 } else { 0 }),
        ])
        .areas(body);
        if left.width > 0 {
            listing(
                frame,
                left,
                " Parent ",
                &self.parent,
                &mut self.parent_cursor,
                None,
            );
        }
        let label = format!(
            " Files · {}{} ",
            self.items.len(),
            if self.hidden { " · all" } else { "" }
        );
        listing(
            frame,
            center,
            &label,
            &self.items,
            &mut self.cursor,
            Some(&self.marked),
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
                    Input::File => "New file",
                    Input::Folder => "New folder",
                    Input::Rename => "Rename current to",
                };
                (format!(" {prompt}: {name}▏"), " Enter apply · Esc cancel")
            }
            Mode::Trash(targets) => (
                format!(
                    " Trash {}: {}",
                    targets.len(),
                    targets
                        .iter()
                        .map(|t| t.label.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                " y confirm · any other key cancels",
            ),
            Mode::Browse => {
                let info = if self.message.is_empty() {
                    format!(
                        " {}{} marked · {}",
                        self.clipboard
                            .as_ref()
                            .map_or_else(String::new, |c| format!("{} · ", c.label())),
                        self.marked.len(),
                        self.current()
                            .map_or("No visible entries", |entry| &entry.label)
                    )
                } else {
                    format!(" {}", self.message)
                };
                (
                    info,
                    " ↑↓ move  ←→ folders  Space mark  a new  D trash  . hidden  r refresh  q quit",
                )
            }
        };
        let color = match self.mode {
            Mode::Trash(_) => Color::LightRed,
            _ => Color::LightCyan,
        };
        frame.render_widget(Paragraph::new(info).fg(color), status);
        frame.render_widget(Paragraph::new(legend).black().on_gray(), keys);
    }
}

fn listing(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    items: &[Entry],
    state: &mut ListState,
    marked: Option<&std::collections::BTreeSet<PathBuf>>,
) {
    let rows = items.iter().map(|item| {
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
    let border = if marked.is_some() {
        Color::Cyan
    } else {
        Color::DarkGray
    };
    let list = List::new(rows)
        .block(
            Block::bordered()
                .title(label)
                .border_style(Style::default().fg(border)),
        )
        .highlight_symbol("›")
        .highlight_style(if marked.is_some() {
            Style::new().black().on_light_cyan().bold()
        } else {
            Style::new().on_dark_gray()
        });
    frame.render_stateful_widget(list, area, state);
}
