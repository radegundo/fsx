//! One-shot clipboard. A cut is only a pending rename, never copy + unlink.
use crate::fsx_func::{App, Entry, checked_batch, directory_id, open_directory};
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, mkdirat, openat, readlinkat, statat,
    symlinkat,
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    sync::Arc,
};

pub struct Clipboard {
    pub(crate) source: Arc<File>,
    pub(crate) cut: bool,
    pub(crate) items: Vec<Entry>,
}

impl Clipboard {
    pub fn label(&self) -> String {
        format!(
            "{} {}",
            if self.cut { "Cut" } else { "Copy" },
            self.items.len()
        )
    }
}

impl App {
    pub fn stage(&mut self, cut: bool) -> io::Result<()> {
        self.clipboard = None;
        self.check_dir()?;
        let items = self.targets();
        if items.is_empty() {
            return Err(io::Error::other("nothing to transfer"));
        }
        for item in &items {
            item.check()?;
        }
        self.marked.clear();
        let clip = Clipboard {
            cut,
            items,
            source: self.directory.clone(),
        };
        self.message = format!("{} · p paste here · P review · u clear", clip.label());
        self.clipboard = Some(clip);
        Ok(())
    }

    pub fn paste(&mut self) -> io::Result<()> {
        self.check_dir()?;
        let mut clip = self
            .clipboard
            .take()
            .ok_or_else(|| io::Error::other("clipboard empty"))?;
        let original = clip.source.metadata()?;
        let source_id = (original.dev(), original.ino());
        let total = clip.items.len();
        let (done, failure) = checked_batch(&mut clip.items, clip.cut, |item| {
            self.check_dir()?;
            transfer(item, &self.dir, clip.cut, source_id)
        })?;
        let verb = if clip.cut { "Moved" } else { "Copied" };
        self.message = format!("{verb} {done}/{total}");
        let pasted = &clip.items[..done];
        let show_hidden = pasted.iter().any(|entry| entry.label.starts_with('.'));
        let first = pasted
            .first()
            .and_then(|entry| entry.path.file_name())
            .map(|name| self.dir.join(name));
        if let Some(error) = failure {
            self.message
                .push_str(&format!(" · {error} · {}", clip.items[done].label));
            if !clip.cut {
                self.message.push_str(" · check for partial copy");
            }
            clip.items.drain(..done);
            self.clipboard = Some(clip);
        }
        let refresh = match first {
            Some(path) => self.reveal(&path, show_hidden),
            None => self.refresh(self.hidden),
        };
        if let Err(e) = refresh {
            self.message.push_str(&format!(" · refresh failed: {e}"));
        }
        Ok(())
    }
}

fn transfer(item: &Entry, dir: &Path, cut: bool, source_id: (u64, u64)) -> io::Result<()> {
    item.check()?;
    let src = &item.path;
    let parent = src
        .parent()
        .ok_or_else(|| io::Error::other("no source parent"))?;
    let name = src
        .file_name()
        .ok_or_else(|| io::Error::other("no source name"))?;
    // Even an identical hard link in a replaced parent is not the staged path.
    if directory_id(parent)? != source_id {
        return Err(io::Error::other("source directory changed; stage again"));
    }
    if source_id == directory_id(dir)? {
        return Err(io::Error::other("source and destination are the same"));
    }
    if item.directory {
        let id = directory_id(src)?;
        for ancestor in dir.canonicalize()?.ancestors() {
            if directory_id(ancestor)? == id {
                return Err(io::Error::other("destination inside source"));
            }
        }
    }
    if cut {
        return item.move_to(&dir.join(name));
    }
    let from = open_directory(parent)?;
    let to = open_directory(dir)?;
    item.check()?;
    copy_entry(&from, &to, name, 0)
}

pub(crate) fn unchanged(before: &Stat, after: &Stat) -> io::Result<()> {
    if before.st_dev != after.st_dev
        || before.st_ino != after.st_ino
        || before.st_ctime != after.st_ctime
        || before.st_ctime_nsec != after.st_ctime_nsec
    {
        return Err(io::Error::other("source changed during copy"));
    }
    Ok(())
}

// Resolve each component relative to open directories. Never merge with an
// existing tree, traverse a link, or remove possibly unrelated paths on error.
fn copy_entry(from: &File, to: &File, name: &OsStr, depth: usize) -> io::Result<()> {
    if depth > 128 {
        return Err(io::Error::other("copy depth exceeds 128"));
    }
    let meta = statat(from, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let read = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    match FileType::from_raw_mode(meta.st_mode) {
        FileType::Symlink => {
            let target = readlinkat(from, name, Vec::new())?;
            unchanged(&meta, &statat(from, name, AtFlags::SYMLINK_NOFOLLOW)?)?;
            symlinkat(target.as_c_str(), to, name)?;
        }
        FileType::Directory => {
            let flags = read | OFlags::DIRECTORY;
            let source = File::from(openat(from, name, flags, Mode::empty())?);
            unchanged(&meta, &fstat(&source)?)?;
            mkdirat(to, name, Mode::RWXU)?;
            let dest = File::from(openat(to, name, flags, Mode::empty())?);
            for child in Dir::read_from(&source)? {
                let child = child?;
                let bytes = child.file_name().to_bytes();
                if !matches!(bytes, b"." | b"..") {
                    copy_entry(&source, &dest, OsStr::from_bytes(bytes), depth + 1)?;
                }
            }
            unchanged(&meta, &fstat(&source)?)?;
        }
        FileType::RegularFile => {
            let source = File::from(openat(from, name, read, Mode::empty())?);
            unchanged(&meta, &fstat(&source)?)?;
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
            let mode = Mode::from_raw_mode(meta.st_mode) & Mode::RWXU;
            let mut dest = File::from(openat(to, name, flags, mode)?);
            let len = meta.st_size as u64;
            let written = io::copy(&mut (&source).take(len.saturating_add(1)), &mut dest)?;
            if written != len {
                return Err(io::Error::other("source length changed during copy"));
            }
            unchanged(&meta, &fstat(&source)?)?;
            dest.sync_all()?;
        }
        _ => return Err(io::Error::other("cannot copy special file")),
    }
    Ok(())
}
