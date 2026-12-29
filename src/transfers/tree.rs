//! A bounded, no-follow snapshot. The same walk validates the whole queue
//! before writing, then checks each node again while copying.
use super::{Pulse, quoted};
use crate::transfer::unchanged;
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, mkdirat, open, openat, statat,
};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, OwnedFd},
    os::unix::ffi::OsStrExt,
    path::{Component, PathBuf},
};

type Id = (u64, u64);
fn id(stat: &Stat) -> Id {
    (stat.st_dev, stat.st_ino)
}

fn read_flags() -> OFlags {
    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
}

fn directory(parent: &File, name: &OsStr) -> io::Result<File> {
    Ok(openat(
        parent,
        name,
        read_flags() | OFlags::DIRECTORY,
        Mode::empty(),
    )?
    .into())
}

pub(super) struct Anchor {
    pub path: PathBuf,
    pub file: File,
}

impl Anchor {
    // Match the pinned staging or browsing descriptor, not just a pathname.
    pub fn check(&self, forbidden: &HashSet<Id>) -> io::Result<Id> {
        let mut current = File::from(open("/", read_flags() | OFlags::DIRECTORY, Mode::empty())?);
        for component in self.path.components() {
            match component {
                Component::RootDir => (),
                Component::Normal(name) => current = directory(&current, name)?,
                _ => return Err(io::Error::other("invalid directory path")),
            }
            if forbidden.contains(&id(&fstat(&current)?)) {
                return Err(io::Error::other("destination inside source"));
            }
        }
        let found = id(&fstat(&current)?);
        if !self.path.is_absolute() || found != id(&fstat(&self.file)?) {
            return Err(io::Error::other("directory changed; refresh first"));
        }
        Ok(found)
    }
}

pub(super) fn occupied(parent: &File, name: &OsStr) -> io::Result<bool> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(rustix::io::Errno::NOENT) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

// Two writes can share an inode, size and timestamps within one clock tick.
// Keep a single nonblocking event queue for the lifetime of the review. Watch
// each inode, not only its directory: writes through other hard links count.
pub(super) struct ReviewWatch(OwnedFd);

impl ReviewWatch {
    pub fn new() -> io::Result<Self> {
        inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)
            .map(Self)
            .map_err(|e| io::Error::other(format!("cannot monitor sources: {e}")))
    }

    fn watch(&self, file: &File, stat: &Stat) -> io::Result<()> {
        // Resolve only the pinned descriptor, never a reconstructed source path.
        unchanged(stat, &fstat(file)?)?;
        let flags = WatchFlags::MODIFY
            | WatchFlags::ATTRIB
            | WatchFlags::MOVE_SELF
            | WatchFlags::DELETE_SELF
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVE;
        inotify::add_watch(
            &self.0,
            format!("/proc/self/fd/{}", file.as_raw_fd()),
            flags,
        )
        .map_err(|e| io::Error::other(format!("cannot monitor source: {e}")))?;
        unchanged(stat, &fstat(file)?)
    }

    pub fn check(&self) -> io::Result<()> {
        // Any event, including overflow or a lost watch, invalidates the plan.
        match rustix::io::read(&self.0, &mut [0u8; 4096][..]) {
            Err(rustix::io::Errno::AGAIN) => Ok(()),
            Err(e) => Err(e.into()),
            Ok(_) => Err(io::Error::other("source changed; review again")),
        }
    }
}

pub(super) struct Node {
    pub name: OsString,
    pub bytes: u64,
    stat: Stat,
    children: Vec<Node>,
}

impl Node {
    pub fn id(&self) -> Id {
        id(&self.stat)
    }

    // A rename changes ctime on the moved inode. Detect aliases of
    // top-level move sources even when buried in another selected tree.
    // Include nested directories for descendant checks through mount aliases.
    pub fn index(&self, roots: &HashSet<Id>, directories: &mut HashSet<Id>) -> io::Result<()> {
        if FileType::from_raw_mode(self.stat.st_mode) == FileType::Directory {
            directories.insert(self.id());
            for child in &self.children {
                if roots.contains(&child.id()) {
                    return Err(io::Error::other("hard-link aliases: move one at a time"));
                }
                child.index(roots, directories)?;
            }
        }
        Ok(())
    }

