# fsx

A keyboard-driven Linux file manager built with Rust, Ratatui and Crossterm.
Browse the parent, current directory and preview side by side. Narrow terminals
drop the side panes first. Press **?** for shortcuts and **q** to quit.

## Build and run

Tested on Linux x86-64 with Rust and Cargo 1.85.1 (edition 2024). Run these
commands from the repository root in an interactive UTF-8 terminal:

```sh
cargo build --release --locked
binary="${CARGO_TARGET_DIR:-$PWD/target}/release/fsx"
"$binary" .                    # or pass another directory; default is the cwd
```

To install under a prefix without changing the system:

```sh
prefix="$HOME/.local"
cargo install --path . --locked --root "$prefix"
"$prefix/bin/fsx" .
```

Trash needs **gio** and a working Trash location. Opening files uses
**xdg-open**. Editing uses the first non-empty **VISUAL** or **EDITOR**, then
**vi**. Set it to one executable name or path, not a command with options.
These tools are optional; missing programs produce a status message.

## Keyboard

| Keys | Action |
| --- | --- |
| `j` / `k`, ↓ / ↑ | Next / previous row; wrap at the ends |
| Home / End | First / last row |
| `l`, →, Enter | Enter a directory, including a directory link |
| `h`, ←, Backspace | Parent; refocus the folder just left when visible |
| `g` | Jump to an absolute or relative directory; no shell expansion |
| `/` | Filter displayed names by case-insensitive substring; submit blank to clear |
| `s` | Cycle name, largest first, newest first; retain the focused path |
| `.` | Toggle dotfiles |
| `r`, F5 | Refresh after outside changes |
| `e` / `o` | Edit / open the highlighted file; return after the program exits |
| `a` / `A` | New empty file / folder |
| `R` | Rename only the highlighted entry |
| Space | Toggle a mark and advance |
| `y` / `x` | Stage a copy / cut of marks, or the current entry if unmarked |
| `p` | Paste into the directory being viewed, not the highlighted subfolder |
| `u` | Clear marks and clipboard without changing files |
| `D` | Review marked entries or the current entry for Trash |
| `?` | Help; scroll with j/k or arrows, another key closes |
| `q`, Esc | Quit when browsing; Esc cancels prompts. Ctrl+C exits FSX. |

For example, mark two files with Space, press `y`, navigate to another
directory and press `p`. The clipboard survives navigation; ordinary marks
do not. Refreshing, sorting, changing the filter or toggling hidden entries
also clears marks. A successful paste focuses the first pasted entry. Entering
a folder, creating, renaming or successfully pasting clears the filter.

In text prompts, type the value, use Backspace to edit and Enter to submit.
File and folder names must be single components, not paths, blank names,
controls, `.` or `..`. Native names are retained for operations; invalid bytes
are shown as escapes. Bracketed terminal pastes are ignored, not run as keys.
Below 28 columns or 6 rows, resize before interacting with files.

## Safety and limits

- **No overwrite or merge.** Creation and copying use exclusive destinations.
  Rename and cut use Linux no-replace rename. A cut does nothing until paste.
  Cross-filesystem moves and unsupported no-replace operations fail rather
  than deleting the source. Same-folder and descendant transfers are rejected.
- **No permanent delete command.** Only a fresh lowercase `y` at a visible
  Trash prompt runs `gio trash`. Enter and other keys cancel. Resize cancels;
  if all names do not fit, enlarge the terminal or select fewer items. Restore
  items through your desktop Trash. No fallback to unlink if GIO fails.
- **Batches are not transactions.** Stale selections detected before the batch
  abort it. Refresh and reselect. Later errors stop at the first failure and
  report a count. Completed items stay completed; failed and pending transfers
  remain staged after a partial batch. Inspect any partial copy before retrying;
  FSX does not automatically remove it. Avoid concurrent writers: path checks
  cannot prevent every race with another process.
- Copies include hidden children and duplicate links as links, not their
  targets. A relative link may resolve differently after transfer. Copies
  reject special files and depth beyond 128 levels. New directories request
  mode 0700 and files keep only owner permission bits, subject to umask.
  This is not a backup tool: ownership, timestamps, ACLs and hard-link
  relationships are not replicated.
- Regular previews sample up to 32 KiB plus one lookahead byte; NUL or invalid
  UTF-8 switches to a short hex view. Directory previews sample the first
  128 entries before dot filtering, with one lookahead. Links show their target.
  The main directory listing is a snapshot, not a live watcher. Large trees,
  slow storage and foreground helpers can delay keyboard input.

## Check a build

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
python3 -B tests/terminal_safety.py "${CARGO_TARGET_DIR:-$PWD/target}/release/fsx"
```

The Python suite uses Linux pseudo-terminals and disposable HOME and Trash
directories. Run unprivileged with Python 3, GIO and standard Unix utilities
for full coverage. It checks files on disk and terminal settings, not just
process exit codes.
