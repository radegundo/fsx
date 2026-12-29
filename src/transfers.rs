//! Foreground transfers: plan first, then (only on a visible y) run.
//! No work survives return to Browse. The legacy one-shot p is independent.
mod tree;

use crate::{
    fsx_func::{App, Mode},
    session::Session,
};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Rect},
    style::Stylize,
    widgets::Paragraph,
};
use rustix::fs::{RenameFlags, renameat_with};
use std::{
    collections::{HashSet, VecDeque},
    ffi::{OsStr, OsString},
    io,
    path::Path,
    time::{Duration, Instant},
};
use tree::{Anchor, Node, ReviewWatch, context, occupied};

// ASCII review rows make cell counts exact, including controls, ambiguous
// Unicode widths, invalid bytes, quotes, and literal backslashes.
fn quoted(name: &OsStr) -> String {
    let escaped: String = name
        .as_encoded_bytes()
        .escape_ascii()
        .map(char::from)
        .collect();
    format!("\"{escaped}\"")
}

#[derive(Default)]
pub struct Transfers {
    plan: Option<Plan>,
    history: VecDeque<String>,
    scroll: Option<usize>,
}

struct Plan {
    operation: Operation,
    from: Anchor,
    to: Anchor,
    rows: Vec<Row>,
    cursor: usize,
    directories: HashSet<(u64, u64)>,
    watch: ReviewWatch,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Operation {
    Copy,
    Move,
    Duplicate,
}

impl Operation {
    fn check_devices(self, from: u64, to: u64) -> io::Result<()> {
        if self == Operation::Move && from != to {
            return Err(io::Error::other("cross-device move refused"));
        }
        Ok(())
    }
}

struct Row {
    source: Node,
    choice: Choice,
}

enum Choice {
    Conflict,
    Skip,
    Keep(OsString),
    Original,
}

impl Row {
    fn target(&self) -> Option<&OsStr> {
        match &self.choice {
            Choice::Keep(name) => Some(name),
            Choice::Original => Some(&self.source.name),
            _ => None,
        }
    }

    fn label(&self) -> String {
        let name = quoted(&self.source.name);
        match &self.choice {
            Choice::Conflict => format!("CONFLICT {name}"),
            Choice::Skip => format!("SKIP {name}"),
            Choice::Keep(new) => format!("{name} -> {}", quoted(new)),
            Choice::Original => format!("{name} -> {name}"),
        }
    }
}

impl Plan {
    fn prepare(app: &App, duplicate: bool, pulse: &mut Pulse) -> io::Result<Self> {
        app.check_dir()?;
        let (operation, items, source) = if duplicate {
            let item = app
                .current()
                .ok_or_else(|| io::Error::other("nothing to duplicate"))?;
            (
                Operation::Duplicate,
                std::slice::from_ref(item),
                &app.directory,
            )
        } else {
            let clip = app
                .clipboard
                .as_ref()
                .ok_or_else(|| io::Error::other("clipboard empty"))?;
            (
                if clip.cut {
                    Operation::Move
                } else {
                    Operation::Copy
                },
                clip.items.as_slice(),
                &clip.source,
            )
        };
        if items.is_empty() || items.len() > 256 {
            return Err(io::Error::other("select 1 to 256 items"));
        }
        let parent = items[0]
            .path
            .parent()
            .ok_or_else(|| io::Error::other("no source parent"))?;
        let mut plan = Plan {
            operation,
            from: Anchor {
                path: parent.into(),
                file: source.try_clone()?,
            },
            to: Anchor {
                path: app.dir.clone(),
                file: app.directory.try_clone()?,
            },
            rows: Vec::new(),
            cursor: 0,
            directories: HashSet::new(),
            watch: ReviewWatch::new()?,
        };
        plan.check_dirs()?;
        let target_device = rustix::fs::fstat(&plan.to.file)?.st_dev;
        let mut seen = HashSet::new();
        for entry in items {
            let name = entry
                .path
                .file_name()
                .ok_or_else(|| io::Error::other("missing source name"))?;
            if entry.path.parent() != Some(parent) {
                return Err(io::Error::other("mixed source parents"));
            }
            entry.check()?;
            let node = Node::scan(&plan.from.file, name, 0, pulse, &plan.watch)
                .map_err(|e| context(name, e))?;
            entry.check()?;
            operation.check_devices(node.id().0, target_device)?;
            if operation == Operation::Move && !seen.insert(node.id()) {
                return Err(io::Error::other("hard-link aliases: move one at a time"));
            }
            let choice = if occupied(&plan.to.file, name)? {
                Choice::Conflict
            } else {
                Choice::Original
            };
            plan.rows.push(Row {
                source: node,
                choice,
            });
        }
        for row in &plan.rows {
            row.source.index(&seen, &mut plan.directories)?;
        }
        plan.check_dirs()?;
        if duplicate {
            plan.keep_both(pulse)?;
        }
        plan.totals()?;
        plan.watch.check()?;
        plan.cursor = plan
            .rows
            .iter()
            .position(|r| matches!(r.choice, Choice::Conflict))
            .unwrap_or(0);
        Ok(plan)
    }

