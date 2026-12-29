//! Browse-only commands. While a dialog is open, it owns all non-global keys.
mod batch;

use crate::fsx_func::App;
use batch::Batch;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{Frame, layout::Rect, style::Stylize, widgets::Paragraph};
use std::io::{self, Error};

#[derive(Default)]
pub struct State {
    dialog: Option<(Rect, Dialog)>,
    undo: Option<Batch>,
}

impl State {
    pub fn active(&self) -> bool {
        self.dialog.is_some()
    }
    pub fn editing(&self) -> bool {
        matches!(
            self.dialog,
            Some((_, Dialog::Glob(_) | Dialog::Edit { .. }))
        )
    }
    pub fn has_undo(&self) -> bool {
        self.undo.is_some()
    }
}

enum Dialog {
    Range(usize),
    Glob(String),
    Edit {
        fields: [String; 5],
        index: usize,
    },
    Review {
        // None uses the retained undo plan. Cancelling never consumes it.
        forward: Option<Box<Batch>>,
        lines: Vec<String>,
        start: usize,
        shown: bool,
    },
}

// No grapheme width estimates, bidi controls, invisible code points or
// ambiguous escapes in the destructive preview. One ASCII byte = one cell.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.escape_default())
}

fn page_size(area: Rect) -> usize {
    usize::from(area.height) - 2
}

fn review(batch: Option<Batch>, state: &State, area: Rect) -> io::Result<Dialog> {
    let lines = batch
        .as_ref()
        .or(state.undo.as_ref())
        .ok_or_else(|| Error::other("Nothing to undo"))?
        .labels();
    if lines
        .iter()
        .any(|line| line.len() > usize::from(area.width))
    {
        return Err(Error::other("widen for full names"));
    }
    Ok(Dialog::Review {
        forward: batch.map(Box::new),
        lines,
        start: 0,
        shown: false,
    })
}

impl App {
    pub fn cancel_organize(&mut self) -> bool {
        if self.organize.dialog.take().is_none() {
            return false;
        }
        self.message = "Cancelled".into();
        true
    }

    pub fn organize_key(&mut self, key: KeyEvent, area: Rect) -> bool {
        use KeyCode::*;
        let active = self.organize.dialog.is_some();
        let shifted = key.modifiers == KeyModifiers::SHIFT
            && matches!(key.code, Char(c) if active || matches!(c, '*' | 'M' | 'U'));
        if key.kind != KeyEventKind::Press || !(key.modifiers.is_empty() || shifted) {
            if matches!(self.organize.dialog, Some((_, Dialog::Review { .. }))) {
                self.cancel_organize();
            }
            return active;
        }
        let dialog = match self.organize.dialog.take() {
            Some((size, _)) if size != area || key.code == Esc => {
                self.message = "Cancelled".into();
                return true;
            }
            Some((_, dialog)) => self.advance(dialog, key, area),
            None => match key.code {
                Char('*' | 'i') => {
                    let invert = key.code == Char('i');
                    self.marked = self
                        .items
                        .iter()
                        .filter(|item| !invert || !self.marked.contains(&item.path))
                        .map(|item| item.path.clone())
                        .collect();
                    return true;
                }
                Char('m') => Ok(Some(Dialog::Glob(String::new()))),
                Char('v') => self
                    .cursor
                    .selected()
                    .map(Dialog::Range)
                    .map(Some)
                    .ok_or_else(|| Error::other("nothing to mark")),
                Char('M') => Ok(Some(Dialog::Edit {
                    fields: Default::default(),
                    index: 0,
                })),
                Char('U') => self
                    .organize
                    .undo
                    .as_ref()
                    .ok_or_else(|| Error::other("Nothing to undo"))
                    .and_then(|b| b.preflight(self))
                    .and_then(|_| review(None, &self.organize, area))
                    .map(Some),
                _ => return false,
            },
        };
        match dialog {
            Ok(Some(dialog)) => {
                if let Dialog::Range(anchor) = dialog {
                    self.message = format!("v mark from {} / Esc cancel", anchor + 1);
                }
                self.organize.dialog = Some((area, dialog));
            }
            Ok(None) => (),
            Err(e) => self.message = format!("Error: {e}"),
        }
        true
    }