    pub fn scan(
        parent: &File,
        name: &OsStr,
        depth: usize,
        pulse: &mut Pulse,
        watch: &ReviewWatch,
    ) -> io::Result<Self> {
        if depth > 64 || pulse.nodes >= 32768 {
            return Err(io::Error::other(
                "transfer limit: depth 64 or 32768 entries",
            ));
        }
        pulse.nodes += 1;
        pulse.tick(false)?;
        let stat = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let mut children = Vec::new();
        let mut bytes = 0u64;
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => {
                let file = File::from(openat(
                    parent,
                    name,
                    OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?);
                watch.watch(&file, &stat)?;
                bytes = stat.st_size.try_into().map_err(io::Error::other)?;
            }
            FileType::Directory => {
                let source = directory(parent, name)?;
                watch.watch(&source, &stat)?;
                for entry in Dir::read_from(&source)? {
                    let entry = entry?;
                    let raw = entry.file_name().to_bytes();
                    if !matches!(raw, b"." | b"..") {
                        let child = OsStr::from_bytes(raw);
                        let node = Self::scan(&source, child, depth + 1, pulse, watch)
                            .map_err(|e| context(child, e))?;
                        bytes = bytes
                            .checked_add(node.bytes)
                            .ok_or_else(|| io::Error::other("byte overflow"))?;
                        children.push(node);
                    }
                }
                unchanged(&stat, &fstat(&source)?)?;
            }
            _ => return Err(io::Error::other("link or special file refused")),
        }
        Ok(Self {
            name: name.into(),
            bytes,
            stat,
            children,
        })
    }

    pub fn check(&self, parent: &File) -> io::Result<()> {
        unchanged(
            &self.stat,
            &statat(parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)?,
        )
    }

    pub fn walk(
        &self,
        parent: &File,
        output: Option<(&File, &OsStr)>,
        pulse: &mut Pulse,
    ) -> io::Result<()> {
        pulse.tick(false)?;
        self.check(parent)?;
        if FileType::from_raw_mode(self.stat.st_mode) == FileType::Directory {
            let from = directory(parent, &self.name)?;
            unchanged(&self.stat, &fstat(&from)?)?;
            let dest = if let Some((to, name)) = output {
                mkdirat(to, name, Mode::RWXU)?;
                Some(directory(to, name)?)
            } else {
                None
            };
            for child in &self.children {
                child
                    .walk(
                        &from,
                        dest.as_ref().map(|d| (d, child.name.as_os_str())),
                        pulse,
                    )
                    .map_err(|e| context(&child.name, e))?;
            }
            unchanged(&self.stat, &fstat(&from)?)?;
            if let (Some((to, name)), Some(dest)) = (output, dest) {
                check_output(to, name, &dest)?;
            }
        } else if let Some((to, name)) = output {
            let mut input = File::from(openat(parent, &self.name, read_flags(), Mode::empty())?);
            unchanged(&self.stat, &fstat(&input)?)?;
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            let mode = Mode::from_raw_mode(self.stat.st_mode) & Mode::RWXU;
            let mut dest = File::from(openat(to, name, flags, mode)?);
            let mut left = self.bytes;
            while left != 0 {
                pulse.tick(false)?;
                let n = left.min(pulse.buffer.len() as u64) as usize;
                input.read_exact(&mut pulse.buffer[..n])?;
                let mut offset = 0;
                while offset < n {
                    let written = dest.write(&pulse.buffer[offset..n])?;
                    if written == 0 {
                        return Err(io::ErrorKind::WriteZero.into());
                    }
                    pulse.bytes += written as u64;
                    offset += written;
                }
                left -= n as u64;
            }
            if input.read(&mut [0])? != 0 {
                return Err(io::Error::other("source length changed during copy"));
            }
            unchanged(&self.stat, &fstat(&input)?)?;
            dest.sync_all()?;
            check_output(to, name, &dest)?;
        }
        self.check(parent)
    }
}

fn check_output(parent: &File, name: &OsStr, dest: &File) -> io::Result<()> {
    let path = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if id(&path) != id(&fstat(dest)?) {
        return Err(io::Error::other("output changed"));
    }
    Ok(())
}

pub(super) fn context(name: &OsStr, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", quoted(name)))
}