    fn check_dirs(&self) -> io::Result<()> {
        let src = self.from.check(&HashSet::new())?;
        let dst = self.to.check(&self.directories)?;
        if (src == dst) != (self.operation == Operation::Duplicate) {
            return Err(io::Error::other("same folder: use C to duplicate"));
        }
        self.operation.check_devices(src.0, dst.0)
    }

    fn keep_both(&mut self, pulse: &mut Pulse) -> io::Result<()> {
        let row = &self.rows[self.cursor];
        let path = Path::new(&row.source.name);
        let mut reserved = HashSet::new();
        for r in &self.rows {
            reserved.insert(r.source.name.as_os_str());
            if let Some(target) = r.target() {
                reserved.insert(target);
            }
        }
        for i in 1..=4096 {
            pulse.tick(false)?;
            let mut name = path.file_stem().unwrap_or(path.as_os_str()).to_owned();
            name.push("-copy");
            if i > 1 {
                name.push(format!("-{i}"));
            }
            if let Some(ext) = path.extension() {
                name.push(".");
                name.push(ext);
            }
            if !reserved.contains(name.as_os_str()) && !occupied(&self.to.file, &name)? {
                self.rows[self.cursor].choice = Choice::Keep(name);
                return pulse.tick(true);
            }
        }
        Err(io::Error::other("no free copy name in 4096 attempts"))
    }

    fn totals(&self) -> io::Result<(usize, u64)> {
        let mut count = 0;
        let mut bytes = 0u64;
        for row in &self.rows {
            if !matches!(row.choice, Choice::Skip) {
                count += 1;
                bytes = bytes
                    .checked_add(row.source.bytes)
                    .ok_or_else(|| io::Error::other("byte overflow"))?;
            }
        }
        Ok((count, bytes))
    }

    fn ready(&self) -> bool {
        !self
            .rows
            .iter()
            .any(|r| matches!(r.choice, Choice::Conflict))
    }

    fn description(&self) -> String {
        let (items, bytes) = self.totals().expect("bounded on preparation");
        let mut text = format!(
            "{:?} | {items} {} | {bytes} bytes | {} skipped\nFrom: {}\nInto: {}",
            self.operation,
            if items == 1 { "item" } else { "items" },
            self.rows.len() - items,
            quoted(self.from.path.as_os_str()),
            quoted(self.to.path.as_os_str())
        );
        for (i, row) in self.rows.iter().enumerate() {
            text.push_str(if i == self.cursor { "\n> " } else { "\n  " });
            text.push_str(&row.label());
        }
        text
    }

