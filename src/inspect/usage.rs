//! Descriptor-relative, depth-first logical sizes. Only directories are opened.
use crate::fsx_func::escaped;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, openat, statat};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    ffi::{CStr, OsString},
    fs::File,
    io,
    os::unix::ffi::OsStringExt,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 64;
const TOP: usize = 256;

// Evict the smallest total first, breaking ties by native name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Child {
    bytes: Reverse<u128>,
    name: OsString,
    files: usize,
    errors: usize,
    suffix: &'static str,
}

#[derive(Default)]
struct Usage {
    seen: usize,
    bytes: u128,
    files: usize,
    dirs: usize,
    links: usize,
    special: usize,
    errors: usize,
    first_error: Option<io::Error>,
    limited: bool,
    children: usize,
    largest: BinaryHeap<Child>,
}

struct Scan<'a> {
    cancel: &'a AtomicBool,
    progress: &'a AtomicUsize,
    usage: Usage,
}

pub(super) fn scan(
    root: File,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> io::Result<Vec<String>> {
    let mut scan = Scan {
        cancel,
        progress,
        usage: Usage::default(),
    };
    let initial = fstat(&root)?;
    if let Err(error) = scan.walk(root, &initial, 0) {
        scan.usage.record(error);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(scan.usage.lines())
}

fn check(dir: &File, expected: &Stat) -> io::Result<()> {
    let m = fstat(dir)?;
    if (m.st_dev, m.st_ino, m.st_ctime, m.st_ctime_nsec)
        != (
            expected.st_dev,
            expected.st_ino,
            expected.st_ctime,
            expected.st_ctime_nsec,
        )
    {
        return Err(io::Error::other("directory changed during scan"));
    }
    Ok(())
}

impl Scan<'_> {
    fn walk(&mut self, dir: File, expected: &Stat, depth: usize) -> io::Result<()> {
        check(&dir, expected)?;
        for entry in Dir::read_from(&dir)? {
            if self.cancel.load(Ordering::Relaxed) || self.usage.limited {
                return Ok(());
            }
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            if self.usage.seen == MAX_ENTRIES {
                self.usage.limited = true;
                return Ok(());
            }
            self.usage.seen += 1;
            self.progress.store(self.usage.seen, Ordering::Relaxed);

            // A direct child's whole subtree is contiguous in this walk.
            let before = (self.usage.bytes, self.usage.files, self.usage.errors);
            let suffix = self.visit(&dir, name, depth).unwrap_or_else(|error| {
                self.usage.record(error);
                " [partial]"
            });
            if depth == 0 {
                let u = &mut self.usage;
                u.children += 1;
                u.largest.push(Child {
                    bytes: Reverse(u.bytes - before.0),
                    name: OsString::from_vec(name.to_bytes().to_vec()),
                    files: u.files - before.1,
                    errors: u.errors - before.2,
                    suffix,
                });
                if u.largest.len() > TOP {
                    u.largest.pop();
                }
            }
        }
        check(&dir, expected)
    }

    fn visit(&mut self, dir: &File, name: &CStr, depth: usize) -> io::Result<&'static str> {
        let m = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        match FileType::from_raw_mode(m.st_mode) {
            FileType::Directory => {
                self.usage.dirs += 1;
                if depth == MAX_DEPTH {
                    return Err(io::Error::other(format!("depth limit {MAX_DEPTH}")));
                }
                let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                let child = openat(dir, name, flags, Mode::empty())?;
                self.walk(child.into(), &m, depth + 1)?;
                Ok("/")
            }
            FileType::RegularFile => {
                self.usage.files += 1;
                self.usage.bytes += m.st_size.max(0) as u128;
                Ok("")
            }
            FileType::Symlink => {
                self.usage.links += 1;
                Ok("@")
            }
            _ => {
                self.usage.special += 1;
                Ok(" [special]")
            }
        }
    }
}

fn human(bytes: u128) -> String {
    u64::try_from(bytes).map_or_else(
        |_| format!("{:.1} EiB", bytes as f64 / (1_u64 << 60) as f64),
        super::human,
    )
}

impl Usage {
    fn record(&mut self, error: io::Error) {
        self.errors += 1;
        self.first_error.get_or_insert(error);
    }

    fn lines(self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.limited {
            lines.push(format!("Partial: entry limit {MAX_ENTRIES}"));
        }
        if let Some(error) = self.first_error {
            lines.push(format!("Partial: {error}"));
        }
        lines.extend([
            format!("Total: {} bytes ({})", self.bytes, human(self.bytes)),
            format!(
                "Files {}  Dirs {}  Errors {}",
                self.files, self.dirs, self.errors
            ),
            format!("Skipped: {} links, {} special", self.links, self.special),
            "Logical size per name, including hidden".into(),
            format!("Largest {}/{} children", self.largest.len(), self.children),
        ]);
        for (i, child) in self.largest.into_sorted_vec().into_iter().enumerate() {
            let bytes = child.bytes.0;
            lines.push(format!(
                "{}. {}  {}{}  {bytes} bytes  {} files  {} errors",
                i + 1,
                human(bytes),
                escaped(&child.name),
                child.suffix,
                child.files,
                child.errors
            ));
        }
        lines
    }
}