    fn advance(&mut self, dialog: Dialog, key: KeyEvent, area: Rect) -> io::Result<Option<Dialog>> {
        use KeyCode::*;
        match dialog {
            Dialog::Range(anchor) => {
                match key.code {
                    Char('v') | Enter => {
                        let end = self.cursor.selected().unwrap_or(anchor);
                        self.marked.extend(
                            self.items[anchor.min(end)..=anchor.max(end)]
                                .iter()
                                .map(|e| e.path.clone()),
                        );
                        return Ok(None);
                    }
                    Down | Char('j') => self.step(true),
                    Up | Char('k') => self.step(false),
                    Home => self.select(0),
                    End => self.select(self.items.len().saturating_sub(1)),
                    _ => (),
                }
                Ok(Some(Dialog::Range(anchor)))
            }
            Dialog::Glob(mut pattern) => {
                if key.code == Enter && pattern.len() <= INPUT_LIMIT {
                    let glob = parse(&pattern)?;
                    let mut matched = 0;
                    for item in &self.items {
                        if item
                            .path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| matches_glob(&glob, s))
                        {
                            self.marked.insert(item.path.clone());
                            matched += 1;
                        }
                    }
                    self.message = format!("{} marked - {matched} matched", self.marked.len());
                    return Ok(None);
                }
                edit(&mut pattern, key.code);
                Ok(Some(Dialog::Glob(pattern)))
            }
            Dialog::Edit {
                mut fields,
                mut index,
            } => {
                match key.code {
                    code if fields[index].len() > INPUT_LIMIT => edit(&mut fields[index], code),
                    Enter => {
                        let batch = Batch::new(self, &fields)?;
                        return review(Some(batch), &self.organize, area).map(Some);
                    }
                    Tab | Down => index = (index + 1) % fields.len(),
                    Up => index = (index + fields.len() - 1) % fields.len(),
                    code => edit(&mut fields[index], code),
                }
                Ok(Some(Dialog::Edit { fields, index }))
            }
            Dialog::Review {
                forward,
                lines,
                mut start,
                shown,
            } => {
                // A key dispatched programmatically must not bypass a page.
                if !shown {
                    return Err(Error::other("review not displayed"));
                }
                let step = page_size(area);
                match key.code {
                    Char('n') | Right if start + step < lines.len() => start += step,
                    Char('k') | Left => start = start.saturating_sub(step),
                    Char('y') if key.modifiers.is_empty() && start + step >= lines.len() => {
                        let undo = forward.is_none();
                        let mut plan = match forward {
                            Some(plan) => *plan,
                            None => self.organize.undo.take().unwrap(),
                        };
                        // A slow preflight can outlive the geometry checked by the event loop.
                        let ready = plan.preflight(self).and_then(|_| {
                            if crossterm::terminal::size()? != (area.width, area.height) {
                                return Err(Error::other("resized; cancelled"));
                            }
                            Ok(())
                        });
                        if let Err(e) = ready {
                            if undo {
                                self.organize.undo = Some(plan);
                            }
                            return Err(e);
                        }
                        if plan.execute(self, undo) {
                            self.organize.undo = Some(plan);
                        }
                        return Ok(None);
                    }
                    _ => {
                        self.message = "Cancelled".into();
                        return Ok(None);
                    }
                }
                Ok(Some(Dialog::Review {
                    forward,
                    lines,
                    start,
                    shown: false,
                }))
            }
        }
    }

    pub fn draw_organize(&mut self, frame: &mut Frame) -> bool {
        let area = frame.area();
        let Some((size, dialog)) = &mut self.organize.dialog else {
            return false;
        };
        // A redraw can observe a size change before the resize event.
        if *size != area {
            if self.organize.editing() {
                self.interrupt_input(None);
            } else {
                self.cancel_organize();
            }
            return false;
        }
        let row = |y| Rect::new(area.x, area.y + y, area.width, 1);
        let last = row(area.height - 1);
        let (title, hint) = match dialog {
            Dialog::Range(_) => return false, // Keep the live list and range status visible.
            Dialog::Glob(pattern) => {
                prompt(frame, row(2), "Glob", pattern, true);
                (
                    "Mark by glob (* ? \\)".into(),
                    "Enter add marks / Esc cancel",
                )
            }
            Dialog::Edit { fields, index } => {
                let names = ["Prefix", "Suffix", "Find", "Replace", "Digits 1-9"];
                for (i, field) in fields.iter().enumerate() {
                    let active = i == *index;
                    if area.height >= 7 {
                        prompt(frame, row(i as u16 + 1), names[i], field, active);
                    } else if active {
                        prompt(frame, row(2), names[i], field, true);
                    }
                }
                ("Batch rename (stems)".into(), "Tab next  Enter view  Esc")
            }
            Dialog::Review {
                forward,
                lines,
                start,
                shown,
            } => {
                let end = (*start + page_size(area)).min(lines.len());
                for (i, line) in lines[*start..end].iter().enumerate() {
                    frame.render_widget(Paragraph::new(line.as_str()), row(i as u16 + 1));
                }
                *shown = true;
                let verb = if forward.is_some() { "Rename" } else { "Undo" };
                let title = format!("{verb} {}-{end}/{}", *start + 1, lines.len());
                let hint = if end == lines.len() {
                    "y confirm  k back  Esc stop"
                } else {
                    "n next  k back  Esc stop"
                };
                (title, hint)
            }
        };
        frame.render_widget(
            Paragraph::new(title).bold().fg(crate::theme::mint()),
            row(0),
        );
        frame.render_widget(
            Paragraph::new(hint)
                .fg(crate::theme::inverse())
                .bg(crate::theme::mint()),
            last,
        );
        true
    }
}

