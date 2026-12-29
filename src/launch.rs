//! Parse OS-native paths before the terminal is put into raw mode.
use crate::fsx_func::App;
use std::{
    env,
    ffi::OsStr,
    io::{self, Write},
    path::Path,
};

const USAGE: &str = "Usage: fsx [--] [DIRECTORY]\n       fsx --select PATH\n       fsx --list-themes | -h | --help | -V | --version";

pub fn start() -> io::Result<Option<App>> {
    let args: Vec<_> = env::args_os().skip(1).take(3).collect();
    let directory = match args.as_slice() {
        [flag] if flag == "--list-themes" => {
            crate::theme::list(io::stdout().lock())?;
            return Ok(None);
        }
        [flag] if flag == "-h" || flag == "--help" => {
            writeln!(
                io::stdout().lock(),
                "FSX · terminal file manager\n\n{USAGE}\n\n\
                 Open DIRECTORY (default: current directory). Use -- before a name starting with '-'.\n\
                 --select PATH   Show an entry in its parent, without opening it.\n\
                 --list-themes   List theme names and families.\n\
                 -h, --help      Show this help.\n\
                 -V, --version   Show the package version.\n\n\
                 T themes: type to filter, arrows to preview, Enter saves, Esc cancels.\n\
                 FSX_THEME=paper sets the starting theme for one run.\n\
                 Kitty: select an image for a preview. FSX_IMAGES=off disables images.\n\
                 In FSX: ? for shortcuts, : for commands, q to quit.\n\
                 t new tab, \\ split, Tab focus, b places, f/F find name/text.\n\
                 ; quick pick, Z details, = compare split folders, 1-9 jump to tab.\n\
                 V view, I properties, z usage, M batch rename, U undo batch.\n\
                 y/x stage copy/cut, P review, p direct paste, D review Trash."
            )?;
            return Ok(None);
        }
        [flag] if flag == "-V" || flag == "--version" => {
            writeln!(io::stdout().lock(), "fsx {}", env!("CARGO_PKG_VERSION"))?;
            return Ok(None);
        }
        [flag, path] if flag == "--select" => return focus(Path::new(path)).map(Some),
        [] => OsStr::new("."),
        [flag] if flag == "--" => OsStr::new("."),
        [flag, path] if flag == "--" => path.as_os_str(),
        [path] if !path.as_encoded_bytes().starts_with(b"-") => path.as_os_str(),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    };
    App::new(Path::new(directory).canonicalize()?).map(Some)
}

fn focus(path: &Path) -> io::Result<App> {
    // Canonicalize only the parent: the final entry can be a broken symlink.
    let name = path
        .file_name()
        .filter(|_| !path.as_os_str().as_encoded_bytes().ends_with(b"/."))
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "--select needs an entry name")
        })?;
    let parent = path.parent().unwrap_or(Path::new(""));
    let dir = if parent.as_os_str().is_empty() {
        env::current_dir()?
    } else {
        parent.canonicalize()?
    };
    let target = dir.join(name);
    let mut app = App::new(dir)?;
    if name.as_encoded_bytes().starts_with(b".") {
        app.refresh(true)?;
    }
    let row = app
        .items
        .iter()
        .position(|item| item.path == target)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "selected entry not found"))?;
    app.items[row].check()?;
    app.select(row);
    Ok(app)
}
