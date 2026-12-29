//! Own the terminal for one invocation, including excursions to external programs.
use crate::fsx_func::App;
use crossterm::{
    cursor::Show,
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{DefaultTerminal, Terminal, backend::CrosstermBackend};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    flag,
};
use std::{
    env, io,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub struct Session {
    original: Termios,
    stop: Arc<AtomicBool>,
}

impl Session {
    pub fn new() -> io::Result<Self> {
        use rustix::fs::{OFlags, fcntl_getfl, fstat};
        let input = io::stdin();
        let output = io::stdout();
        let original = tcgetattr(input.lock())?;
        tcgetattr(output.lock())?;
        let a = fstat(&input)?;
        let b = fstat(&output)?;
        if (a.st_dev, a.st_ino, a.st_rdev) != (b.st_dev, b.st_ino, b.st_rdev)
            || fcntl_getfl(&input)? & OFlags::ACCMODE == OFlags::WRONLY
            || fcntl_getfl(&output)? & OFlags::ACCMODE == OFlags::RDONLY
        {
            return Err(io::Error::other(
                "FSX needs input and output on the same terminal",
            ));
        }
        let stop = Arc::new(AtomicBool::new(false));
        for signal in [SIGHUP, SIGINT, SIGTERM] {
            flag::register(signal, stop.clone())?;
        }
        Ok(Self { original, stop })
    }

    pub fn enter(&self) -> io::Result<DefaultTerminal> {
        // A child may exit without restoring its own terminal settings.
        tcsetattr(io::stdin(), OptionalActions::Now, &self.original)?;
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
        Terminal::new(CrosstermBackend::new(io::stdout()))
    }

    fn leave(&self) -> io::Result<()> {
        let raw = disable_raw_mode();
        let screen = execute!(
            io::stdout(),
            DisableBracketedPaste,
            Show,
            LeaveAlternateScreen
        );
        tcsetattr(io::stdin(), OptionalActions::Now, &self.original)?;
        raw.and(screen)
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn busy_timeout(&self) -> io::Result<bool> {
        Ok(!self.stopping() && !event::poll(Duration::from_millis(40))?)
    }

    pub fn next_event(&self, drawn: ratatui::layout::Rect) -> io::Result<Option<Event>> {
        while !self.stopping() {
            if event::poll(Duration::from_millis(200))? {
                return event::read().map(Some);
            }
            // Detached sessions may share the PTY but never receive SIGWINCH.
            // Check on the existing idle tick, without consuming the next key.
            let (cols, rows) = crossterm::terminal::size()?;
            if (cols, rows) != (drawn.width, drawn.height) {
                return Ok(Some(Event::Resize(cols, rows)));
            }
        }
        Ok(None)
    }

    pub fn launch(
        &self,
        app: &mut App,
        terminal: &mut DefaultTerminal,
        edit: bool,
    ) -> io::Result<()> {
        let Some(item) = app.current() else {
            app.message = "No file selected".into();
            return Ok(());
        };
        if let Err(e) = app.check_dir().and_then(|_| item.check()) {
            app.message = format!("Cannot launch: {e}");
            return Ok(());
        }
        if !item.path.is_file() {
            app.message = "Select a regular file".into();
            return Ok(());
        }
        let program = if edit {
            ["VISUAL", "EDITOR"]
                .into_iter()
                .filter_map(env::var_os)
                .find(|name| !name.is_empty())
                .unwrap_or_else(|| "vi".into())
        } else {
            "xdg-open".into()
        };
        self.leave()?;
        let result = Command::new(program).arg(&item.path).status();
        *terminal = self.enter()?;
        // Never rely on a terminal clearing the previous alternate buffer.
        // A fresh Ratatui diff skips blanks, including spaces in errors.
        terminal.clear()?;
        app.message = match result {
            Ok(status) if status.success() => "Returned to FSX".into(),
            Ok(status) => format!("Program failed: {status}"),
            Err(e) => format!("Cannot launch program: {e}"),
        };
        if let Err(e) = app.refresh(app.hidden) {
            app.message.push_str(&format!(" · refresh failed: {e}"));
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}
