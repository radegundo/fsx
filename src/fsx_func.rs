use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ratatui::widgets::ListState;

// Keep the native filename for operations; labels are for display only.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub label: String,
    pub directory: bool,
    pub link: bool,
    identity: Option<Identity>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Identity(u64, u64, i64, i64);

fn identity(m: &Metadata) -> Identity {
    Identity(m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
}

pub fn directory_id(path: &Path) -> io::Result<(u64, u64)> {
    let m = fs::metadata(path)?;
    Ok((m.dev(), m.ino()))
}

pub fn escaped(name: &std::ffi::OsStr) -> String {
    use std::fmt::Write;
    let mut label = String::new();
    for chunk in name.as_encoded_bytes().utf8_chunks() {
        label.extend(chunk.valid().chars().flat_map(char::escape_debug));
        for byte in chunk.invalid() {
            let _ = write!(label, "\\x{byte:02x}");
        }
    }
    label
}

pub fn display_name(path: &Path) -> String {
    escaped(path.file_name().unwrap_or(path.as_os_str()))
}

impl Entry {
    fn new(item: fs::DirEntry) -> Self {
        let path = item.path();
        let meta = item.metadata().ok();
        Self {
            label: display_name(&path),
            directory: meta.as_ref().is_some_and(Metadata::is_dir),
            link: meta.as_ref().is_some_and(Metadata::is_symlink),
            identity: meta.as_ref().map(identity),
            path,
        }
    }

    pub fn check(&self) -> io::Result<()> {
        if self.identity != Some(identity(&fs::symlink_metadata(&self.path)?)) {
            return Err(io::Error::other("entry changed; refresh and select again"));
        }
        Ok(())
    }

    pub fn move_to(&self, dest: &Path) -> io::Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        self.check()?;
        // Never emulate with exists() + rename(): the latter can overwrite.
        renameat_with(CWD, &self.path, CWD, dest, RenameFlags::NOREPLACE)?;
        Ok(())
    }

    fn trash(&self) -> io::Result<()> {
        self.check()?;
        // Never fall back to unlink or recursive removal. GIO handles the Trash
        // location and recovery metadata, including when the item is a link.
        let result = Command::new("gio")
            .arg("trash")
            .arg("--")
            .arg(&self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| io::Error::other(format!("cannot run gio trash: {e}")))?;
        if result.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("gio trash failed ({result})")))
        }
    }
}

fn entries(dir: &Path, hidden: bool) -> io::Result<Vec<Entry>> {
    let mut list = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        if hidden || !item.file_name().as_encoded_bytes().starts_with(b".") {
            list.push(Entry::new(item));
        }
    }
    list.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(list)
}

fn validate_name(name: &str) -> io::Result<()> {
    if name.trim().is_empty()
        || Path::new(name).file_name() != Some(name.as_ref())
        || name.chars().any(char::is_control)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "enter one file name, not a path",
        ));
    }
    Ok(())
}

fn cat(path: &Path) -> io::Result<String> {
    const LIMIT: u64 = 32 * 1024;
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok(String::from("Binary file · preview disabled"));
    }
    let clipped = bytes.len() > LIMIT as usize;
    bytes.truncate(LIMIT as usize);
    let mut text = String::from_utf8_lossy(&bytes)
        .chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '�'
            } else {
                c
            }
        })
        .collect::<String>();
    if clipped {
        text.push_str("\n… preview truncated");
    }
    Ok(text)
}

fn preview(item: &Entry, hidden: bool) -> io::Result<String> {
    let meta = fs::symlink_metadata(&item.path)?;
    if meta.is_symlink() {
        let target = fs::read_link(&item.path)?;
        return Ok(format!(
            "Link → {}",
            target.to_string_lossy().escape_debug()
        ));
    }
    if meta.is_dir() {
        let mut lines = Vec::new();
        for entry in fs::read_dir(&item.path)?.take(128) {
            let entry = entry?;
            if hidden || !entry.file_name().as_encoded_bytes().starts_with(b".") {
                lines.push(display_name(&entry.path()));
            }
        }
        lines.sort();
        return Ok(if lines.is_empty() {
            "No visible entries in preview".into()
        } else {
            lines.join("\n")
        });
    }
    if !meta.is_file() {
        return Ok("Special file · preview disabled".into());
    }
    Ok(format!("{} bytes\n\n{}", meta.len(), cat(&item.path)?))
}

#[derive(Clone, Copy)]
pub enum Input {
    File,
    Folder,
    Rename,
}

pub enum Mode {
    Browse,
    Prompt(Input, String),
    Trash(Vec<Entry>),
}

pub struct App {
    pub clipboard: Option<crate::transfer::Clipboard>,
    pub dir: PathBuf,
    dir_id: (u64, u64),
    pub items: Vec<Entry>,
    pub parent: Vec<Entry>,
    pub cursor: ListState,
    pub parent_cursor: ListState,
    pub marked: BTreeSet<PathBuf>,
    pub hidden: bool,
    pub mode: Mode,
    pub message: String,
    pub preview: String,
}

