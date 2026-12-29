//! Shallow, metadata-only comparison. Both sides use the focused pane's
//! visibility rules, not the parked listing (which may be filtered or stale).
use super::{clip, layout::size, plain};
use crate::fsx_func::{App, Entry, Sort, escaped, read_items};
use crate::theme;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::{List, ListState},
};
use std::{collections::BTreeMap, io};

const LIMIT: usize = 20_000;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Status {
    Here,
    There,
    Type,
    Size,
    SameSize,
    Both,
}
impl Status {
    fn label(self) -> (&'static str, Color) {
        match self {
            Self::Here => ("Here only", theme::mint()),
            Self::There => ("There only", theme::sky()),
            Self::Type => ("Type differs", theme::danger()),
            Self::Size => ("Size differs", theme::gold()),
            Self::SameSize => ("Same size", theme::muted()),
            Self::Both => ("Both present", theme::muted()),
        }
    }
}
struct Row {
    here: Option<usize>,
    there: Option<Entry>,
    status: Status,
}
fn kind(e: &Entry) -> &'static str {
    if e.regular {
        "file"
    } else if e.directory {
        "dir"
    } else if e.link {
        "link"
    } else {
        "other"
    }
}
fn summary(entry: Option<&Entry>) -> String {
    match entry {
        None => "—".into(),
        Some(e) if e.regular => size(e.size),
        Some(e) => kind(e).into(),
    }
}
impl Row {
    fn name<'a>(&'a self, app: &'a App) -> &'a str {
        &self
            .here
            .map(|i| &app.items[i])
            .or(self.there.as_ref())
            .expect("entry on at least one side")
            .label
    }
}
pub struct Comparison {
    rows: Vec<Row>,
    peer: String,
    selected: usize,
    differences: bool,
}
impl Comparison {
    pub fn open(app: &App) -> io::Result<Self> {
        let peer = app.compare_peer()?;
        app.check_dir()?;
        let current = read_items(&app.dir, app.hidden, &app.filter, app.sort, LIMIT)?;
        if current.len() != app.items.len()
            || !current.iter().zip(&app.items).all(|(a, b)| a.same_entry(b))
        {
            return Err(io::Error::other("Folder changed · refresh with r"));
        }
        let mut other: BTreeMap<_, _> =
            read_items(peer, app.hidden, &app.filter, Sort::Name, LIMIT)?
                .into_iter()
                .map(|e| (e.path.file_name().unwrap().to_owned(), e))
                .collect();
        app.compare_peer()?;
        app.check_dir()?;
        let mut rows = Vec::new();
        for (i, e) in app.items.iter().enumerate() {
            let there = other.remove(e.path.file_name().unwrap());
            let status = match &there {
                None => Status::Here,
                Some(t) if kind(t) != kind(e) => Status::Type,
                Some(_) if !e.regular => Status::Both,
                Some(t) if t.size != e.size => Status::Size,
                Some(_) => Status::SameSize,
            };
            rows.push(Row {
                here: Some(i),
                there,
                status,
            });
        }
        rows.extend(other.into_values().map(|e| Row {
            here: None,
            there: Some(e),
            status: Status::There,
        }));
        rows.sort_by_key(|r| r.status);
        Ok(Self {
            rows,
            peer: escaped(peer.as_os_str()),
            selected: 0,
            differences: false,
        })
    }
    fn visible(&self) -> &[Row] {
        // Status is the primary sort key; same-size files and shared
        // non-regular entries are the final groups, never asserted equal.
        if self.differences {
            &self.rows[..self.rows.partition_point(|r| r.status < Status::SameSize)]
        } else {
            &self.rows
        }
    }
    fn missing(&self, app: &App) -> Vec<usize> {
        self.rows
            .iter()
            .filter(|row| row.status == Status::Here)
            .filter_map(|row| row.here)
            .filter(|&i| app.items[i].regular)
            .collect()
    }

