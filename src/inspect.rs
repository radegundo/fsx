//! Read-only overlays. All filesystem work happens before drawing.
mod reader;
mod usage;

use crate::fsx_func::{App, Entry, escaped};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Size},
    style::Stylize,
    text::Line,
    widgets::Paragraph,
};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat, openat2, readlinkat};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

use reader::{Reader, SearchResult};

enum ResultPage {
    Usage(Vec<String>),
    Search(SearchResult),
}

#[derive(Default)]
struct Control {
    cancel: AtomicBool,
    progress: AtomicUsize,
}

// Exactly one producer, no unbounded message queue or detached workers.
struct Job {
    control: Arc<Control>,
    handle: Option<JoinHandle<io::Result<ResultPage>>>,
}

impl Job {
    fn start(
        work: impl FnOnce(&Control) -> io::Result<ResultPage> + Send + 'static,
    ) -> io::Result<Self> {
        let control = Arc::new(Control::default());
        let shared = control.clone();
        let handle = thread::Builder::new().spawn(move || work(&shared))?;
        Ok(Self {
            control,
            handle: Some(handle),
        })
    }

    fn result(&mut self) -> Option<io::Result<ResultPage>> {
        if !self.handle.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.handle
                .take()?
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("inspection worker failed"))),
        )
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.control.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub struct Inspect {
    title: &'static str,
    entry: Option<Entry>,
    size: Size,
    job: Option<Job>,
    reader: Option<Reader>,
    report: Vec<String>,
    top: usize,
    left: usize,
}

