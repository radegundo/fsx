//! Rank indices into the unchanged browser snapshot; never resolve a rendered label as a path.
use super::{editor::Editor, plain, row};
use crate::fsx_func::App;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Stylize,
    text::Line,
    widgets::{List, ListState},
};
use std::io;

// Prefer exact, prefix and contiguous hits over scattered letters. Within
// the last tier, prefer a compact match near the beginning of the name.
fn rank(label: &str, query: &str) -> Option<(u8, usize)> {
    if query.is_empty() {
        return Some((0, 0));
    }
    let name = label.to_lowercase();
    if name == query {
        return Some((0, 0));
    }
    if let Some(at) = name.find(query) {
        return Some((if at == 0 { 1 } else { 2 }, at));
    }
    let mut tail = name.as_str();
    let mut gaps = 0;
    for c in query.chars() {
        let at = tail.find(c)?;
        gaps += at;
        tail = &tail[at + c.len_utf8()..];
    }
    Some((3, gaps))
}

#[derive(Default)]
pub struct Picker {
    editor: Editor,
    query: String,
    hits: Vec<usize>,
    toggles: std::collections::BTreeSet<usize>,
    selected: usize,
}

impl Picker {
    pub fn new(app: &App) -> Self {
        Self {
            hits: (0..app.items.len()).collect(),
            selected: app.cursor.selected().unwrap_or_default(),
            ..Self::default()
        }
    }
    fn search(&mut self, app: &App) {
        let query = self.query.to_lowercase();
        let mut hits: Vec<_> = app
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, e)| rank(&e.label, &query).map(|score| (score, i)))
            .collect();
        hits.sort_unstable();
        self.hits = hits.into_iter().map(|(_, i)| i).collect();
        self.selected = 0;
    }
    pub fn key(&mut self, app: &mut App, key: KeyEvent, area: Rect) -> io::Result<bool> {
        use KeyCode::*;
        if !plain(key, true) {
            return Ok(false);
        }
        let page = usize::from(area.height - 4);
        let last = self.hits.len().saturating_sub(1);
        match key.code {
            Esc => return Ok(true),
            Tab => {
                if let Some(&i) = self.hits.get(self.selected) {
                    if !self.toggles.remove(&i) {
                        self.toggles.insert(i);
                    }
                    self.selected = (self.selected + 1).min(last);
                }
            }
            Enter => {
                if let Some(&i) = self.hits.get(self.selected) {
                    app.check_dir()?;
                    app.items[i].check()?;
                    for &index in &self.toggles {
                        app.items[index].check()?;
                    }
                    for &index in &self.toggles {
                        let path = &app.items[index].path;
                        if !app.marked.remove(path) {
                            app.marked.insert(path.clone());
                        }
                    }
                    app.select(i);
                    return Ok(true);
                }
            }
            Up | PageUp => {
                self.selected = self
                    .selected
                    .saturating_sub(if key.code == Up { 1 } else { page })
            }
            Down | PageDown => {
                self.selected = (self.selected + if key.code == Down { 1 } else { page }).min(last)
            }
            _ => {
                if self.editor.edit(&mut self.query, key.code) {
                    self.search(app);
                }
            }
        }
        Ok(false)
    }
    pub fn draw(&self, app: &App, frame: &mut Frame) {
        let [title, prompt, body, detail, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        frame.render_widget(
            Line::from(format!(
                " Quick pick   {} / {}   ·   {} toggled",
                self.hits.len(),
                app.items.len(),
                self.toggles.len()
            ))
            .fg(crate::theme::mint())
            .bg(crate::theme::band())
            .bold(),
            title,
        );
        self.editor.draw(&self.query, frame, prompt, "Find");
        use crate::theme;
        let body = if body.width >= 80 && body.height >= 5 {
            let [results, tray] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Percentage(35)]).areas(body);
            let mut count = 0;
            let mut bytes = 0u128;
            let mut entries = Vec::new();
            for (i, item) in app.items.iter().enumerate() {
                if app.marked.contains(&item.path) ^ self.toggles.contains(&i) {
                    count += 1;
                    if item.regular {
                        bytes += u128::from(item.size);
                    }
                    if entries.len() < usize::from(tray.height) - 2 {
                        entries.push(Line::from(format!("  * {}", item.label)).fg(theme::gold()));
                    }
                }
            }
            let mut lines = vec![
                Line::from(format!("  Selection   {count}"))
                    .fg(theme::mint())
                    .bold(),
            ];
            if count == 0 {
                lines.extend([
                    Line::default(),
                    Line::from("  Tab to add a match").fg(theme::ink()),
                    Line::from("  Keep typing to narrow").fg(theme::muted()),
                    Line::from("  Esc discards changes").fg(theme::muted()),
                ]);
            } else {
                let total = u64::try_from(bytes)
                    .map(super::layout::size)
                    .unwrap_or_else(|_| "≥ 16 EiB".into());
                lines.push(Line::from(format!("  Files: {total}")).fg(theme::muted()));
                lines.extend(entries);
            }
            frame.render_widget(
                ratatui::widgets::Paragraph::new(lines).bg(theme::panel()),
                tray,
            );
            results
        } else {
            body
        };
        let h = usize::from(body.height);
        let start = self
            .selected
            .saturating_sub(h / 2)
            .min(self.hits.len().saturating_sub(h));
        let rows = self.hits.iter().skip(start).take(h).map(|&i| {
            let item = &app.items[i];
            row(
                item,
                app.marked.contains(&item.path) ^ self.toggles.contains(&i),
                body.width,
            )
        });
        let current = self.hits.get(self.selected);
        let mut state = ListState::default().with_selected(current.map(|_| self.selected - start));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_symbol("›")
                .highlight_style(theme::focus()),
            body,
            &mut state,
        );
        let text = current.map_or("No matches", |&i| &app.items[i].label);
        frame.render_widget(Line::from(format!(" {text}")).light_cyan(), detail);
        super::layout::key_hints(
            frame,
            keys,
            if keys.width >= 56 {
                "↑↓ move  Tab mark  Enter apply & jump  Esc cancel"
            } else {
                "Tab mark  Enter go  Esc back"
            },
        );
    }
}