    pub fn key(&mut self, app: &mut App, key: KeyEvent, area: Rect) -> io::Result<bool> {
        use KeyCode::*;
        if !plain(key, false) {
            return Ok(false);
        }
        let page = usize::from(area.height - 5);
        let last = self.visible().len().saturating_sub(1);
        match key.code {
            Esc | Char('q') => return Ok(true),
            Char('d') => {
                self.differences = !self.differences;
                self.selected = 0;
            }
            Char('m') => {
                let missing = self.missing(app);
                if missing.is_empty() {
                    app.message = "No missing regular files · marks unchanged".into();
                } else if Self::open(app)?.missing(app) != missing {
                    app.message = "Comparison changed · marks unchanged · compare again".into();
                } else {
                    app.marked = missing.iter().map(|&i| app.items[i].path.clone()).collect();
                    app.select(missing[0]);
                    app.message =
                        format!("{} marked · y copy → Tab focus → P review", missing.len());
                }
                return Ok(true);
            }
            Enter => {
                if let Some(i) = self.visible().get(self.selected).and_then(|row| row.here) {
                    app.check_dir()?;
                    app.items[i].check()?;
                    app.select(i);
                    return Ok(true);
                }
            }
            Home => self.selected = 0,
            End => self.selected = last,
            Up | Char('k') => self.selected = self.selected.saturating_sub(1),
            Down | Char('j') => self.selected = (self.selected + 1).min(last),
            PageUp => self.selected = self.selected.saturating_sub(page),
            PageDown => self.selected = (self.selected + page).min(last),
            _ => (),
        }
        Ok(false)
    }
    pub fn draw(&self, app: &App, frame: &mut Frame) {
        let [title, paths, columns, body, detail, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let w = usize::from(body.width);
        let wide = w >= 56;
        let left = w / 2;
        let rows = self.visible();
        let total = rows.len();
        let here = escaped(app.dir.as_os_str());
        let mode = if self.differences {
            "Differences"
        } else {
            "Compare"
        };
        let scope = if app.hidden {
            "include hidden"
        } else {
            "skip hidden"
        };
        let filter = if app.filter.is_empty() {
            String::new()
        } else {
            format!("   /{}", app.filter.escape_debug())
        };
        let heading = format!(
            " {mode}   {total} names   ·   Names & sizes only   ·   Both sides: {scope}{filter}"
        );
        frame.render_widget(
            Line::from(heading)
                .fg(theme::mint())
                .bg(theme::band())
                .bold(),
            title,
        );
        let [a, b] =
            Layout::horizontal([Constraint::Length(left as u16), Constraint::Fill(1)]).areas(paths);
        frame.render_widget(
            Line::from(format!(" Here  {}", clip(&here, left - 8, true))).fg(theme::mint()),
            a,
        );
        frame.render_widget(
            Line::from(format!(" There  {}", clip(&self.peer, w - left - 9, true)))
                .fg(theme::sky()),
            b,
        );
        let suffix = if wide { "       Here      There" } else { "" };
        let space = w - 16 - suffix.len();
        frame.render_widget(
            Line::from(format!("  {:14}{:<space$}{suffix}", "Status", "Name"))
                .bg(theme::panel())
                .fg(theme::muted())
                .bold(),
            columns,
        );
        let h = usize::from(body.height);
        let start = self
            .selected
            .saturating_sub(h / 2)
            .min(total.saturating_sub(h));
        let lines = rows.iter().skip(start).take(h).map(|row| {
            let (label, color) = row.status.label();
            let text = clip(row.name(app), space, false);
            let pad = space.saturating_sub(super::cells(&text));
            let meta = if wide {
                format!(
                    "{:pad$}{:>11}{:>11}",
                    "",
                    summary(row.here.map(|i| &app.items[i])),
                    summary(row.there.as_ref())
                )
            } else {
                String::new()
            };
            Line::from(vec![
                Span::raw(format!(" {label:14}")).fg(color).bold(),
                Span::raw(text),
                Span::raw(meta).fg(theme::muted()),
            ])
        });
        let mut state =
            ListState::default().with_selected((total > 0).then_some(self.selected - start));
        frame.render_stateful_widget(
            List::new(lines)
                .highlight_symbol("›")
                .highlight_style(theme::focus()),
            body,
            &mut state,
        );
        let empty = if self.differences {
            "No differences in scope"
        } else {
            "No visible names"
        };
        let name = rows.get(self.selected).map_or(empty, |row| row.name(app));
        frame.render_widget(
            ratatui::widgets::Paragraph::new(format!(" {name}"))
                .bg(theme::band())
                .fg(theme::ink()),
            detail,
        );
        let action = if self.differences {
            "d show all"
        } else {
            "d differences"
        };
        let hints = if w >= 76 {
            format!(
                "{action}  m replace marks: {} here-only files  Enter locate here  Esc back",
                self.missing(app).len()
            )
        } else if w >= 48 {
            format!("{action}  m replace marks  Esc back")
        } else {
            "d diff  m mark  Esc back".into()
        };
        super::layout::key_hints(frame, keys, &hints);
    }
}
