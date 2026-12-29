use super::{Control, Job, ResultPage};
use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::{Rect, Size},
    style::Stylize,
    text::Line,
    widgets::Paragraph,
};
use std::{fmt::Write, fs::File, io, os::unix::fs::FileExt, sync::atomic::Ordering};

const WINDOW: u64 = 64 * 1024;
const SEARCH: u64 = 8 * 1024 * 1024;
const MAX_INPUT: usize = 256;

#[derive(Clone, Copy)]
enum Input {
    Text,
    Bytes,
    Offset,
}

pub(super) struct Reader {
    file: File,
    len: u64,
    offset: u64,
    hex: bool,
    wrap: bool,
    pan: usize,
    width: usize,
    height: usize,
    rows: Vec<(u64, String)>,
    next: u64,
    input: Option<(Input, String)>,
    input_full: bool,
    needle: Vec<u8>,
    hit: bool,
    resume: Option<(bool, u64)>,
    message: String,
}

impl Reader {
    pub(super) fn new(file: File, len: u64) -> Self {
        Self {
            file,
            len,
            offset: 0,
            hex: false,
            wrap: true,
            pan: 0,
            width: 0,
            height: 0,
            rows: vec![],
            next: 0,
            input: None,
            input_full: false,
            needle: vec![],
            hit: false,
            resume: None,
            message: String::new(),
        }
    }