// Never resolve an ancestor symlink, including after a rename. Pin the
// selected inode without opening a device, pipe or symlink for reading.
pub(crate) fn pin(entry: &Entry) -> io::Result<(File, File)> {
    let path = &entry.path;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let dir = File::from(openat2(
        CWD,
        parent,
        flags | OFlags::DIRECTORY,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let node = File::from(openat(
        &dir,
        path.file_name().unwrap(),
        flags | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    entry.check_metadata(&node.metadata()?)?;
    Ok((dir, node))
}

impl Inspect {
    pub fn open(app: &App, key: KeyEvent) -> Option<Self> {
        if key.kind != KeyEventKind::Press || !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let title = match key.code {
            KeyCode::Char('V') => "Viewer",
            KeyCode::Char('I') => "Properties",
            KeyCode::Char('z') if key.modifiers.is_empty() => "Disk usage",
            _ => return None,
        };
        let mut view = Self {
            title,
            entry: app.current().cloned(),
            size: Size::default(),
            job: None,
            reader: None,
            report: vec![],
            top: 0,
            left: 0,
        };
        if let Err(e) = view.load(app, key.code) {
            view.fail(e);
        }
        Some(view)
    }

    fn load(&mut self, app: &App, code: KeyCode) -> io::Result<()> {
        let entry = self
            .entry
            .as_ref()
            .ok_or_else(|| io::Error::other("No selection"))?;
        let (dir, node) = pin(entry)?;
        app.check_directory_handle(&dir)?;
        let meta = node.metadata()?;
        if code == KeyCode::Char('I') {
            self.report = properties(entry, &node, &meta)?;
            return Ok(());
        }
        let folder = code == KeyCode::Char('z');
        let mut flags =
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::NOCTTY;
        if folder {
            if !meta.is_dir() {
                return Err(io::Error::other("Select a directory (no links)"));
            }
            flags |= OFlags::DIRECTORY;
        } else if !meta.is_file() {
            return Err(io::Error::other("Select a regular file (no links)"));
        }
        let file = File::from(openat(
            &dir,
            entry.path.file_name().unwrap(),
            flags,
            Mode::empty(),
        )?);
        entry.check_metadata(&file.metadata()?)?;
        if folder {
            self.job = Some(Job::start(move |ctl| {
                usage::scan(file, &ctl.cancel, &ctl.progress).map(ResultPage::Usage)
            })?);
        } else {
            self.reader = Some(Reader::new(file, meta.len()));
        }
        Ok(())
    }

    fn fail(&mut self, error: io::Error) {
        self.job = None;
        self.reader = None;
        self.top = 0;
        self.left = 0;
        self.report = vec![format!("Error: {error}")];
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn prepare(&mut self, size: Size) {
        let resized = self.size != size;
        self.size = size;
        let result = self.job.as_mut().and_then(Job::result);
        if result.is_some() {
            self.job = None;
        }
        let update = || -> io::Result<()> {
            if result.is_some() || (resized && self.reader.is_some()) {
                pin(self.entry.as_ref().unwrap())?;
            }
            if let Some(page) = result {
                match page? {
                    ResultPage::Usage(lines) => self.report = lines,
                    ResultPage::Search(hit) => self.reader.as_mut().unwrap().found(hit)?,
                }
            }
            if resized {
                if let Some(reader) = &mut self.reader {
                    reader.resize(size)?;
                }
                self.top = self.top.min(self.last());
            }
            Ok(())
        };
        if let Err(error) = update() {
            self.fail(error);
        }
    }

    fn last(&self) -> usize {
        self.report.len().saturating_sub(self.height())
    }

    fn height(&self) -> usize {
        usize::from(self.size.height.saturating_sub(3).max(1))
    }

    // True closes this overlay. Nothing here is re-dispatched to Browse.
    pub fn key(&mut self, key: KeyEvent, compact: bool) -> bool {
        use KeyCode::*;
        if key.kind != KeyEventKind::Press || !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return false;
        }
        if compact {
            return matches!(key.code, Esc | Char('q'));
        }
        if self.busy() {
            if key.code == Esc {
                self.job = None;
                if let Some(reader) = &mut self.reader {
                    reader.cancel();
                    return false;
                }
                return true;
            }
            return key.code == Char('q');
        }
        if let Some(reader) = &mut self.reader {
            if !reader.editing() && matches!(key.code, Esc | Char('q')) {
                return true;
            }
            let entry = self.entry.as_ref().unwrap();
            // Typing and cancelling a query only changes local input.
            let check = if reader.editing() && key.code != Enter {
                Ok(())
            } else {
                pin(entry).map(drop)
            };
            match check.and_then(|_| reader.key(key.code)) {
                Ok(job) => self.job = job,
                Err(error) => self.fail(error),
            }
        } else {
            let step = self.height();
            match key.code {
                Esc | Char('q') => return true,
                Home => self.top = 0,
                End => self.top = self.last(),
                Down | Char('j') => self.top += 1,
                Up | Char('k') => self.top = self.top.saturating_sub(1),
                PageDown => self.top += step,
                PageUp => self.top = self.top.saturating_sub(step),
                Right | Char('l') => {
                    self.left = (self.left + 8).min(
                        self.report
                            .iter()
                            .map(|line| line.chars().count().saturating_sub(1))
                            .max()
                            .unwrap_or(0),
                    )
                }
                Left | Char('h') => self.left = self.left.saturating_sub(8),
                _ => (),
            }
            self.top = self.top.min(self.last());
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame) {
        let [header, body, status, keys] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let name = self.entry.as_ref().map_or("", |e| e.label.as_str());
        let title = self.reader.as_ref().map_or(self.title, Reader::title);
        frame.render_widget(
            Line::from(format!(" {title}  {name}"))
                .fg(crate::theme::inverse())
                .bg(crate::theme::mint())
                .bold(),
            header,
        );
        let (mut text, mut legend) = if let Some(reader) = &self.reader {
            reader.draw(frame, body)
        } else {
            let lines = self
                .report
                .iter()
                .skip(self.top)
                .take(self.height())
                .map(|line| Line::from(line.chars().skip(self.left).collect::<String>()))
                .collect::<Vec<_>>();
            frame.render_widget(Paragraph::new(lines), body);
            (
                format!(
                    "Rows {}-{}/{}  col {}",
                    self.top + 1,
                    (self.top + self.height()).min(self.report.len()),
                    self.report.len(),
                    self.left + 1
                ),
                "Esc close  ↑↓ scroll  ←→ pan  PgUp/PgDn  Home/End",
            )
        };
        if let Some(job) = &self.job {
            let count = job.control.progress.load(Ordering::Relaxed);
            text = if self.reader.is_some() {
                format!("Searching: {count} bytes")
            } else {
                format!("Scanning: {count} entries")
            };
            legend = "Esc cancel";
        }
        frame.render_widget(Line::from(text).fg(crate::theme::mint()), status);
        frame.render_widget(
            Line::from(legend)
                .fg(crate::theme::ink())
                .bg(crate::theme::band()),
            keys,
        );
    }
}

fn human(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        value /= 1024.0;
        if value < 1024.0 {
            return format!("{value:.1} {unit}");
        }
    }
    unreachable!()
}

fn properties(entry: &Entry, node: &File, m: &Metadata) -> io::Result<Vec<String>> {
    let kind = m.file_type();
    let label = if m.is_symlink() {
        "symlink"
    } else if m.is_dir() {
        "directory"
    } else if m.is_file() {
        "regular file"
    } else if kind.is_fifo() {
        "FIFO"
    } else if kind.is_socket() {
        "socket"
    } else if kind.is_char_device() {
        "character device"
    } else {
        "block device"
    };
    let mut rows = vec![
        format!("Type      {label}"),
        format!("Path      {}", escaped(entry.path.as_os_str())),
    ];
    if m.is_symlink() {
        let target = readlinkat(node, "", Vec::new())?;
        rows.push(format!(
            "Target    {}",
            escaped(OsStr::from_bytes(target.to_bytes()))
        ));
    }
    rows.extend([
        format!("Size      {} bytes ({})", m.len(), human(m.len())),
        format!(
            "On disk   {} bytes ({} blocks of 512)",
            u128::from(m.blocks()) * 512,
            m.blocks()
        ),
        format!("Mode      {:04o}", m.mode() & 0o7777),
        format!("Owner UID {}", m.uid()),
        format!("Group GID {}", m.gid()),
        format!("Links     {}", m.nlink()),
        format!("Inode     {}", m.ino()),
        format!("Device    {}", m.dev()),
        format!("Modified  {}", timestamp(m.mtime(), m.mtime_nsec())),
        format!("Changed   {}", timestamp(m.ctime(), m.ctime_nsec())),
        format!("Accessed  {}", timestamp(m.atime(), m.atime_nsec())),
    ]);
    Ok(rows)
}

pub(crate) fn timestamp(seconds: i64, ns: i64) -> String {
    // Decompose a Unix timestamp in UTC using Gregorian 400-year cycles.
    let days = seconds.div_euclid(86400);
    let mut year = 1970 + days.div_euclid(146097) * 400;
    let mut day = days.rem_euclid(146097);
    let leap = |y: i64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    loop {
        let length = if leap(year) { 366 } else { 365 };
        if day < length {
            break;
        }
        day -= length;
        year += 1;
    }
    let mut month = 1;
    for length in [
        31,
        if leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ] {
        if day < length {
            break;
        }
        day -= length;
        month += 1;
    }
    let time = seconds.rem_euclid(86400);
    format!(
        "{year:04}-{month:02}-{:02} {:02}:{:02}:{:02}.{ns:09} UTC ({seconds}s)",
        day + 1,
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_dates() {
        assert!(timestamp(-1, 0).starts_with("1969-12-31 23:59:59"));
        assert!(timestamp(951782400, 123).starts_with("2000-02-29 00:00:00.000000123"));
        assert!(timestamp(4107542400, 0).starts_with("2100-03-01"));
    }
}
