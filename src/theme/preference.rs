//! One bounded, recognized theme ID, not arbitrary terminal escape sequences.
use super::{lookup, name};
use crate::config;
use rustix::fs::{AtFlags, FileType, FlockOperation, Mode, OFlags, flock, openat, statat};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
};

const NAME: &str = "theme";
const LIMIT: u64 = 64;

#[derive(PartialEq)]
struct Record {
    index: usize,
    inode: u64,
    changed: (i64, i64),
}

fn invalid() -> io::Error {
    io::Error::other("not a private FSX theme setting")
}

fn load(dir: &File) -> io::Result<Option<Record>> {
    let before = match statat(dir, NAME, AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        other => other?,
    };
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
        return Err(invalid());
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(openat(dir, NAME, flags, Mode::empty())?);
    let info = file.metadata()?;
    if !info.is_file()
        || info.nlink() != 1
        || info.uid() != dir.metadata()?.uid()
        || info.mode() & 0o7777 != 0o600
        || info.len() > LIMIT
    {
        return Err(invalid());
    }
    let mut raw = String::new();
    file.take(LIMIT + 1).read_to_string(&mut raw)?;
    if raw.len() as u64 != info.len() {
        return Err(invalid());
    }
    let id = raw.strip_suffix('\n').unwrap_or(&raw);
    Ok(Some(Record {
        index: lookup(id).ok_or_else(invalid)?,
        inode: info.ino(),
        changed: (info.ctime(), info.ctime_nsec()),
    }))
}

pub(super) fn read() -> Option<usize> {
    let dir = config::directory(false).ok()?;
    Some(load(&dir).ok()??.index)
}

pub fn save(index: usize) -> io::Result<()> {
    let dir = config::directory(true)?;
    flock(&dir, FlockOperation::NonBlockingLockExclusive)?;
    let previous = load(&dir)?;
    if previous.as_ref().is_some_and(|p| p.index == index) {
        return Ok(());
    }
    let bytes = format!("{}\n", name(index));
    config::replace(
        &dir,
        NAME,
        ".theme.new",
        bytes.as_bytes(),
        previous.is_none(),
        || Ok(load(&dir)? == previous),
    )
}