    pub(super) fn title(&self) -> &'static str {
        if self.hex {
            "Viewer · Hex"
        } else if self.wrap {
            "Viewer · Text wrap"
        } else {
            "Viewer · Text nowrap"
        }
    }

    pub(super) fn resize(&mut self, size: Size) -> io::Result<()> {
        self.width = usize::from(size.width).clamp(28, 512);
        self.height = usize::from(size.height.saturating_sub(3)).clamp(1, 256);
        self.page()
    }

    fn columns(&self) -> usize {
        match self.width {
            84.. => 16,
            52.. => 8,
            36.. => 4,
            _ => 2,
        }
    }

    fn page(&mut self) -> io::Result<()> {
        self.rows.clear();
        let limit = if self.hex {
            (self.columns() * self.height) as u64
        } else {
            WINDOW + 4 // allow the final UTF-8 scalar to complete
        };
        let data = read(&self.file, self.offset, (self.len - self.offset).min(limit))?;
        self.next = if self.hex {
            let mut start = self.offset;
            for bytes in data.chunks(self.columns()).take(self.height) {
                let mut row = format!("{start:08x}  ");
                for b in bytes {
                    let _ = write!(row, "{b:02x} ");
                }
                row.push_str(&"   ".repeat(self.columns() - bytes.len()));
                row.push(' ');
                row.extend(bytes.iter().map(|b| {
                    if b.is_ascii_graphic() || *b == b' ' {
                        *b as char
                    } else {
                        '.'
                    }
                }));
                self.rows.push((start, row));
                start += bytes.len() as u64;
            }
            start
        } else {
            text_rows(
                &data,
                self.offset,
                self.wrap.then_some(self.width),
                self.height,
                &mut self.rows,
            )
        };
        Ok(())
    }

    // Find previous row starts in one bounded window, never from byte zero
    // of an arbitrarily large file. The first partial line can reflow.
    fn before(&self, end: u64, count: usize) -> io::Result<u64> {
        if self.hex {
            return Ok(end.saturating_sub((self.columns() * count) as u64));
        }
        // For a line longer than the look-behind, align the window to
        // whole rows rather than stepping up by WINDOW % width bytes.
        let stride = if self.wrap { self.width as u64 } else { 4096 };
        let start = end.saturating_sub(WINDOW / stride * stride);
        let data = read(&self.file, start, end - start)?;
        let mut rows = vec![];
        text_rows(
            &data,
            start,
            self.wrap.then_some(self.width),
            usize::MAX,
            &mut rows,
        );
        Ok(rows.iter().rev().take(count).last().map_or(0, |row| row.0))
    }

    pub(super) fn editing(&self) -> bool {
        self.input.is_some()
    }

    pub(super) fn cancel(&mut self) {
        self.message = "Search cancelled".into();
    }

    pub(super) fn key(&mut self, key: KeyCode) -> io::Result<Option<Job>> {
        use KeyCode::*;
        if let Some((kind, text)) = &mut self.input {
            match key {
                Esc => self.input = None,
                Backspace => {
                    text.pop();
                    self.input_full = false;
                }
                Char(c) if !c.is_control() => {
                    if text.len() + c.len_utf8() > MAX_INPUT {
                        self.input_full = true;
                    } else if !self.input_full {
                        text.push(c);
                    }
                }
                Enter if !self.input_full => {
                    let kind = *kind;
                    let value = std::mem::take(text);
                    self.input = None;
                    if !value.is_empty() {
                        return self.submit(kind, value);
                    }
                }
                _ => (),
            }
            return Ok(None);
        }
        let target = match key {
            Char('/' | '?' | 'g') => {
                let kind = match key {
                    Char('/') => Input::Text,
                    Char('?') => Input::Bytes,
                    _ => Input::Offset,
                };
                self.input_full = false;
                self.input = Some((kind, String::new()));
                return Ok(None);
            }
            Char('n' | 'N') => return self.search(key == Char('N')),
            Char('x') => {
                self.hex = !self.hex;
                self.pan = 0;
                return self.page().map(|_| None);
            }
            Char('w') if !self.hex => {
                self.wrap = !self.wrap;
                self.pan = 0;
                return self.page().map(|_| None);
            }
            Right | Char('l') if !self.wrap && !self.hex => {
                let max = self
                    .rows
                    .iter()
                    .map(|(_, line)| line.chars().count().saturating_sub(1))
                    .max()
                    .unwrap_or(0);
                self.pan = (self.pan + 8).min(max);
                return Ok(None);
            }
            Left | Char('h') if !self.wrap && !self.hex => {
                self.pan = self.pan.saturating_sub(8);
                return Ok(None);
            }
            Home => 0,
            End if self.hex => {
                let cols = self.columns() as u64;
                self.len.div_ceil(cols).saturating_sub(self.height as u64) * cols
            }
            End => self.before(self.len, self.height)?,
            Up | Char('k') => self.before(self.offset, 1)?,
            Down | Char('j') => self.rows.get(1).map_or(self.next, |row| row.0),
            PageUp => self.before(self.offset, self.height)?,
            PageDown => self.next,
            _ => return Ok(None),
        };
        if target < self.len {
            self.go(target)?;
        }
        Ok(None)
    }

    fn go(&mut self, target: u64) -> io::Result<()> {
        self.offset = target;
        self.hit = false;
        self.resume = None;
        self.message.clear();
        self.pan = 0;
        self.page()
    }

    fn submit(&mut self, kind: Input, value: String) -> io::Result<Option<Job>> {
        self.needle = match kind {
            Input::Offset => {
                let text = value.trim();
                let parsed = match text.strip_prefix("0x") {
                    Some(hex) => u64::from_str_radix(hex, 16),
                    None => text.parse(),
                };
                match parsed {
                    Ok(n) if n < self.len => self.go(n)?,
                    _ => self.message = "Invalid byte offset".into(),
                }
                return Ok(None);
            }
            Input::Bytes => {
                let Some(bytes) = parse_hex(&value) else {
                    self.message = "Invalid hex pairs".into();
                    return Ok(None);
                };
                bytes
            }
            Input::Text => value.into_bytes(),
        };
        self.hit = false;
        self.resume = None;
        self.search(false)
    }

    fn search(&mut self, back: bool) -> io::Result<Option<Job>> {
        if self.needle.is_empty() {
            self.message = "Use / or ? first".into();
            return Ok(None);
        }
        let mut boundary = self.offset;
        if let Some((_, resume)) = self.resume.filter(|(reverse, _)| *reverse == back) {
            boundary = resume;
        } else if !back && self.hit {
            boundary += 1;
        }
        let needle = self.needle.clone();
        let file = self.file.try_clone()?;
        let len = self.len;
        Ok(Some(Job::start(move |ctl| {
            find(&file, len, needle, boundary, back, ctl).map(ResultPage::Search)
        })?))
    }

    pub(super) fn found(&mut self, result: SearchResult) -> io::Result<()> {
        self.resume = None;
        match result {
            SearchResult::Hit(n) => {
                self.go(n)?;
                self.hit = true;
                self.message = format!("Hit @ {n}");
            }
            SearchResult::More(back, n) => {
                self.resume = Some((back, n));
                self.message = format!(
                    "8 MiB limit · {} continue @ {n}",
                    if back { 'N' } else { 'n' }
                );
            }
            SearchResult::Miss => self.message = "No match".into(),
        }
        Ok(())
    }

    pub(super) fn draw(&self, frame: &mut Frame, area: Rect) -> (String, &'static str) {
        let lines = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, (_, text))| {
                let line = Line::from(text.chars().skip(self.pan).collect::<String>());
                if i == 0 && self.hit {
                    line.fg(crate::theme::inverse()).bg(crate::theme::gold())
                } else {
                    line
                }
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), area);
        if let Some((kind, value)) = &self.input {
            let prompt = match kind {
                Input::Text => "Find",
                Input::Bytes => "Hex pairs",
                Input::Offset => "Byte (dec/0x)",
            };
            return (
                crate::tail(
                    &format!("{prompt}: {}▏", crate::fsx_func::escaped(value.as_ref())),
                    area.width,
                ),
                if self.input_full {
                    "256 B limit · erase or Esc"
                } else {
                    "Enter apply  Esc cancel"
                },
            );
        }
        let mut status = if self.message.is_empty() {
            String::new()
        } else {
            format!("{}  ", self.message)
        };
        let _ = write!(status, "Byte {} / {}", self.offset, self.len);
        if self.next >= self.len {
            status.push_str("  EOF");
        }
        if self.pan > 0 {
            let _ = write!(status, "  +{} chars", self.pan);
        }
        let keys = if area.width < 54 {
            "Esc  x hex  w wrap  / n N  g"
        } else {
            "Esc close  x text/hex  w wrap  / find  ? bytes  n/N next/prev  g byte  ↑↓ PgUp/Dn ←→"
        };
        (status, keys)
    }
}

