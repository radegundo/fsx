//! A plan is bound to an open directory and pinned, non-followed source inodes.
//! Within this module only execute() changes the filesystem.
use super::quoted;
use crate::fsx_func::{App, directory_id, open_directory};
use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, openat, renameat_with, statat};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, Metadata},
    io::{self, Error},
    mem,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const LIMIT: usize = 256;
type Id = (u64, u64);

fn id(m: &Metadata) -> Id {
    (m.dev(), m.ino())
}

fn pin(dir: &File, name: &str) -> io::Result<File> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(openat(dir, name, flags, Mode::empty())?.into())
}

struct Source {
    file: File,
    expected: Metadata,
}

impl Source {
    fn check(&self, m: &Metadata, renamed: bool) -> io::Result<()> {
        let old = &self.expected;
        if id(m) != id(old)
            || m.mode() != old.mode()
            || m.nlink() != old.nlink()
            || m.uid() != old.uid()
            || m.gid() != old.gid()
            || m.len() != old.len()
            || (m.mtime(), m.mtime_nsec()) != (old.mtime(), old.mtime_nsec())
            || (!renamed && (m.ctime(), m.ctime_nsec()) != (old.ctime(), old.ctime_nsec()))
        {
            return Err(Error::other("entry changed; refresh first"));
        }
        Ok(())
    }

    fn after_move(&mut self, dir: &File, dest: &str) -> io::Result<()> {
        // A rename changes ctime on *every* alias of this inode. Advance
        // the shared version only after checking both the pin and new name.
        let current = self.file.metadata()?;
        self.check(&current, true)?;
        self.expected = current;
        self.check(&pin(dir, dest)?.metadata()?, false)
    }
}

struct Row {
    from: String,
    to: String,
    inode: Id,
}

impl Row {
    fn label(&self) -> String {
        let note = if self.from == self.to { " (skip)" } else { "" };
        format!("{} -> {}{note}", quoted(&self.from), quoted(&self.to))
    }
}

pub(super) struct Batch {
    dir: File,
    path: PathBuf,
    resolved: PathBuf,
    sources: BTreeMap<Id, Source>,
    rows: Vec<Row>,
}

fn transform(
    name: &str,
    directory: bool,
    fields: &[String; 5],
    index: usize,
) -> io::Result<String> {
    let [prefix, suffix, find, replacement, padding] = fields;
    let number = if padding.is_empty() {
        String::new()
    } else {
        let width = padding
            .parse::<usize>()
            .ok()
            .filter(|w| (1..=9).contains(w) && padding.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| Error::other("number width must be 1-9"))?;
        format!("{index:0width$}")
    };
    let stem = if directory {
        name
    } else {
        Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(name)
    };
    let ext = &name[stem.len()..];
    let base = if !find.is_empty() {
        stem.replace(find, replacement)
    } else if replacement.is_empty() {
        stem.to_owned()
    } else {
        return Err(Error::other("enter text to find"));
    };
    let dest = format!("{prefix}{base}{suffix}{number}{ext}");
    if dest.len() > 255
        || dest.trim().is_empty()
        || matches!(dest.as_str(), "." | "..")
        || dest.contains('/')
        || dest.chars().any(char::is_control)
    {
        return Err(Error::other("invalid destination name"));
    }
    Ok(dest)
}