fn prompt(frame: &mut Frame, area: Rect, label: &str, text: &str, active: bool) {
    if text.len() > INPUT_LIMIT {
        frame.render_widget(
            Paragraph::new("Too long: Backspace or Esc").fg(crate::theme::danger()),
            area,
        );
        return;
    }
    let prefix = if active { "> " } else { "  " };
    let label = format!("{prefix}{label}: ");
    let available = usize::from(area.width) - label.len();
    let value = quoted(text);
    let shown = if value.len() > available {
        format!("...{}", &value[value.len() + 3 - available..])
    } else {
        value
    };
    let line = Paragraph::new(label + &shown);
    frame.render_widget(
        if active {
            line.fg(crate::theme::gold())
        } else {
            line
        },
        area,
    );
}

const INPUT_LIMIT: usize = 255;

fn edit(text: &mut String, code: KeyCode) {
    // Keep one overflow character. Do not silently truncate or eject the
    // user into Browse (remaining text could be interpreted as commands).
    match code {
        KeyCode::Backspace => {
            text.pop();
        }
        KeyCode::Char(ch) if !ch.is_control() && text.len() <= INPUT_LIMIT => text.push(ch),
        _ => (),
    }
}

#[derive(PartialEq)]
enum Token {
    Star,
    One,
    Literal(char),
}

fn parse(pattern: &str) -> io::Result<Vec<Token>> {
    if pattern.is_empty() {
        return Err(Error::other("empty glob"));
    }
    let mut chars = pattern.chars();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        tokens.push(match c {
            '?' => Token::One,
            '*' => Token::Star,
            '\\' => Token::Literal(
                chars
                    .next()
                    .ok_or_else(|| Error::other("unfinished escape"))?,
            ),
            _ => Token::Literal(c),
        });
    }
    Ok(tokens)
}

