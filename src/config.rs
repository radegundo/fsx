//! Private, descriptor-relative storage shared by bookmarks and appearance.
use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, mkdirat, open, openat, renameat_with, statat, unlinkat,
};
use std::{
    env,
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Component, PathBuf},
};

fn config() -> io::Result<PathBuf> {
    let path = match env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env::var_os("HOME").ok_or_else(|| io::Error::other("no HOME"))?)
            .join(".config"),
    };
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.as_os_str().len() > 4095
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(io::Error::other("unsafe configuration path"));
    }
    Ok(path)
}

// Walk from /: O_NOFOLLOW on the last component alone would still allow
// redirection through an earlier symlink. Create only the config leaf and fsx.
pub fn directory(create: bool) -> io::Result<File> {
    let path = config()?;
    let flags = OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut dir = File::from(open("/", OFlags::PATH | flags, Mode::empty())?);
    let mut parts = path.components().skip(1).peekable();
    while let Some(part) = parts.next() {
        let name = part.as_os_str();
        if create && parts.peek().is_none() {
            ensure_dir(&dir, name)?;
        }
        dir = File::from(openat(&dir, name, OFlags::PATH | flags, Mode::empty())?);
    }
    let base = dir.metadata()?;
    if base.mode() & 0o022 != 0 {
        return Err(io::Error::other("shared configuration directory"));
    }
    if create {
        ensure_dir(&dir, OsStr::new("fsx"))?;
    }
    let dir = File::from(openat(&dir, "fsx", OFlags::RDONLY | flags, Mode::empty())?);
    let info = dir.metadata()?;
    if info.uid() != base.uid() || info.mode() & 0o777 != 0o700 {
        return Err(io::Error::other("need a private fsx directory (0700)"));
    }
    Ok(dir)
}

fn ensure_dir(parent: &File, name: &OsStr) -> io::Result<()> {
    match mkdirat(parent, name, Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

// Caller holds the directory lock from read through rename. Never truncate
// an existing file; revalidate both the old record and our staging inode.
pub fn replace(
    dir: &File,
    name: &str,
    staging: &str,
    bytes: &[u8],
    create: bool,
    unchanged: impl FnOnce() -> io::Result<bool>,
) -> io::Result<()> {
    let flags = OFlags::WRONLY | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    let mut file = File::from(openat(dir, staging, flags, Mode::RUSR | Mode::WUSR)?);
    let info = file.metadata()?;
    let still_ours = || {
        statat(dir, staging, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|s| s.st_dev == info.dev() && s.st_ino == info.ino() && s.st_nlink == 1)
    };
    let result = (|| -> io::Result<()> {
        if info.mode() & 0o777 != 0o600 || info.uid() != dir.metadata()?.uid() {
            return Err(io::Error::other("cannot create private setting"));
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        if !unchanged()? || !still_ours() {
            return Err(io::Error::other(format!("{name} changed; reopen")));
        }
        let flags = if create {
            RenameFlags::NOREPLACE
        } else {
            RenameFlags::empty()
        };
        renameat_with(dir, staging, dir, name, flags)?;
        Ok(())
    })();
    if result.is_err() && still_ours() {
        let _ = unlinkat(dir, staging, AtFlags::empty());
    }
    result?;
    dir.sync_all()
}