    fn execute(&self, pulse: &mut Pulse) -> io::Result<()> {
        self.check_dirs()?;
        pulse.phase = "Checking";
        if self.operation != Operation::Move {
            pulse.buffer.resize(128 * 1024, 0);
        }
        (pulse.total, pulse.size) = self.totals()?;
        pulse.tick(true)?;
        for row in &self.rows {
            if let Some(name) = row.target() {
                if occupied(&self.to.file, name)? {
                    return Err(io::Error::other(format!(
                        "target appeared: {}",
                        quoted(name)
                    )));
                }
                row.source
                    .walk(&self.from.file, None, pulse)
                    .map_err(|e| context(&row.source.name, e))?;
            }
        }
        // Apply the guard to the entire review (including skipped conflicts)
        // before any writes. Our own moves can generate subsequent events.
        self.watch.check()?;
        let moving = self.operation == Operation::Move;
        pulse.phase = if moving { "Moving" } else { "Copying" };
        for row in &self.rows {
            let Some(name) = row.target() else { continue };
            pulse.current = row.label();
            pulse.tick(pulse.done == 0)?;
            self.check_dirs()?;
            let from = &self.from.file;
            let to = &self.to.file;
            if moving {
                row.source
                    .walk(from, None, pulse)
                    .map_err(|e| context(&row.source.name, e))?;
                self.check_dirs()?;
                pulse.tick(false)?;
                row.source.check(from)?;
                renameat_with(from, &row.source.name, to, name, RenameFlags::NOREPLACE)
                    .map_err(|e| context(name, e.into()))?;
                pulse.bytes += row.source.bytes;
            } else {
                row.source
                    .walk(from, Some((to, name)), pulse)
                    .map_err(|e| context(name, e))?;
            }
            pulse.done += 1;
            self.check_dirs()?;
        }
        Ok(())
    }
}

// Pump the terminal cooperatively on the calling thread, never from draw.
// Individual blocking syscalls (e.g. fsync) are not interruptible here.
struct Pulse<'a> {
    terminal: &'a mut DefaultTerminal,
    session: &'a Session,
    phase: &'static str,
    current: String,
    nodes: usize,
    done: usize,
    total: usize,
    bytes: u64,
    size: u64,
    buffer: Vec<u8>,
    quit: bool,
    poll: Instant,
    redraw: Instant,
}

impl<'a> Pulse<'a> {
    fn new(terminal: &'a mut DefaultTerminal, session: &'a Session) -> Self {
        Self {
            terminal,
            session,
            phase: "Scanning",
            current: String::new(),
            nodes: 0,
            done: 0,
            total: 0,
            bytes: 0,
            size: 0,
            buffer: Vec::new(),
            quit: false,
            poll: Instant::now(),
            redraw: Instant::now(),
        }
    }

    fn tick(&mut self, force: bool) -> io::Result<()> {
        let now = Instant::now();
        if self.session.stopping() {
            self.quit = true;
            return Err(io::Error::other("Cancelled"));
        }
        if !force && now < self.poll {
            return Ok(());
        }
        self.poll = now + Duration::from_millis(8);
        // Consume queued input here; never turn a keystroke during a scan
        // into a confirmation on the next screen.
        while event::poll(Duration::ZERO)? {
            match event::read()? {
                Event::Key(key) if quit(key) => self.quit = true,
                Event::Key(key) if key.code == KeyCode::Esc => (),
                Event::Resize(..) | Event::Paste(_) => (),
                _ => continue,
            }
            return Err(io::Error::other("Cancelled"));
        }
        if force || now >= self.redraw {
            self.redraw = now + Duration::from_millis(60);
            let text = format!(
                "{} | {} entries\n{}/{} items | {}/{} bytes\n{}",
                self.phase, self.nodes, self.done, self.total, self.bytes, self.size, self.current
            );
            self.terminal
                .draw(|frame| panel(frame, "Transfer progress", &text, "Esc cancel | q quit", 0))?;
        }
        Ok(())
    }
}

fn lines(text: &str, width: u16) -> Vec<&str> {
    debug_assert!(text.is_ascii());
    text.lines()
        .flat_map(|line| {
            line.as_bytes()
                .chunks(usize::from(width.max(1)))
                .map(|chunk| std::str::from_utf8(chunk).unwrap())
        })
        .collect()
}

fn fits(plan: &Plan, area: Rect) -> bool {
    area.width >= 48 && lines(&plan.description(), area.width).len() + 2 <= usize::from(area.height)
}

