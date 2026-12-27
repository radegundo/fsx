//! One cooperative, descriptor-relative walk per query. No terminal work here.
use super::query::{Query, highlight};
use crate::fsx_func::{App, escaped};
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, fstat, openat, statat};
use std::{
    borrow::Cow,
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

const MAX_SEEN: usize = 20_000;
const MAX_HITS: usize = 512;
const MAX_DEPTH: usize = 48;
const MAX_FILE: usize = 256 * 1024;
const MAX_READ: usize = 64 * 1024 * 1024;

fn flags() -> OFlags {
    OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NOCTTY
}

fn directory(path: &Path) -> io::Result<File> {
    // Browse may have entered through a directory symlink. Refuse even
    // intermediate links; O_PATH needs no read access to ancestors.
    let mut fd = openat(CWD, "/", OFlags::PATH | OFlags::DIRECTORY, Mode::empty())?;
    for name in path.strip_prefix("/").map_err(io::Error::other)?.iter() {
        fd = openat(
            &fd,
            name,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
    }
    Ok(openat(fd, ".", flags() | OFlags::DIRECTORY, Mode::empty())?.into())
}

fn same(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

fn check(before: &Stat, now: &Stat) -> io::Result<()> {
    if !same(before, now)
        || before.st_ctime != now.st_ctime
        || before.st_ctime_nsec != now.st_ctime_nsec
    {
        return Err(io::Error::other("entry changed"));
    }
    Ok(())
}

pub(super) struct Hit {
    path: PathBuf,
    parent: (u64, u64),
    stamp: Stat,
    pub label: String,
    pub parts: [String; 3],
}

impl Hit {
    fn verify(&self, parent: &File) -> io::Result<()> {
        let stat = fstat(parent)?;
        if (stat.st_dev, stat.st_ino) != self.parent {
            return Err(io::Error::other("parent changed"));
        }
        let name = self.path.file_name().unwrap();
        check(
            &self.stamp,
            &statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?,
        )
    }

    pub fn reveal(&self, app: &mut App) -> io::Result<()> {
        app.check_dir()?;
        let dir = self.path.parent().unwrap();
        self.verify(&directory(dir)?)?;
        // Never allow the normal Browse fallback to row zero. Check the
        // actual candidate snapshot before replacing any existing state.
        app.reveal_hit(dir.to_owned(), &self.path, MAX_SEEN, |fd, entry| {
            let item = entry.ok_or_else(|| io::Error::other("missing hit"))?;
            self.verify(fd)?;
            item.check()
        })
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Counts {
    pub seen: usize,
    pub hidden: usize,
    pub links: usize,
    pub special: usize,
    pub binary: usize,
    pub large: usize,
    pub depth: usize,
    pub errors: usize,
    pub limit: Option<&'static str>,
}

#[derive(Default)]
struct Pending {
    hits: Vec<Hit>,
    counts: Counts,
}

#[derive(Default, Clone)]
struct Shared {
    stop: Arc<AtomicBool>,
    pending: Arc<Mutex<Pending>>,
}

pub(super) struct Job {
    shared: Shared,
    thread: Option<JoinHandle<io::Result<()>>>,
}

impl Job {
    pub fn start(app: &App, query: Query) -> io::Result<Self> {
        let pinned = app.directory.try_clone()?;
        let root = app.dir.clone();
        let hidden = app.hidden;
        let shared = Shared::default();
        let mut walk = Walk {
            query,
            hidden,
            root,
            shared: shared.clone(),
            counts: Counts::default(),
            hits: 0,
            bytes: 0,
        };
        let thread = thread::Builder::new()
            .name("finder".into())
            .spawn(move || {
                let root = directory(&walk.root)?;
                if !same(&fstat(&root)?, &fstat(&pinned)?) {
                    return Err(io::Error::other("directory changed; refresh first"));
                }
                let result = walk.visit(&root, Path::new(""), 0);
                walk.publish();
                result
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn tick(&mut self, hits: &mut Vec<Hit>, counts: &mut Counts) -> io::Result<bool> {
        let done = self.thread.as_ref().unwrap().is_finished();
        let mut pending = self
            .shared
            .pending
            .lock()
            .map_err(|_| io::Error::other("finder interrupted"))?;
        hits.append(&mut pending.hits);
        *counts = pending.counts;
        drop(pending);
        if done {
            self.thread
                .take()
                .unwrap()
                .join()
                .map_err(|_| io::Error::other("finder interrupted"))??;
        }
        Ok(done)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Walk {
    query: Query,
    hidden: bool,
    root: PathBuf,
    shared: Shared,
    counts: Counts,
    hits: usize,
    bytes: usize,
}

impl Walk {
    fn publish(&self) {
        self.shared.pending.lock().unwrap().counts = self.counts;
    }

    fn stopped(&self) -> bool {
        self.counts.limit.is_some() || self.shared.stop.load(Ordering::Relaxed)
    }

    fn hit(&mut self, mut hit: Hit) {
        hit.path = self.root.join(hit.path);
        self.hits += 1;
        if self.hits == MAX_HITS {
            self.counts.limit = Some("hits");
        }
        let mut pending = self.shared.pending.lock().unwrap();
        pending.counts = self.counts;
        pending.hits.push(hit);
    }

    fn visit(&mut self, fd: &File, relative: &Path, depth: usize) -> io::Result<()> {
        let dir = fstat(fd)?;
        let parent = (dir.st_dev, dir.st_ino);
        for child in Dir::read_from(fd)? {
            if self.stopped() {
                break;
            }
            let child = child?;
            let bytes = child.file_name().to_bytes();
            if matches!(bytes, b"." | b"..") {
                continue;
            }
            if self.counts.seen == MAX_SEEN {
                self.counts.limit = Some("entries");
                break;
            }
            self.counts.seen += 1;
            if self.counts.seen % 32 == 0 {
                self.publish();
            }
            if !self.hidden && bytes.starts_with(b".") {
                self.counts.hidden += 1;
                continue;
            }
            let name = OsStr::from_bytes(bytes);
            let path = relative.join(name);
            if self.root.as_os_str().len() + path.as_os_str().len() + 1 >= 4096
                || self.entry(fd, parent, &path, depth).is_err()
            {
                self.counts.errors += 1;
            }
        }
        Ok(())
    }

    fn entry(
        &mut self,
        fd: &File,
        parent: (u64, u64),
        path: &Path,
        depth: usize,
    ) -> io::Result<()> {
        let name = path.file_name().unwrap();
        let stamp = statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(stamp.st_mode);
        if !self.query.text {
            let text = name
                .to_str()
                .map_or_else(|| Cow::Owned(escaped(name)), Cow::Borrowed);
            if let Some(range) = self.query.find(&text) {
                let mut label = escaped(path.parent().unwrap().as_os_str());
                if !label.is_empty() {
                    label.push('/');
                }
                let mut parts = if matches!(text, Cow::Borrowed(_)) {
                    highlight(&text, range, false)
                } else {
                    // Invalid native bytes were already escaped above.
                    [
                        text[..range.start].into(),
                        text[range.clone()].into(),
                        text[range.end..].into(),
                    ]
                };
                match kind {
                    FileType::Directory => parts[2].push('/'),
                    FileType::Symlink => parts[2].push('@'),
                    _ => (),
                }
                self.hit(Hit {
                    path: path.to_owned(),
                    parent,
                    stamp,
                    label,
                    parts,
                });
            }
        }
        if self.stopped() {
            return Ok(());
        }
        match kind {
            FileType::Directory if depth >= MAX_DEPTH => self.counts.depth += 1,
            FileType::Directory => {
                let sub = File::from(openat(
                    fd,
                    name,
                    flags() | OFlags::DIRECTORY,
                    Mode::empty(),
                )?);
                check(&stamp, &fstat(&sub)?)?;
                self.visit(&sub, path, depth + 1)?;
            }
            FileType::Symlink => self.counts.links += 1,
            FileType::RegularFile if self.query.text => self.content(fd, parent, path, stamp)?,
            FileType::RegularFile => (),
            _ => self.counts.special += 1,
        }
        Ok(())
    }

    fn content(
        &mut self,
        fd: &File,
        parent: (u64, u64),
        path: &Path,
        stamp: Stat,
    ) -> io::Result<()> {
        let size = stamp.st_size as usize;
        if size > MAX_FILE {
            self.counts.large += 1;
            return Ok(());
        }
        let mut file = File::from(openat(
            fd,
            path.file_name().unwrap(),
            flags(),
            Mode::empty(),
        )?);
        check(&stamp, &fstat(&file)?)?;
        if size > MAX_READ - self.bytes {
            self.counts.limit = Some("bytes");
            return Ok(());
        }
        let mut bytes = vec![0; size];
        for chunk in bytes.chunks_mut(16 * 1024) {
            if self.stopped() {
                return Ok(());
            }
            self.bytes += chunk.len();
            file.read_exact(chunk)?;
        }
        check(&stamp, &fstat(&file)?)?;
        let Some(text) = std::str::from_utf8(&bytes)
            .ok()
            .filter(|_| !bytes.contains(&0))
        else {
            self.counts.binary += 1;
            return Ok(());
        };
        for (i, line) in text.lines().enumerate() {
            if self.stopped() {
                break;
            }
            if let Some(range) = self.query.find(line) {
                let label = format!("{}:{}  ", escaped(path.as_os_str()), i + 1);
                self.hit(Hit {
                    path: path.to_owned(),
                    parent,
                    stamp,
                    label,
                    parts: highlight(line, range, true),
                });
            }
        }
        Ok(())
    }
}
