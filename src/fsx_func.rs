use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

use ratatui::widgets::ListState;

mod batch;
pub(crate) use batch::checked_batch;

// Keep the native filename for operations; labels are for display only.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub label: String,
    pub directory: bool,
    pub link: bool,
    identity: Option<Identity>,
    pub(crate) regular: bool,
    pub(crate) size: u64,
    modified: Option<std::time::SystemTime>,
    pub(crate) stat: Option<(i64, u32)>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Identity(u64, u64, i64, i64);

fn identity(m: &Metadata) -> Identity {
    Identity(m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
}

pub fn open_directory(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    Ok(open(path, flags, Mode::empty())?.into())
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
            regular: meta.as_ref().is_some_and(Metadata::is_file),
            size: meta.as_ref().map_or(0, Metadata::len),
            stat: meta.as_ref().map(|m| (m.mtime(), m.mode() & 0o7777)),
            modified: meta.and_then(|m| m.modified().ok()),
            path,
        }
    }

    pub(crate) fn same_entry(&self, other: &Self) -> bool {
        self.path == other.path && self.identity.is_some() && self.identity == other.identity
    }

    pub fn check(&self) -> io::Result<()> {
        self.check_metadata(&fs::symlink_metadata(&self.path)?)
    }

    pub(crate) fn check_metadata(&self, meta: &Metadata) -> io::Result<()> {
        if self.identity != Some(identity(meta)) {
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

fn entries(dir: &Path, hidden: bool, limit: usize) -> io::Result<Vec<Entry>> {
    let mut list = Vec::new();
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        if i >= limit {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "directory snapshot limit",
            ));
        }
        let item = item?;
        if hidden || !item.file_name().as_encoded_bytes().starts_with(b".") {
            list.push(Entry::new(item));
        }
    }
    Sort::Name.apply(&mut list);
    Ok(list)
}