impl App {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        let mut app = Self {
            clipboard: None,
            dir_id: directory_id(&dir)?,
            dir: dir.clone(),
            items: vec![],
            parent: vec![],
            cursor: ListState::default(),
            parent_cursor: ListState::default(),
            marked: BTreeSet::new(),
            hidden: false,
            mode: Mode::Browse,
            message: String::new(),
            preview: String::new(),
        };
        app.load(dir, None, false)?;
        Ok(app)
    }

    // Replace the snapshot only after the new directory has been read successfully.
    fn load(&mut self, dir: PathBuf, focus: Option<&Path>, hidden: bool) -> io::Result<()> {
        let id = directory_id(&dir)?;
        let items = entries(&dir, hidden)?;
        let parent = dir
            .parent()
            .and_then(|p| entries(p, hidden).ok())
            .unwrap_or_default();
        let row = focus
            .and_then(|path| items.iter().position(|item| item.path == path))
            .unwrap_or(0);
        self.parent_cursor =
            ListState::default().with_selected(parent.iter().position(|item| item.path == dir));
        self.parent = parent;
        self.hidden = hidden;
        self.dir_id = id;
        self.dir = dir;
        self.items = items;
        self.marked.clear();
        self.cursor = ListState::default();
        self.select(row);
        Ok(())
    }

    pub fn current(&self) -> Option<&Entry> {
        self.cursor
            .selected()
            .and_then(|index| self.items.get(index))
    }

    fn select(&mut self, index: usize) {
        self.cursor
            .select((index < self.items.len()).then_some(index));
        self.preview = self
            .current()
            .map(|item| {
                preview(item, self.hidden).unwrap_or_else(|e| format!("Preview unavailable: {e}"))
            })
            .unwrap_or_default();
    }

    pub fn step(&mut self, next: bool) {
        let count = self.items.len();
        if count == 0 {
            return;
        }
        let index = self.cursor.selected().unwrap_or(0);
        self.select(if next {
            (index + 1) % count
        } else {
            (index + count - 1) % count
        });
    }

    pub fn enter(&mut self) -> io::Result<()> {
        if let Some(item) = self.current() {
            item.check()?;
            if item.directory || item.path.is_dir() {
                self.load(item.path.clone(), None, self.hidden)?;
            }
        }
        Ok(())
    }

    pub fn up(&mut self) -> io::Result<()> {
        let old = self.dir.clone();
        if let Some(parent) = old.parent() {
            self.load(parent.to_owned(), Some(&old), self.hidden)?;
        }
        Ok(())
    }

    pub fn refresh(&mut self, hidden: bool) -> io::Result<()> {
        let old = self.current().map(|item| item.path.clone());
        self.load(self.dir.clone(), old.as_deref(), hidden)
    }

    pub fn mark(&mut self) {
        if let Some(path) = self.current().map(|item| item.path.clone()) {
            if !self.marked.remove(&path) {
                self.marked.insert(path);
            }
            self.step(true);
        }
    }

    pub fn check_dir(&self) -> io::Result<()> {
        if self.dir_id != directory_id(&self.dir)? {
            return Err(io::Error::other("directory changed; refresh first"));
        }
        Ok(())
    }

    pub fn submit(&mut self, input: Input, name: &str) -> io::Result<()> {
        if name.is_empty() {
            return Ok(());
        }
        validate_name(name)?;
        self.check_dir()?;
        let dest = self.dir.join(name);
        let action = match input {
            Input::File => {
                File::create_new(&dest)?;
                "Created"
            }
            Input::Folder => {
                fs::create_dir(&dest)?;
                "Created"
            }
            Input::Rename => {
                let item = self
                    .current()
                    .ok_or_else(|| io::Error::other("nothing to rename"))?;
                item.move_to(&dest)?;
                "Renamed to"
            }
        };
        self.load(
            self.dir.clone(),
            Some(&dest),
            self.hidden || name.starts_with('.'),
        )?;
        self.message = format!("{action} {}", display_name(&dest));
        Ok(())
    }

    pub fn targets(&self) -> Vec<Entry> {
        if self.marked.is_empty() {
            self.current().cloned().into_iter().collect()
        } else {
            self.items
                .iter()
                .filter(|item| self.marked.contains(&item.path))
                .cloned()
                .collect()
        }
    }

    pub fn ask_trash(&mut self) {
        let items = self.targets();
        if !items.is_empty() {
            self.mode = Mode::Trash(items);
        }
    }

    pub fn trash(&mut self, items: &[Entry]) -> io::Result<()> {
        self.check_dir()?;
        let mut done = 0;
        let mut failure = None;
        for item in items {
            match item.trash() {
                Ok(()) => done += 1,
                Err(e) => {
                    failure = Some(format!("{}: {e}", item.label));
                    break;
                }
            }
        }
        self.message = format!("Trashed {done}/{}", items.len());
        if let Some(error) = failure {
            self.message.push_str(&format!(" · {error}"));
        }
        if let Err(e) = self.refresh(self.hidden) {
            self.message.push_str(&format!(" · refresh failed: {e}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cat() {
        let output = cat(Path::new("./test/example.txt")).unwrap();
        assert_eq!(output, "Hello World!\n");
    }
}
