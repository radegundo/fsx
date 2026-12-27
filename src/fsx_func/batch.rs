//! A successful rename updates ctime on *all* names for the same inode.
//! Pin only repeated identities, never trust a fresh lookup of a pending path.
use super::{Entry, Identity, identity};
use rustix::fs::{Mode, OFlags, open};
use std::{
    collections::BTreeMap,
    fs::{File, Metadata},
    io,
    os::unix::fs::MetadataExt,
};

struct Pinned {
    file: File,
    original: Metadata,
    expected: Option<Identity>,
}

impl Pinned {
    fn new(item: &Entry) -> io::Result<Self> {
        let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = File::from(open(&item.path, flags, Mode::empty())?);
        let original = file.metadata()?;
        if Some(identity(&original)) != item.identity || original.nlink() < 2 {
            return Err(io::Error::other("entry changed; refresh and select again"));
        }
        Ok(Self {
            file,
            original,
            expected: item.identity,
        })
    }

    fn after_move(&self) -> Option<Identity> {
        // Only accept the rename's ctime change. A failed stat or other
        // mutation leaves all remaining aliases ineligible, even on retry.
        let new = self.file.metadata().ok()?;
        let old = &self.original;
        (old.dev() == new.dev()
            && old.ino() == new.ino()
            && old.nlink() == new.nlink()
            && old.mode() == new.mode()
            && old.uid() == new.uid()
            && old.gid() == new.gid()
            && old.len() == new.len()
            && old.mtime() == new.mtime()
            && old.mtime_nsec() == new.mtime_nsec())
        .then(|| identity(&new))
    }
}

/// Errors during preflight abort the whole batch. A later error returns the
/// number already completed, leaving the failing and subsequent entries intact.
pub(crate) fn checked_batch(
    items: &mut [Entry],
    moving: bool,
    mut action: impl FnMut(&Entry) -> io::Result<()>,
) -> io::Result<(usize, Option<io::Error>)> {
    let mut groups = BTreeMap::new();
    for item in items.iter() {
        item.check()?;
        if moving {
            let id = item
                .identity
                .ok_or_else(|| io::Error::other("unknown entry"))?;
            // Keep a small marker for singletons. One descriptor per group,
            // not per name; hitting the fd limit fails before the first move.
            use std::collections::btree_map::Entry as Group;
            match groups.entry(id) {
                Group::Vacant(slot) => {
                    slot.insert(None);
                }
                Group::Occupied(mut slot) if slot.get().is_none() => {
                    slot.insert(Some(Box::new(Pinned::new(item)?)));
                }
                _ => {}
            }
        }
    }

    let mut done = 0;
    let mut failure = None;
    for item in items {
        let pin = item
            .identity
            .and_then(|id| groups.get_mut(&id))
            .and_then(Option::as_mut);
        if let Some(link) = pin.as_ref() {
            item.identity = link.expected;
        }
        // Propagate previous successful moves to pending clipboard entries
        // even after a collision. Do not execute any more operations.
        if failure.is_some() {
            continue;
        }
        if let Err(e) = item.check().and_then(|_| action(item)) {
            failure = Some(e);
            continue;
        }
        done += 1;
        if let Some(link) = pin {
            link.expected = link.after_move();
        }
    }
    Ok((done, failure))
}