fn read(file: &File, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; len as usize];
    file.read_exact_at(&mut bytes, offset)?;
    Ok(bytes)
}

// Preserve byte offsets through invalid UTF-8. Never send raw escape,
// control or bidi-format characters to the terminal.
fn text_rows(
    data: &[u8],
    base: u64,
    wrap: Option<usize>,
    height: usize,
    rows: &mut Vec<(u64, String)>,
) -> u64 {
    let mut start = 0;
    let mut pos = 0;
    let mut row = String::new();
    let mut width = 0;
    let chars = data.utf8_chunks().flat_map(|chunk| {
        chunk
            .valid()
            .chars()
            .map(|c| (c, c.len_utf8()))
            .chain(chunk.invalid().iter().map(|_| ('�', 1)))
    });
    for (c, size) in chars {
        if pos >= WINDOW as usize {
            break;
        }
        if c == '\r' && data.get(pos + 1) == Some(&b'\n') && pos + 1 < WINDOW as usize {
            pos += 1;
            continue;
        }
        if c == '\n' {
            rows.push((base + start as u64, std::mem::take(&mut row)));
            pos += 1;
            start = pos;
            width = 0;
            if rows.len() == height {
                break;
            }
            continue;
        }
        let c = match c {
            '\t' => ' ',
            c if c.is_control()
                || matches!(c, '\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') =>
            {
                '�'
            }
            _ => c,
        };
        let cells = if c.is_ascii() {
            1
        } else {
            let mut buf = [0; 4];
            ratatui::text::Span::raw(&*c.encode_utf8(&mut buf)).width()
        };
        if pos - start >= 4096 || wrap.is_some_and(|max| width + cells > max) {
            rows.push((base + start as u64, std::mem::take(&mut row)));
            width = 0;
            start = pos;
            if rows.len() == height {
                break;
            }
        }
        row.push(c);
        width += cells;
        pos += size;
    }
    if start < pos {
        rows.push((base + start as u64, row));
    }
    base + pos as u64
}

fn parse_hex(text: &str) -> Option<Vec<u8>> {
    let digits: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if digits.is_empty() || digits.len() % 2 != 0 || !digits.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).ok())
        .collect()
}

pub(super) enum SearchResult {
    Hit(u64),
    More(bool, u64),
    Miss,
}

// Candidate starts are [lo, hi). Include the trailing needle overlap
// even at a budget boundary. KMP carries partial hits across reads in
// either direction with linear worst-case work on repetitive data.
fn find(
    file: &File,
    len: u64,
    mut needle: Vec<u8>,
    boundary: u64,
    back: bool,
    ctl: &Control,
) -> io::Result<SearchResult> {
    let extra = needle.len() as u64 - 1;
    let end = len.saturating_sub(extra);
    let (lo, hi) = if back {
        needle.reverse();
        let hi = boundary.min(end);
        (hi.saturating_sub(SEARCH), hi)
    } else {
        (boundary, (boundary + SEARCH).min(end))
    };
    if lo >= hi {
        return Ok(SearchResult::Miss);
    }
    let mut failure = vec![0; needle.len()];
    let advance = |mut matched: usize, byte: u8, table: &[usize]| {
        while matched > 0 && needle[matched] != byte {
            matched = table[matched - 1];
        }
        matched + usize::from(needle[matched] == byte)
    };
    for i in 1..needle.len() {
        failure[i] = advance(failure[i - 1], needle[i], &failure);
    }
    let mut matched = 0;
    let mut done = 0;
    let total = hi + extra - lo;
    while done < total {
        if ctl.cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let count = WINDOW.min(total - done);
        let start = if back {
            hi + extra - done - count
        } else {
            lo + done
        };
        let mut bytes = read(file, start, count)?;
        if back {
            bytes.reverse();
        }
        for (i, b) in bytes.into_iter().enumerate() {
            matched = advance(matched, b, &failure);
            if matched == needle.len() {
                let pos = if back {
                    start + count - 1 - i as u64
                } else {
                    start + i as u64 - extra
                };
                return Ok(SearchResult::Hit(pos));
            }
        }
        done += count;
        ctl.progress.store(done as usize, Ordering::Relaxed);
    }
    Ok(if back && lo > 0 {
        SearchResult::More(true, lo)
    } else if !back && hi < end {
        SearchResult::More(false, hi)
    } else {
        SearchResult::Miss
    })
}