fn panel(frame: &mut Frame, title: &str, text: &str, keys: &str, offset: usize) {
    let area = frame.area();
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    let wrapped = lines(text, area.width);
    let n = usize::from(body.height);
    let start = offset.min(wrapped.len().saturating_sub(n));
    frame.render_widget(
        Paragraph::new(title)
            .fg(crate::theme::inverse())
            .bg(crate::theme::mint()),
        header,
    );
    frame.render_widget(
        Paragraph::new(
            wrapped[start..]
                .iter()
                .take(n)
                .copied()
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        body,
    );
    frame.render_widget(
        Paragraph::new(keys)
            .fg(crate::theme::ink())
            .bg(crate::theme::band()),
        footer,
    );
}

impl Transfers {
    pub fn active(&self) -> bool {
        self.plan.is_some() || self.scroll.is_some()
    }

    fn log(&mut self, text: String) {
        self.history.push_front(text);
        self.history.truncate(32);
        while self.history.len() > 1
            && self.history.iter().map(String::len).sum::<usize>() > 1024 * 1024
        {
            self.history.pop_back();
        }
    }

    fn history_text(&self) -> String {
        if self.history.is_empty() {
            return "No transfers this session".into();
        }
        self.history
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n---\n")
    }

    pub fn draw(&self, frame: &mut Frame) {
        if let Some(plan) = &self.plan {
            if !fits(plan, frame.area()) {
                panel(
                    frame,
                    "Transfer review",
                    "Blocked: targets do not fit.\nEnlarge and reopen or select fewer items.",
                    "Esc cancel",
                    0,
                );
                return;
            }
            let keys = match (plan.ready(), &plan.rows[plan.cursor].choice) {
                (true, _) if plan.operation == Operation::Duplicate => "y run | Esc cancel",
                (true, Choice::Original) => "y run | j/k select | Esc cancel",
                (false, Choice::Original) => "j/k select a conflict | Esc cancel",
                (true, _) => "y run | j/k select | s skip | b both | Esc back",
                (false, _) => "j/k select | s skip | b keep both | Esc cancel",
            };
            panel(frame, "Transfer review", &plan.description(), keys, 0);
        } else if let Some(offset) = self.scroll {
            panel(
                frame,
                "Transfer history",
                &self.history_text(),
                "j/k scroll | Esc close",
                offset,
            );
        }
    }
}

fn plain(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press && key.modifiers.is_empty()
}

pub fn shortcut(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind == KeyEventKind::Press
        && key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
        && matches!(key.code, KeyCode::Char('P' | 'C' | 'J')))
}

fn quit(key: KeyEvent) -> bool {
    (plain(key) && key.code == KeyCode::Char('q'))
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
}

impl App {
    fn transfer_status(&mut self, message: String, detail: &str) {
        self.transfers
            .log(format!("{}\n{detail}", message.escape_default()));
        self.message = message;
    }

    // Called before Browse dispatch. While active even non-key events belong
    // here, so pasted text or resize cannot leave an armed confirmation.
    pub fn transfer_event(
        &mut self,
        event: Event,
        area: Rect,
        terminal: &mut DefaultTerminal,
        session: &Session,
    ) -> io::Result<bool> {
        if matches!(event, Event::Key(key) if quit(key)) {
            return Ok(true);
        }
        if let Some(offset) = self.transfers.scroll {
            let max = lines(&self.transfers.history_text(), area.width)
                .len()
                .saturating_sub(usize::from(area.height.saturating_sub(2)));
            self.transfers.scroll = match event {
                Event::Key(key) if plain(key) => match key.code {
                    KeyCode::Down | KeyCode::Char('j') => Some((offset + 1).min(max)),
                    KeyCode::Up | KeyCode::Char('k') => Some(offset.saturating_sub(1)),
                    KeyCode::Esc => None,
                    _ => Some(offset),
                },
                _ => Some(offset.min(max)),
            };
            return Ok(false);
        }
        let visible = !crate::compact(area) && terminal.size()? == area.as_size();
        let mut pulse = Pulse::new(terminal, session);
        if let Some(mut plan) = self.transfers.plan.take() {
            let code = match event {
                Event::Key(key) if visible && fits(&plan, area) && plain(key) => key.code,
                _ => KeyCode::Esc,
            };
            match code {
                KeyCode::Char('y') if plan.ready() => self.run_plan(plan, &mut pulse),
                KeyCode::Char('s' | 'b' | 'j' | 'k') | KeyCode::Down | KeyCode::Up => {
                    let len = plan.rows.len();
                    match code {
                        KeyCode::Char('j') | KeyCode::Down => plan.cursor = (plan.cursor + 1) % len,
                        KeyCode::Char('k') | KeyCode::Up => {
                            plan.cursor = (plan.cursor + len - 1) % len
                        }
                        _ => {
                            if plan.operation != Operation::Duplicate
                                && !matches!(plan.rows[plan.cursor].choice, Choice::Original)
                            {
                                if code == KeyCode::Char('s') {
                                    plan.rows[plan.cursor].choice = Choice::Skip;
                                } else if let Err(e) = plan.keep_both(&mut pulse) {
                                    self.transfer_status(
                                        format!("Transfer stopped: {e}"),
                                        &plan.description(),
                                    );
                                    return Ok(pulse.quit);
                                }
                                if let Some(i) = plan
                                    .rows
                                    .iter()
                                    .position(|r| matches!(r.choice, Choice::Conflict))
                                {
                                    plan.cursor = i;
                                }
                            }
                        }
                    }
                    self.transfers.plan = Some(plan);
                }
                _ => self.transfer_status("Cancelled before transfer".into(), &plan.description()),
            }
        } else if visible && matches!(self.mode, Mode::Browse) && shortcut(&event) {
            let Event::Key(key) = event else {
                unreachable!()
            };
            if key.code == KeyCode::Char('J') {
                self.transfers.scroll = Some(0);
            } else {
                let duplicate = key.code == KeyCode::Char('C');
                let ready = Plan::prepare(self, duplicate, &mut pulse).and_then(|plan| {
                    pulse.tick(true)?;
                    Ok(plan)
                });
                match ready {
                    Ok(plan) => self.transfers.plan = Some(plan),
                    Err(e) => self.transfer_status(
                        format!("Transfer stopped: {e}"),
                        &quoted(self.dir.as_os_str()),
                    ),
                }
            }
        }
        Ok(pulse.quit)
    }

