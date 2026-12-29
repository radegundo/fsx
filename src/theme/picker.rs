//! A preview is just a render choice. Dropping this mode always cancels it.
use super::{THEMES, band, canvas, focus, gold, ink, mint, muted, name, palette, panel, sky};
use crate::{App, Pane, commands, listing};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Stylize,
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

const GROUPS: [&str; 4] = ["all", "dark", "light", "contrast"];

pub struct Picker {
    query: String,
    group: usize,
    matches: Vec<usize>,
    cursor: usize,
}

impl Picker {
    pub fn new(current: usize) -> Self {
        Self {
            query: String::new(),
            group: 0,
            matches: (0..THEMES.len()).collect(),
            cursor: current,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.matches.get(self.cursor).copied()
    }

    fn filter(&mut self) {
        self.cursor = 0;
        self.matches = THEMES
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                (self.group == 0 || t.family == GROUPS[self.group]) && t.name.contains(&self.query)
            })
            .map(|(i, _)| i)
            .collect();
    }

    pub fn key(&mut self, key: KeyEvent, area: Rect) {
        use KeyCode::*;
        let last = self.matches.len().saturating_sub(1);
        let page = usize::from(area.height - 4);
        match key.code {
            Up => self.cursor = self.cursor.checked_sub(1).unwrap_or(last),
            Down => {
                self.cursor = if self.cursor >= last {
                    0
                } else {
                    self.cursor + 1
                }
            }
            Home => self.cursor = 0,
            End => self.cursor = last,
            PageUp => self.cursor = self.cursor.saturating_sub(page),
            PageDown => self.cursor = (self.cursor + page).min(last),
            Tab => {
                self.group = (self.group + 1) % GROUPS.len();
                self.query.clear();
                self.filter();
            }
            Char('u') if key.modifiers == KeyModifiers::CONTROL => {
                self.query.clear();
                self.filter();
            }
            Backspace => {
                self.query.pop();
                self.filter();
            }
            Char(c) if (c.is_ascii_alphanumeric() || c == '-') && self.query.len() < 16 => {
                self.query.push(c.to_ascii_lowercase());
                self.filter();
            }
            _ => (),
        }
    }

    pub fn draw(&self, app: &App, frame: &mut Frame) {
        let area = frame.area();
        let menu = if area.width >= 76 {
            let [live, menu] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Length(43)]).areas(area);
            let [top, body, status, hints] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(live);
            commands::header(app, frame, top);
            // Never scroll the real pane or request an image placement for a sample.
            listing(
                frame,
                body,
                " Live preview ",
                &app.items,
                &mut app.cursor.clone(),
                Some(&app.marked),
                Pane::Main,
            );
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(" CURRENT ").style(focus()),
                    Span::raw(format!(" {}", name(app.theme))).bold(),
                    Span::raw(format!("   ·   {} marked", app.marked.len())).fg(muted()),
                ]))
                .bg(band()),
                status,
            );
            let hint = if live.width >= 57 {
                " PgUp/PgDn jump   Home/End first/last   Ctrl+U clear"
            } else {
                " PgUp/PgDn jump  Ctrl+U clear"
            };
            frame.render_widget(Line::from(hint).fg(sky()), hints);
            menu
        } else {
            area
        };
        let row = |i| Rect::new(menu.x, menu.y + i, menu.width, 1);
        frame.render_widget(Block::default().bg(panel()), menu);
        let n = self.matches.len();
        let which = if n == 0 { 0 } else { self.cursor + 1 };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw(" Themes ").style(focus()),
                Span::raw(format!(" {}  {which}/{n}", GROUPS[self.group]))
                    .fg(ink())
                    .bold(),
            ]))
            .bg(band()),
            row(0),
        );
        let search = if self.query.is_empty() {
            "Type to filter"
        } else {
            &self.query
        };
        frame.render_widget(Line::from(format!(" / {search}▏")).fg(mint()), row(1));
        let count = usize::from(menu.height - 4);
        let first = self
            .cursor
            .saturating_sub(count / 2)
            .min(n.saturating_sub(count));
        for (i, &id) in self.matches.iter().enumerate().skip(first).take(count) {
            let theme = &THEMES[id];
            let selected = self.cursor == i;
            let marker = if selected {
                "›"
            } else if id == app.theme {
                "*"
            } else {
                " "
            };
            let mut line = Line::from(format!(" {marker} {:13} {:8}", theme.name, theme.family));
            if menu.width >= 38 {
                let colors = palette(id);
                for slot in [6, 7, 8, 9, 10] {
                    if menu.width >= 41 {
                        line.push_span(Span::raw(" ").bg(colors[0]));
                    }
                    line.push_span(Span::raw("██").fg(colors[slot]).bg(colors[0]));
                }
            }
            if menu.width >= 41 {
                line.push_span(Span::raw(" ").bg(palette(id)[0]));
            }
            let item = Paragraph::new(line);
            frame.render_widget(
                if selected { item.style(focus()) } else { item },
                row(2 + (i - first) as u16),
            );
        }
        let text = self.selected().map_or_else(
            || " No matches".into(),
            |id| format!(" Preview: {}", name(id)),
        );
        frame.render_widget(
            Paragraph::new(text).fg(gold()).bg(canvas()).bold(),
            row(menu.height - 2),
        );
        let keys = if menu.width >= 38 {
            " ↑↓ move Tab group Enter save Esc back"
        } else {
            " ↑↓ Tab  Enter save Esc back"
        };
        frame.render_widget(
            Paragraph::new(keys).bg(band()).fg(ink()),
            row(menu.height - 1),
        );
    }
}