impl Batch {
    pub(super) fn new(app: &App, fields: &[String; 5]) -> io::Result<Self> {
        if app.marked.len() > LIMIT {
            return Err(Error::other("mark at most 256 items"));
        }
        let items = app.targets();
        if items.is_empty() || (!app.marked.is_empty() && app.marked.len() != items.len()) {
            return Err(Error::other("no valid selection"));
        }
        app.check_dir()?;
        let mut batch = Self {
            dir: open_directory(&app.dir)?,
            path: app.dir.clone(),
            resolved: app.dir.canonicalize()?,
            sources: BTreeMap::new(),
            rows: Vec::new(),
        };
        let mut destinations = BTreeSet::new();
        for (i, entry) in items.iter().enumerate() {
            if entry.path.parent() != Some(&app.dir) {
                return Err(Error::other("wrong directory"));
            }
            let name = entry
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| {
                    !s.chars().any(char::is_control) && !s.trim().is_empty() && s.len() <= 255
                })
                .ok_or_else(|| Error::other("unsupported source name"))?;
            let to = transform(name, entry.directory, fields, i + 1)?;
            if !destinations.insert(to.clone()) {
                return Err(Error::other(format!(
                    "duplicate destination: {}",
                    quoted(&to)
                )));
            }
            let file = pin(&batch.dir, name)?;
            let expected = file.metadata()?;
            entry.check_metadata(&expected)?;
            let inode = id(&expected);
            batch
                .sources
                .entry(inode)
                .or_insert(Source { file, expected });
            batch.rows.push(Row {
                from: name.into(),
                to,
                inode,
            });
        }
        if batch.rows.iter().all(|r| r.from == r.to) {
            return Err(Error::other("no names would change"));
        }
        batch.preflight(app)?;
        Ok(batch)
    }

    fn check_parent(&self, app: &App) -> io::Result<()> {
        if self.path != app.dir
            || directory_id(&self.path)? != id(&self.dir.metadata()?)
            || self.path.canonicalize()? != self.resolved
        {
            return Err(Error::other("wrong or changed directory"));
        }
        app.check_dir()
    }

    fn check_source(&self, row: &Row) -> io::Result<()> {
        self.sources[&row.inode].check(&pin(&self.dir, &row.from)?.metadata()?, false)
    }

    pub(super) fn preflight(&self, app: &App) -> io::Result<()> {
        self.check_parent(app)?;
        let mut unseen: BTreeSet<_> = self.rows.iter().map(|r| self.path.join(&r.from)).collect();
        for entry in &app.items {
            unseen.remove(&entry.path);
        }
        if !unseen.is_empty() {
            return Err(Error::other("targets not visible; refresh or clear filter"));
        }
        for row in &self.rows {
            self.check_source(row)?;
            if row.from != row.to {
                match statat(&self.dir, row.to.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
                    Err(rustix::io::Errno::NOENT) => (),
                    Err(e) => return Err(e.into()),
                    Ok(_) => return Err(Error::other(format!("occupied: {}", quoted(&row.to)))),
                }
            }
        }
        Ok(())
    }

    pub(super) fn labels(&self) -> Vec<String> {
        self.rows.iter().map(Row::label).collect()
    }

    // Only after a full preflight. Leave exactly the remaining undo history
    // in self: completed changes (forward), or outstanding changes (undo).
    pub(super) fn execute(&mut self, app: &mut App, undo: bool) -> bool {
        self.rows.retain(|r| r.from != r.to);
        let total = self.rows.len();
        let mut done = 0;
        let mut failure = None;
        for row in &self.rows {
            let result = self
                .check_parent(app)
                .and_then(|_| self.check_source(row))
                .and_then(|_| {
                    renameat_with(
                        &self.dir,
                        row.from.as_str(),
                        &self.dir,
                        row.to.as_str(),
                        RenameFlags::NOREPLACE,
                    )?;
                    done += 1;
                    self.sources
                        .get_mut(&row.inode)
                        .unwrap()
                        .after_move(&self.dir, &row.to)
                });
            if let Err(e) = result {
                failure = Some(format!("{e}: {}", row.label()));
                break;
            }
        }
        let verb = if undo { "Undone" } else { "Renamed" };
        app.message = format!("{verb} {done}/{total}");
        if let Some(reason) = failure {
            app.message.push_str(&format!(" - {reason}"));
        }
        if done > 0 {
            let focus = self.path.join(&self.rows[0].to);
            let hidden = self.rows[..done].iter().any(|r| r.to.starts_with('.'));
            if let Err(e) = app.reveal(&focus, hidden) {
                app.message.push_str(&format!(" - refresh failed: {e}"));
            }
        }
        if undo {
            self.rows.drain(..done);
        } else {
            self.rows.truncate(done);
            for row in &mut self.rows {
                mem::swap(&mut row.from, &mut row.to);
            }
        }
        let retained: BTreeSet<_> = self.rows.iter().map(|row| row.inode).collect();
        self.sources.retain(|inode, _| retained.contains(inode));
        !self.rows.is_empty()
    }
}