pub(crate) fn read_items(
    dir: &Path,
    hidden: bool,
    filter: &str,
    sort: Sort,
    limit: usize,
) -> io::Result<Vec<Entry>> {
    let mut items = entries(dir, hidden, limit)?;
    if !filter.is_empty() {
        let needle = filter.to_lowercase();
        items.retain(|e| e.label.to_lowercase().contains(&needle));
    }
    if !matches!(sort, Sort::Name) {
        sort.apply(&mut items);
    }
    Ok(items)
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
    use rustix::fs::{Mode, OFlags, open};
    const LIMIT: usize = 32 * 1024;
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
    let file = File::from(open(path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let clipped = bytes.len() > LIMIT;
    bytes.truncate(LIMIT);
    let invalid = std::str::from_utf8(&bytes).is_err_and(|e| !clipped || e.error_len().is_some());
    if invalid || bytes.contains(&0) {
        use std::fmt::Write;
        let mut hex = format!("Binary · first {} bytes", bytes.len().min(128));
        for row in bytes.chunks(8).take(16) {
            hex.push('\n');
            for byte in row {
                let _ = write!(hex, "{byte:02x} ");
            }
        }
        return Ok(hex);
    }
    let mut text = String::new();
    if clipped {
        text.push_str("… truncated at 32 KiB\n");
    }
    for ch in String::from_utf8_lossy(&bytes).chars() {
        match ch {
            '\t' => text.push_str("    "),
            '\n' => text.push(ch),
            _ if ch.is_control() => text.push('�'),
            _ => text.push(ch),
        }
    }
    Ok(text)
}

fn preview(item: &Entry, hidden: bool) -> io::Result<String> {
    item.check()?;
    let meta = fs::symlink_metadata(&item.path)?;
    let summary = format!("{} bytes · {:04o}", meta.len(), meta.mode() & 0o7777);
    let content = if meta.is_symlink() {
        format!("Link → {}", escaped(fs::read_link(&item.path)?.as_os_str()))
    } else if meta.is_dir() {
        let mut lines = Vec::new();
        let mut children = fs::read_dir(&item.path)?;
        for entry in children.by_ref().take(128) {
            let entry = entry?;
            if hidden || !entry.file_name().as_encoded_bytes().starts_with(b".") {
                lines.push(display_name(&entry.path()));
            }
        }
        lines.sort();
        if lines.is_empty() {
            lines.push("No visible entries in preview".into());
        }
        if children.next().transpose()?.is_some() {
            lines.insert(0, "… first 128 entries".into());
        }
        lines.join("\n")
    } else if meta.is_file() {
        cat(&item.path).unwrap_or_else(|e| format!("Cannot read: {e}"))
    } else {
        "Special file · preview disabled".into()
    };
    Ok(format!("{summary}\n\n{content}"))
}

#[derive(Clone, Copy, Debug)]
pub enum Sort {
    Name,
    Size,
    Modified,
}

impl Sort {
    fn apply(self, entries: &mut [Entry]) {
        // Input is already in native name order; stable sort breaks ties by name.
        use std::cmp::Reverse;
        match self {
            Self::Name => entries.sort_by(|a, b| a.path.cmp(&b.path)),
            Self::Size => entries.sort_by_key(|e| Reverse(e.size)),
            Self::Modified => entries.sort_by_key(|e| Reverse(e.modified)),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Input {
    File,
    Folder,
    Rename,
    Filter,
    Jump,
}

pub enum Mode {
    Browse,
    Interrupted,
    Help(u16),
    Commands(u16),
    Prompt(Input, String),
    Trash(Vec<Entry>),
    Places(crate::navigation::Places),
    Themes(crate::theme::Picker),
    Pick(crate::commands::picker::Picker),
    Compare(crate::commands::compare::Comparison),
}

pub struct App {
    pub theme: usize,
    pub details: bool,
    pub transfers: crate::transfers::Transfers,
    pub inspect: Option<crate::inspect::Inspect>,
    pub organize: crate::organize::State,
    pub finder: Option<crate::finder::Finder>,
    pub clipboard: Option<crate::transfer::Clipboard>,
    pub dir: PathBuf,
    pub(crate) directory: Arc<File>,
    pub navigation: crate::navigation::Navigation,
    pub items: Vec<Entry>,
    pub parent: Vec<Entry>,
    pub cursor: ListState,
    pub parent_cursor: ListState,
    pub marked: BTreeSet<PathBuf>,
    pub hidden: bool,
    pub filter: String,
    pub sort: Sort,
    pub mode: Mode,
    pub commands: crate::commands::Commands,
    pub message: String,
    pub preview: String,
}

impl App {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        let mut app = Self {
            theme: crate::theme::initial(),
            details: false,
            transfers: Default::default(),
            inspect: None,
            organize: Default::default(),
            finder: None,
            clipboard: None,
            directory: Arc::new(open_directory(&dir)?),
            navigation: Default::default(),
            dir: dir.clone(),
            items: vec![],
            parent: vec![],
            cursor: ListState::default(),
            parent_cursor: ListState::default(),
            marked: BTreeSet::new(),
            hidden: false,
            filter: String::new(),
            sort: Sort::Name,
            mode: Mode::Browse,
            commands: Default::default(),
            message: String::new(),
            preview: String::new(),
        };
        app.load(dir, None, false, "")?;
        Ok(app)
    }

    // Replace the snapshot only after the new directory has been read successfully.
    pub(crate) fn load_snapshot(
        &mut self,
        dir: PathBuf,
        focus: Option<&Path>,
        hidden: bool,
        filter: &str,
        expected: Option<(u64, u64)>,
    ) -> io::Result<()> {
        self.checked_snapshot(dir, focus, hidden, filter, usize::MAX, |file, _| {
            let m = file.metadata()?;
            if expected.is_some_and(|want| want != (m.dev(), m.ino())) {
                return Err(io::Error::other("directory changed; refresh first"));
            }
            Ok(())
        })
    }

    pub(crate) fn checked_snapshot(
        &mut self,
        dir: PathBuf,
        focus: Option<&Path>,
        hidden: bool,
        filter: &str,
        limit: usize,
        verify: impl FnOnce(&File, Option<&Entry>) -> io::Result<()>,
    ) -> io::Result<()> {
        let directory = open_directory(&dir)?;
        let items = read_items(&dir, hidden, filter, self.sort, limit)?;
        let parent = dir
            .parent()
            .and_then(|p| entries(p, hidden, limit).ok())
            .unwrap_or_default();
        let row = focus.and_then(|path| items.iter().position(|item| item.path == path));
        verify(&directory, row.map(|i| &items[i]))?;
        let row = row.unwrap_or(0);
        let meta = directory.metadata()?;
        let id = (meta.dev(), meta.ino());
        if directory_id(&dir)? != id {
            return Err(io::Error::other("directory changed; refresh first"));
        }
        self.cancel_organize();
        self.parent_cursor =
            ListState::default().with_selected(parent.iter().position(|item| item.path == dir));
        self.parent = parent;
        self.filter = filter.into();
        self.hidden = hidden;
        self.directory = Arc::new(directory);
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

    pub fn select(&mut self, index: usize) {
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
        let Some(index) = self.cursor.selected() else {
            self.select(if next { 0 } else { count - 1 });
            return;
        };
        self.select(if next {
            (index + 1) % count
        } else {
            (index + count - 1) % count
        });
    }

    pub fn enter(&mut self) -> io::Result<()> {
        self.check_dir()?;
        if let Some(item) = self.current() {
            item.check()?;
            if item.directory || item.path.is_dir() {
                self.load(item.path.clone(), None, self.hidden, "")?;
            }
        }
        Ok(())
    }

    pub fn up(&mut self) -> io::Result<()> {
        let old = self.dir.clone();
        if let Some(parent) = old.parent() {
            self.load(parent.to_owned(), Some(&old), self.hidden, "")?;
        }
        Ok(())
    }

    pub fn refresh(&mut self, hidden: bool) -> io::Result<()> {
        if hidden != self.hidden {
            self.check_dir()?;
        }
        let old = self.current().map(|item| item.path.clone());
        self.marked.clear();
        self.load(
            self.dir.clone(),
            old.as_deref(),
            hidden,
            &self.filter.clone(),
        )
    }

    pub fn reveal(&mut self, path: &Path, show_hidden: bool) -> io::Result<()> {
        self.marked.clear();
        self.load(self.dir.clone(), Some(path), self.hidden || show_hidden, "")
    }

    pub fn cycle_sort(&mut self) -> io::Result<()> {
        self.check_dir()?;
        let previous = self.sort;
        self.sort = match previous {
            Sort::Name => Sort::Size,
            Sort::Size => Sort::Modified,
            Sort::Modified => Sort::Name,
        };
        if let Err(e) = self.refresh(self.hidden) {
            self.sort = previous;
            return Err(e);
        }
        Ok(())
    }

    pub fn mark(&mut self) {
        if let Some(path) = self.current().map(|item| item.path.clone()) {
            if !self.marked.remove(&path) {
                self.marked.insert(path);
            }
            self.step(true);
        }
    }

    pub fn check_directory_handle(&self, file: &File) -> io::Result<()> {
        let opened = file.metadata()?;
        self.check_directory_id((opened.dev(), opened.ino()))
    }

    pub fn check_dir(&self) -> io::Result<()> {
        self.check_directory_id(directory_id(&self.dir)?)
    }

    fn check_directory_id(&self, id: (u64, u64)) -> io::Result<()> {
        // Keep the original directory open so an unlinked inode cannot be
        // recycled under us, even in an empty directory.
        let original = self.directory.metadata()?;
        if (original.dev(), original.ino()) != id {
            return Err(io::Error::other("directory changed; refresh first"));
        }
        Ok(())
    }

    pub fn submit(&mut self, input: Input, name: &str) -> io::Result<()> {
        let dest = self.dir.join(name);
        if matches!(input, Input::File | Input::Folder | Input::Rename) {
            validate_name(name)?;
            self.check_dir()?;
        }
        let action = match input {
            Input::Filter => {
                self.check_dir()?;
                return self.load(self.dir.clone(), None, self.hidden, name);
            }
            Input::Jump => return self.load(dest.canonicalize()?, None, self.hidden, ""),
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
        self.message = format!("{action} {}", display_name(&dest));
        if let Err(e) = self.reveal(&dest, name.starts_with('.')) {
            self.message.push_str(&format!(" · refresh failed: {e}"));
        }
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

    pub fn trash(&mut self, items: &mut [Entry]) -> io::Result<()> {
        self.check_dir()?;
        let (done, failure) = checked_batch(items, true, Entry::trash)?;
        self.message = format!("Trashed {done}/{}", items.len());
        if let Some(error) = failure {
            self.message
                .push_str(&format!(" · {}: {error}", items[done].label));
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
        let output = cat(Path::new("tests/fixtures/example.txt")).unwrap();
        assert_eq!(output, "Hello World!\n");
    }

    #[test]
    fn names_must_be_single_components() {
        for name in [
            "", " ", ".", "..", "thing/", "one/two", "/abs", "a\nb", "a\0",
        ] {
            assert!(validate_name(name).is_err(), "{name:?}");
        }
        for name in [".dot", "a b", "漢字", "-x", "a;echo"] {
            assert!(validate_name(name).is_ok(), "{name:?}");
        }
    }

    #[test]
    fn labels_distinguish_invalid_bytes_and_escapes() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        assert_eq!(escaped(OsStr::from_bytes(b"\xff")), r"\xff");
        assert_eq!(escaped(OsStr::new(r"\xff")), r"\\xff");
        assert!(!escaped(OsStr::new("\x1b[2J")).contains('\x1b'));
    }
}
