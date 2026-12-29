//! Explicit bookmarks only. NUL separates native Unix paths (including newlines).
use crate::config::directory;
use rustix::fs::{AtFlags, FileType, FlockOperation, Mode, OFlags, flock, openat, statat};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

const MAGIC: &[u8] = b"FSX-PLACES-1\0";
const LIMIT: usize = 64 * 1024;
const NAME: &str = "bookmarks";
const NEW: &str = ".bookmarks.new";
type Id = (u64, u64);

#[derive(PartialEq)]
struct Version {
    directory: Id,
    file: Id,
    ctime: (i64, i64),
}

#[derive(Default, PartialEq)]
pub(super) struct Store {
    pub(super) paths: Vec<PathBuf>,
    pub(super) ids: Vec<Id>,
    // Include the directory and file identities, not just the list displayed.
    version: Option<Version>,
}

fn invalid() -> io::Error {
    io::Error::other("invalid or oversized bookmark store")
}

fn changed() -> io::Error {
    io::Error::other("bookmarks changed; reopen Places")
}

fn validate(paths: &[PathBuf]) -> io::Result<()> {
    if paths.len() > 128 {
        return Err(invalid());
    }
    for (index, path) in paths.iter().enumerate() {
        let bytes = path.as_os_str().as_bytes();
        if !path.is_absolute()
            || bytes.len() > 4095
            || bytes.contains(&0)
            || bytes != b"/"
                && bytes[1..]
                    .split(|&c| c == b'/')
                    .any(|p| matches!(p, b"" | b"." | b".."))
            || paths[..index].contains(path)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn read_id(input: &mut &[u8]) -> io::Result<u64> {
    let mut bytes = [0; 8];
    input.read_exact(&mut bytes).map_err(|_| invalid())?;
    Ok(u64::from_le_bytes(bytes))
}

impl Store {
    pub(super) fn read() -> io::Result<Self> {
        match directory(false) {
            Ok(dir) => Self::load(&dir),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn load(dir: &File) -> io::Result<Self> {
        let before = match statat(dir, NAME, AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => return Ok(Self::default()),
            other => other?,
        };
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
            return Err(invalid());
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = File::from(openat(dir, NAME, flags, Mode::empty())?);
        let info = file.metadata()?;
        let parent = dir.metadata()?;
        if !info.is_file()
            || info.nlink() != 1
            || info.uid() != parent.uid()
            || info.mode() & 0o7777 != 0o600
            || info.len() > LIMIT as u64
        {
            return Err(io::Error::other(
                "need private bookmarks (0600, max 64 KiB)",
            ));
        }
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != info.len() {
            return Err(changed());
        }
        let mut body = bytes.strip_prefix(MAGIC).ok_or_else(invalid)?;
        let mut paths = Vec::new();
        let mut ids = Vec::new();
        while !body.is_empty() {
            if paths.len() == 128 {
                return Err(invalid());
            }
            let dev = read_id(&mut body)?;
            let ino = read_id(&mut body)?;
            let end = body.iter().position(|&b| b == 0).ok_or_else(invalid)?;
            paths.push(PathBuf::from(OsStr::from_bytes(&body[..end])));
            ids.push((dev, ino));
            body = &body[end + 1..];
        }
        validate(&paths)?;
        Ok(Self {
            paths,
            ids,
            version: Some(Version {
                directory: (parent.dev(), parent.ino()),
                file: (info.dev(), info.ino()),
                ctime: (info.ctime(), info.ctime_nsec()),
            }),
        })
    }

    pub(super) fn add(path: &Path, id: Id) -> io::Result<()> {
        let dir = directory(true)?;
        flock(&dir, FlockOperation::NonBlockingLockExclusive)?;
        let store = Self::load(&dir)?;
        let mut paths = store.paths.clone();
        let mut ids = store.ids.clone();
        if paths.iter().any(|p| p == path) {
            return Err(io::Error::other("already bookmarked"));
        }
        paths.push(path.to_owned());
        ids.push(id);
        store.save(&dir, &paths, &ids)
    }

    pub(super) fn remove(&self, index: usize) -> io::Result<()> {
        let mut paths = self.paths.clone();
        if index >= paths.len() {
            return Err(changed());
        }
        paths.remove(index);
        let mut ids = self.ids.clone();
        ids.remove(index);
        let dir = directory(false)?;
        flock(&dir, FlockOperation::NonBlockingLockExclusive)?;
        if Self::load(&dir)? != *self {
            return Err(changed());
        }
        self.save(&dir, &paths, &ids)
    }

    // Cooperating writers hold the directory lock from read through rename.
    // Never truncate an existing path, not even our own staging name.
    fn save(&self, dir: &File, paths: &[PathBuf], ids: &[Id]) -> io::Result<()> {
        validate(paths)?;
        let mut bytes = MAGIC.to_vec();
        for (path, (dev, ino)) in paths.iter().zip(ids) {
            bytes.extend_from_slice(&dev.to_le_bytes());
            bytes.extend_from_slice(&ino.to_le_bytes());
            bytes.extend_from_slice(path.as_os_str().as_bytes());
            bytes.push(0);
        }
        if bytes.len() > LIMIT {
            return Err(invalid());
        }
        crate::config::replace(dir, NAME, NEW, &bytes, self.version.is_none(), || {
            Ok(Self::load(dir)? == *self)
        })
    }
}
