use super::{boundaries, cells, clip};
use crate::fsx_func::{App, Input};
use crossterm::event::KeyCode;
use ratatui::{Frame, layout::Rect, style::Stylize, text::Line};
use std::{fs, io, path::Path};

const INPUT_LIMIT: usize = 4096;
const SCAN_LIMIT: usize = 4096;

#[derive(Default)]
pub struct Editor {
    // Always a byte offset at a displayed grapheme boundary.
    cursor: usize,
    notice: String,
}

impl App {
    pub fn edit_prompt(&mut self, input: Input, text: &mut String, key: KeyCode) {
        if matches!((input, key), (Input::Jump, KeyCode::Tab)) {
            if let Err(e) = self
                .check_dir()
                .and_then(|_| self.commands.editor.complete(text, &self.dir, self.hidden))
            {
                self.commands.editor.notice = format!("Tab: {e}");
            }
        } else {
            self.commands.editor.edit(text, key);
        }
    }
}

impl Editor {
    fn replace(&mut self, text: &mut String, range: std::ops::Range<usize>, value: &str) -> bool {
        if text.len() - range.len() + value.len() > INPUT_LIMIT {
            self.notice = "Input limit: 4096 bytes".into();
            return false;
        }
        let next = range.start + value.len();
        text.replace_range(range, value);
        // Joining the halves can itself create a new grapheme.
        let ends = boundaries(text);
        self.cursor = ends[ends.partition_point(|&i| i < next)];
        true
    }

    pub(super) fn edit(&mut self, text: &mut String, key: KeyCode) -> bool {
        use KeyCode::*;
        self.notice.clear();
        let ends = boundaries(text);
        let i = ends.partition_point(|&pos| pos < self.cursor);
        let prev = ends[i.saturating_sub(1)];
        let next = ends[(i + 1).min(ends.len() - 1)];
        match key {
            Home => self.cursor = 0,
            End => self.cursor = text.len(),
            Left => self.cursor = prev,
            Right => self.cursor = next,
            Backspace => return self.replace(text, prev..self.cursor, ""),
            Delete => return self.replace(text, self.cursor..next, ""),
            Char(ch) if !ch.is_control() => {
                return self.replace(text, self.cursor..self.cursor, &ch.to_string());
            }
            _ => (),
        }
        false
    }

    fn complete(&mut self, text: &mut String, base: &Path, hidden: bool) -> io::Result<()> {
        let (before, after) = text.split_at(self.cursor);
        if !after.is_empty() && !after.starts_with('/') {
            return Err(io::Error::other("Move to end of name"));
        }
        let start = before.rfind('/').map_or(0, |i| i + 1);
        let prefix = &before[start..];
        let mut common = String::new();
        let mut count = 0;
        for (i, entry) in fs::read_dir(base.join(&before[..start]))?.enumerate() {
            if i == SCAN_LIMIT {
                return Err(io::Error::other("Too many entries"));
            }
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name.starts_with(prefix)
                || name.chars().any(char::is_control)
                || (!hidden && !prefix.starts_with('.') && name.starts_with('.'))
                || !entry.file_type()?.is_dir()
            {
                continue;
            }
            if count == 0 {
                common = name;
            } else {
                let bytes = common
                    .chars()
                    .zip(name.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(c, _)| c.len_utf8())
                    .sum();
                common.truncate(bytes);
            }
            count += 1;
        }
        let mut end = self.cursor;
        self.notice = match count {
            0 => return Err(io::Error::other("No matching directory")),
            1 => {
                if after.starts_with('/') {
                    end += 1;
                }
                common.push('/');
                String::new()
            }
            _ => format!("{count} matches · type more"),
        };
        self.replace(text, start..end, &common);
        Ok(())
    }

    pub(super) fn draw(&self, text: &str, frame: &mut Frame, area: Rect, label: &str) {
        let title = format!(" {label}: ");
        let available = usize::from(area.width).saturating_sub(title.len() + 1);
        let (left, right) = text.split_at(self.cursor);
        let left = left.escape_debug().to_string();
        let right = right.escape_debug().to_string();
        let right_room = cells(&right).min(available / 2);
        let left = clip(&left, available - right_room, true);
        let right = clip(&right, available - cells(&left), false);
        let line = Line::from(vec![
            title.bold(),
            left.into(),
            "▏".fg(crate::theme::gold()).bold(),
            right.into(),
        ]);
        frame.render_widget(line.fg(crate::theme::mint()), area);
    }

    pub fn render(&self, input: Input, text: &str, frame: &mut Frame, status: Rect, keys: Rect) {
        let label = match input {
            Input::Filter => "Filter",
            Input::Jump => "Go to",
            Input::File => "New file",
            Input::Folder => "New folder",
            Input::Rename => "Rename to",
        };
        self.draw(text, frame, status, label);
        let hints = if !self.notice.is_empty() {
            &self.notice
        } else if matches!(input, Input::Jump) && keys.width < 48 {
            " Tab dirs  Enter go Esc back"
        } else if matches!(input, Input::Jump) {
            " Tab complete  ←→ edit  Enter apply  Esc cancel"
        } else if keys.width < 56 {
            " ←→ edit  Enter OK  Esc back"
        } else {
            " ←→ Home End  Del Backspace  Enter apply  Esc cancel"
        };
        frame.render_widget(
            Line::from(hints)
                .fg(crate::theme::ink())
                .bg(crate::theme::band()),
            keys,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_limit_does_not_split_or_partially_insert() {
        let mut editor = Editor::default();
        let mut text = "a".repeat(INPUT_LIMIT - 1);
        editor.edit(&mut text, KeyCode::End);
        assert!(!editor.edit(&mut text, KeyCode::Char('界')));
        assert_eq!(text.len(), INPUT_LIMIT - 1);
        assert!(editor.edit(&mut text, KeyCode::Char('x')));
        assert_eq!(text.len(), INPUT_LIMIT);
    }
}