    fn run_plan(&mut self, plan: Plan, pulse: &mut Pulse) {
        let verb = match plan.operation {
            Operation::Move => "Moved",
            Operation::Copy => "Copied",
            Operation::Duplicate => "Duplicated",
        };
        let (total, size) = plan.totals().expect("bounded on preparation");
        let result = plan.execute(pulse);
        let mut status = format!(
            "{verb} {}/{} | {} skipped | {}/{} bytes",
            pulse.done,
            total,
            plan.rows.len() - total,
            pulse.bytes,
            size
        );
        if let Err(e) = result {
            status = format!("Stopped (J log) | {status} | {e} | check partial output");
        }
        if plan.operation != Operation::Duplicate {
            // Retain original snapshots for failed and pending transfers only.
            // Never silently re-stage a fresh entry occupying an old path.
            if let Some(clip) = &mut self.clipboard {
                clip.items = clip
                    .items
                    .drain(..)
                    .zip(&plan.rows)
                    .filter(|(_, row)| row.target().is_some())
                    .skip(pulse.done)
                    .map(|(entry, _)| entry)
                    .collect();
                if clip.items.is_empty() {
                    self.clipboard = None;
                }
            }
        }
        if !pulse.quit && total > 0 {
            let refreshed = self.check_dir().and_then(|_| {
                if let Some(first) = plan
                    .rows
                    .iter()
                    .find_map(Row::target)
                    .filter(|_| pulse.done > 0)
                {
                    self.reveal(
                        &self.dir.join(first),
                        first.as_encoded_bytes().starts_with(b"."),
                    )
                } else {
                    self.refresh(self.hidden)
                }
            });
            if let Err(e) = refreshed {
                status.push_str(&format!(" | refresh failed: {e}"));
            }
        }
        self.transfer_status(status, &plan.description());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_requires_one_device() {
        assert!(Operation::Move.check_devices(10, 11).is_err());
        assert!(Operation::Move.check_devices(10, 10).is_ok());
        assert!(Operation::Copy.check_devices(10, 11).is_ok());
    }

    #[test]
    fn only_plain_presses_confirm() {
        let mut y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(plain(y));
        for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
            y.kind = kind;
            assert!(!plain(y));
        }
        for modifier in [
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
        ] {
            assert!(!plain(KeyEvent::new(KeyCode::Char('y'), modifier)));
        }
        let mut open = KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT);
        assert!(shortcut(&Event::Key(open)));
        open.kind = KeyEventKind::Repeat;
        assert!(!shortcut(&Event::Key(open)));
    }
}