// Backtrack only to the most recent star; never expand a pattern into paths.
fn matches_glob(tokens: &[Token], mut name: &str) -> bool {
    let mut index = 0;
    let mut star = None;
    while let Some(c) = name.chars().next() {
        match tokens.get(index) {
            Some(Token::Star) => {
                index += 1;
                star = Some((index, name));
            }
            Some(Token::One) => {
                index += 1;
                name = &name[c.len_utf8()..];
            }
            Some(Token::Literal(ch)) if *ch == c => {
                index += 1;
                name = &name[c.len_utf8()..];
            }
            _ => match star {
                Some((resume, rest)) => {
                    let Some(next) = rest.chars().next() else {
                        return false;
                    };
                    index = resume;
                    name = &rest[next.len_utf8()..];
                    star = Some((index, name));
                }
                None => return false,
            },
        }
    }
    tokens[index..].iter().all(|t| *t == Token::Star)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, path::PathBuf, process};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(tag: &str) -> Self {
            let path = env::temp_dir().join(format!("fsx-organize-{tag}-{}", process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn partial_no_replace_retains_only_pending_undo_aliases() -> io::Result<()> {
        let temp = Fixture::new("partial");
        let dir = &temp.0;
        fs::write(dir.join("a"), b"alias")?;
        fs::hard_link(dir.join("a"), dir.join("b"))?;
        fs::hard_link(dir.join("a"), dir.join("c"))?;
        let mut app = App::new(dir.clone())?;
        app.marked.extend(app.items.iter().map(|e| e.path.clone()));
        let mut batch = Batch::new(&app, &["-", "", "", "", ""].map(String::from))?;
        // Simulate an interloper after successful preflight, without a timing race.
        fs::write(dir.join("-c"), b"conflict")?;
        assert!(batch.execute(&mut app, false));
        assert!(app.message.starts_with("Renamed 2/3"));
        assert_eq!(batch.labels(), [r#""-a" -> "a""#, r#""-b" -> "b""#]);
        assert_eq!(fs::read(dir.join("-a"))?, b"alias");
        assert_eq!(fs::read(dir.join("-b"))?, b"alias");
        assert!(!dir.join("a").exists() && !dir.join("b").exists());

        batch.preflight(&app)?;
        fs::write(dir.join("b"), b"second conflict")?;
        assert!(batch.execute(&mut app, true));
        assert!(app.message.starts_with("Undone 1/2"));
        assert_eq!(batch.labels(), [r#""-b" -> "b""#]);
        assert_eq!(fs::read(dir.join("b"))?, b"second conflict");
        assert_eq!(fs::read(dir.join("a"))?, b"alias");
        assert_eq!(fs::read(dir.join("-b"))?, b"alias");
        assert!(batch.preflight(&app).is_err());
        fs::rename(dir.join("b"), dir.join("held"))?;
        batch.preflight(&app)?;
        assert!(!batch.execute(&mut app, true));
        assert!(app.message.starts_with("Undone 1/1"));
        assert_eq!(fs::read(dir.join("held"))?, b"second conflict");
        assert_eq!(fs::read(dir.join("-c"))?, b"conflict");
        assert!(!dir.join("-a").exists() && !dir.join("-b").exists());
        for name in ["a", "b", "c"] {
            assert_eq!(fs::read(dir.join(name))?, b"alias");
        }
        Ok(())
    }

    #[test]
    fn repeat_cannot_start_or_confirm() -> io::Result<()> {
        let temp = Fixture::new("repeat");
        fs::write(temp.0.join("a"), b"original")?;
        let mut app = App::new(temp.0.clone())?;
        let area = Rect::new(0, 0, 80, 12);
        let repeat =
            |c| KeyEvent::new_with_kind(KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Repeat);
        assert!(!app.organize_key(repeat('M'), area));
        for key in [KeyCode::Char('M'), KeyCode::Char('x'), KeyCode::Enter] {
            assert!(app.organize_key(KeyEvent::new(key, KeyModifiers::NONE), area));
        }
        assert!(matches!(
            app.organize.dialog,
            Some((_, Dialog::Review { .. }))
        ));
        assert!(app.organize_key(repeat('y'), area));
        assert!(app.organize.dialog.is_none());
        for key in [
            KeyCode::Char('M'),
            KeyCode::Char('x'),
            KeyCode::Enter,
            KeyCode::Char('y'),
        ] {
            assert!(app.organize_key(KeyEvent::new(key, KeyModifiers::NONE), area));
        }
        assert!(app.message.contains("review not displayed"));
        assert_eq!(fs::read(temp.0.join("a"))?, b"original");
        assert!(!temp.0.join("xa").exists());
        Ok(())
    }
}
