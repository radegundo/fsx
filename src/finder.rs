//! Modal recursive search. The Browse snapshot stays untouched until reveal.
mod query;
mod scan;

use crate::{
    fsx_func::{App, escaped},
    tail,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use query::Query;
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
};
use scan::{Counts, Hit, Job};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Finder {
    text: bool,
    input: String,
    exact: bool,
    pending: Option<Instant>,
    job: Option<Job>,
    hits: Vec<Hit>,
    selected: usize,
    counts: Counts,
    notice: String,
    failure: Option<String>,
}

impl Finder {
    pub fn new(text: bool) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    fn restart(&mut self) {
        self.job = None;
        self.counts = Counts::default();
        self.hits.clear();
        self.selected = 0;
        self.notice.clear();
        self.failure = None;
        self.pending = (!self.input.is_empty()).then(|| Instant::now() + Duration::from_millis(70));
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.job.is_some()
    }

    fn tick(&mut self, app: &App) {
        if self.pending.is_some_and(|t| Instant::now() >= t) {
            self.pending = None;
            let query = Query::new(&self.input, self.text, self.exact);
            match Job::start(app, query) {
                Ok(job) => self.job = Some(job),
                Err(e) => self.failure = Some(format!("Search error: {e}")),
            }
        }
        if let Some(job) = &mut self.job {
            match job.tick(&mut self.hits, &mut self.counts) {
                Ok(false) => (),
                Ok(true) => self.job = None,
                Err(e) => {
                    self.job = None;
                    self.failure = Some(format!("Search error: {e}"));
                }
            }
        }
    }

    // True closes the modal. Never dispatch any key to Browse from here.
    fn key(&mut self, app: &mut App, key: KeyEvent, area: Rect) -> bool {
        use KeyCode::*;
        if key.kind != KeyEventKind::Press || !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return false;
        }
        if key.code == Esc {
            return true;
        }
        if crate::compact(area) {
            return false;
        }
        let previous = self.selected;
        let last = self.hits.len().saturating_sub(1);
        let page = usize::from(area.height - 4);
        match key.code {
            Enter if key.modifiers.is_empty() => {
                if let Some(hit) = self.hits.get(self.selected) {
                    match hit.reveal(app) {
                        Ok(()) => return true,
                        Err(e) => {
                            use std::io::ErrorKind::{FileTooLarge, PermissionDenied};
                            let reason = if matches!(e.kind(), FileTooLarge | PermissionDenied) {
                                "Reveal blocked"
                            } else {
                                "Stale hit"
                            };
                            self.notice = format!("{reason} · F5 retry: {e}");
                        }
                    }
                }
            }
            Down => self.selected = (self.selected + 1).min(last),
            Up => self.selected = self.selected.saturating_sub(1),
            PageDown => self.selected = (self.selected + page).min(last),
            PageUp => self.selected = self.selected.saturating_sub(page),
            Home => self.selected = 0,
            End => self.selected = last,
            Tab => {
                self.exact = !self.exact;
                self.restart();
            }
            F(5) => self.restart(),
            Backspace => {
                self.input.pop();
                self.restart();
            }
            Char(ch) if !ch.is_control() => {
                if self.input.len() + ch.len_utf8() <= 128 {
                    self.input.push(ch);
                    self.restart();
                } else {
                    self.notice = "Query limit: 128 bytes".into();
                }
            }
            _ => (),
        }
        if previous != self.selected {
            self.notice.clear();
        }
        false
    }

    fn status(&self) -> String {
        if self.input.is_empty() {
            return if self.text {
                "Type literal text or Esc"
            } else {
                "Type a name · * wildcard"
            }
            .into();
        }
        let state = if self.busy() {
            "Scanning".to_owned()
        } else if self.failure.is_some() {
            "Stopped".to_owned()
        } else if let Some(limit) = self.counts.limit {
            format!("Limit: {limit}")
        } else {
            "Done".to_owned()
        };
        let count = self.hits.len();
        let suffix = if count == 1 { "" } else { "s" };
        let pos = if count == 0 {
            String::new()
        } else {
            format!(" · {}/{}", self.selected + 1, count)
        };
        format!(
            "{state} · {count} hit{suffix} · {} seen{pos}",
            self.counts.seen
        )
    }

    pub fn render(&self, frame: &mut Frame, hidden: bool) {
        let area = frame.area();
        if crate::compact(area) {
            frame.render_widget("Resize · Esc cancel", area);
            return;
        }
        let row = |i| Rect::new(area.x, area.y + i, area.width, 1);
        let kind = if self.text { "text" } else { "name" };
        let case = if self.exact { "exact" } else { "fold" };
        let scope = if hidden { "all" } else { "visible" };
        let prefix = if area.width < 42 {
            format!("Find {kind} {case} › ")
        } else {
            format!(" Find {kind} · {case} · {scope} › ")
        };
        let query = format!("{}▏", escaped(self.input.as_ref()));
        let width = area
            .width
            .saturating_sub(Line::from(prefix.as_str()).width() as u16);
        frame.render_widget(
            Line::from(vec![prefix.bold(), tail(&query, width).into()])
                .fg(crate::theme::inverse())
                .bg(crate::theme::mint()),
            row(0),
        );

        frame.render_widget(Line::from(self.status()).fg(crate::theme::mint()), row(1));

        let height = usize::from(area.height - 4);
        let start = (self.selected + 1).saturating_sub(height);
        for (i, hit) in self.hits.iter().skip(start).take(height).enumerate() {
            let active = self.selected == start + i;
            let [before, found, after] = &hit.parts;
            let space = area.width - 2;
            let keep = Line::from(found.as_str())
                .width()
                .min(usize::from(space / 2)) as u16;
            let available = space - keep;
            let prefix = if self.text {
                // Even on narrow screens retain the line number and part
                // of the name before spending columns on earlier text.
                let label_width = Line::from(hit.label.as_str())
                    .width()
                    .min(usize::from(available)) as u16;
                let context = (Line::from(before.as_str()).width() as u16)
                    .min((available - label_width).max(available / 2));
                tail(&hit.label, available - context) + &tail(before, context)
            } else {
                tail(&format!("{}{before}", hit.label), available)
            };
            let mut line = Line::from(vec![
                Span::raw(if active { "› " } else { "  " }),
                Span::raw(prefix),
                found
                    .as_str()
                    .fg(crate::theme::inverse())
                    .bg(crate::theme::gold())
                    .bold(),
                Span::raw(after.as_str()),
            ]);
            if active {
                line = line.style(crate::theme::parked());
            }
            frame.render_widget(line, row(i as u16 + 2));
        }
        let c = self.counts;
        let mut skips = String::new();
        for (reason, n) in [
            ("errors", c.errors),
            ("large", c.large),
            ("binary", c.binary),
            ("link", c.links),
            ("special", c.special),
            ("hidden", c.hidden),
            ("depth", c.depth),
        ] {
            if n > 0 {
                skips.push_str(&format!(" {reason}:{n}"));
            }
        }
        let info = if let Some(error) = &self.failure {
            Line::from(error.as_str()).fg(crate::theme::danger())
        } else if !self.notice.is_empty() {
            Line::from(self.notice.as_str()).fg(crate::theme::danger())
        } else if skips.is_empty() {
            Line::from("Skip: none").fg(crate::theme::muted())
        } else {
            Line::from(format!("Skip:{skips}")).fg(crate::theme::gold())
        };
        frame.render_widget(info, row(area.height - 2));
        let hints = if area.width >= 55 {
            " ↑↓ move  Tab case  Enter reveal  Esc cancel  F5 retry"
        } else {
            "↑↓ Tab case ↵ reveal Esc"
        };
        frame.render_widget(
            Line::from(hints)
                .fg(crate::theme::ink())
                .bg(crate::theme::band()),
            row(area.height - 1),
        );
    }
}

impl App {
    pub fn finder_tick(&mut self) -> bool {
        let Some(mut finder) = self.finder.take() else {
            return false;
        };
        finder.tick(self);
        let busy = finder.busy();
        self.finder = Some(finder);
        busy
    }

    pub fn finder_key(&mut self, key: KeyEvent, area: Rect) {
        if let Some(mut finder) = self.finder.take() {
            if !finder.key(self, key, area) {
                self.finder = Some(finder);
            }
        }
    }
}
