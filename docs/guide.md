# FSX · field guide

[Overview](../README.md) · [Keyboard](#keyboard) · [Themes](#themes) · [Kitty previews](#kitty-previews) · [Workflows](#workflows) · [Safety](#safety-and-limits)

A keyboard-driven Linux file manager built with Rust, Ratatui and Crossterm.
Browse the parent, current directory and preview side by side. Narrow terminals
drop the side panes first. Press **:** to find a command, **?** for shortcuts and **q** to quit.

## Build and run

Tested on Linux x86-64 with Rust and Cargo 1.85.1 (edition 2024). Run these
commands from the repository root in an interactive UTF-8 terminal:

```sh
cargo build --release --locked
binary="${CARGO_TARGET_DIR:-$PWD/target}/release/fsx"
"$binary" .                    # or pass another directory; default is the cwd
"$binary" --select ./README.md  # focus a name in its parent; do not open it
"$binary" --help                # also --version; neither needs a TTY
```

Use `--` before a directory beginning with a dash. `--select` accepts
an existing named entry, including a hidden file, folder or broken link.
It does not follow the final link. A bare file is not a directory argument.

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
| Home / End, PgUp / PgDn | First / last row, page up / down |
| `l`, →, Enter | Enter a directory, including a directory link |
| `h`, ←, Backspace | Parent; refocus the folder just left when visible |
| `g` | Jump to an absolute or relative directory; no shell expansion |
| `/` | Filter displayed names by case-insensitive substring; submit blank to clear |
| `;` | Quick pick: type part of a name, Tab to toggle marks, Enter to apply and focus, Esc to cancel |
| `Z` | Switch between the normal panes and the full-width Details view outside a visible split |
| `1`–`9` | Jump directly to an open tab by its number |
| `=` | Compare two folders in a split without copying anything |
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
| `:` / `?` | Command palette / read-only shortcuts; Esc closes |
| `T` | [Themes](#themes): preview with ↑/↓, type to filter, Tab for family, Enter saves, Esc cancels |
| `q`, Esc | Quit when browsing; Esc cancels prompts. Ctrl+C exits FSX. |

For example, mark two files with Space, press `y`, navigate to another
directory and press `p`. The clipboard survives navigation; changing directory
clears marks. Refreshing, sorting, changing the filter or toggling hidden entries
also clears marks. A successful paste focuses the first pasted entry. Entering
a folder, creating, renaming or successfully pasting clears the filter.

In text prompts, type the value, use Backspace to edit and Enter to submit.
File and folder names must be single components, not paths, blank names,
controls, `.` or `..`. Native names are retained for operations; invalid bytes
are shown as escapes. Bracketed terminal pastes are ignored, not run as keys.
Below 28 columns or 6 rows, resize before interacting with files.

If a resize interrupts typing, a menu, Quick pick or comparison, look for
**Input cancelled**. FSX discards the pending edit and ignores file
commands, including Paste, until you press **Esc**
with the file list visible again. Reopen the prompt and retype the value.
A staged Copy or Cut is still available; press `u` in Browse to clear it
along with any marks. If the editor stays open instead, check the text
before you submit it.

## Themes

From the file list, press **`T`** or use `:` → `themes` → Enter. Move with ↑/↓,
Page Up/Down or Home/End. Type part of a name to filter; Backspace deletes one
letter and Ctrl+U clears the filter. Tab cycles families and clears the query.
The highlight previews the colors. The `*` marks the previous theme when it is
not highlighted. Enter saves the highlighted theme and Esc cancels. A resize
that shows **Input cancelled** discards the preview. Press Esc to return to files.

At 76 columns or wider you can compare colors against your current files and
marks. On smaller screens the picker fills the window. Image previews return
after the picker closes. True color gives the closest match. Terminals advertising
`256color` use approximations, except for Harbor, which retains the original
terminal-native fallback. On basic terminals the themes share that fallback.

| Family | Names |
| :--- | :--- |
| Dark | `harbor`, `aurora`, `ember`, `orchid`, `tidepool`, `dusk`, `cobalt`, `rosewood`, `graphite`, `matcha`, `violet`, `canyon`, `lagoon`, `mulberry`, `tundra`, `emberglass`, `espresso`, `blueprint`, `cherry`, `midnight`, `gruvbox` |
| Light | `paper`, `linen`, `cloud`, `porcelain`, `lemonade`, `pistachio`, `glacier`, `petal`, `sandstone`, `lavender`, `gruvbox-light` |
| High contrast | `eclipse`, `daylight`, `phosphor`, `amber`, `carbon`, `newsprint` |

To compare the two [Gruvbox](https://github.com/morhetz/gruvbox) variants,
press `T`, type `gruv` and use ↑/↓. Try `FSX_THEME=gruvbox fsx` for dark or
`FSX_THEME=gruvbox-light fsx` for light. FSX adapts morhetz’s palette for
readability in both true color and 256 colors.

`fsx --list-themes` prints the names and families without opening a terminal UI.
For a temporary starting color, run `FSX_THEME=paper fsx`. A recognized environment
value takes priority over a saved choice; otherwise FSX tries the saved value,
then `harbor`. Opening or cancelling the picker writes nothing.

Enter writes only the theme name to `$XDG_CONFIG_HOME/fsx/theme` (normally
`~/.config/fsx/theme`). FSX uses the same private directory as bookmarks (0700)
and a separate file (0600). If you see **session only**, the colors are active
but saving could not be confirmed. Check permissions, symlinks or an unrecognized
setting. FSX will not overwrite malformed contents or follow a linked config path.

## Kitty previews

Start FSX directly in Kitty and highlight a `.png`, `.jpg`, `.jpeg`, `.webp`
or `.gif` file. Extension matching ignores case. The right pane shows the
first frame, fitted to the terminal cells, with the format and oriented pixel
dimensions above it. Use `V` to inspect the file as bytes instead. In split
view, press `\` to bring the preview pane back. Allow at least 58 columns and
9 rows for pictures; 90 columns also leaves room for the parent pane.

This works with `TERM=xterm-kitty`, outside tmux and GNU Screen. No image
helper or remote control is required. Set `FSX_IMAGES=off` to skip decoding
and avoid sending image data, for example when recording a session:

```sh
FSX_IMAGES=off fsx .
```

A single worker decodes a regular file pinned with Linux `openat2` and
`/proc/self/fd`. It checks the selected entry again before display. The
encoded input is limited to 16 MiB, each side to 8,192 pixels and the image
to 24 million pixels. The decoder requests a 128 MiB allocation limit; this
is not a process memory cap. A thumbnail is at most 768 pixels on its longest
side. Unsupported files, failed checks and unavailable graphics fall back to
the ordinary preview. Symlinks are not opened for image decoding.

FSX sends only thumbnail pixels via the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/),
not a file path or a shell command. It deletes its own placement before menus,
file actions and exit. The listing is a snapshot: `r` refreshes changed files.

## Workflows

**Collect names without losing your place.** Press `;` in a folder and type a few
letters in order. Exact matches come first, then prefixes, substrings and scattered
letters. The search ignores case and stays inside the visible list, including any
`/` filter. Use arrows or page keys to move. Tab toggles a pending mark and advances.
Change the query to find another file. At 80 columns and 9 rows or more, the selection
tray shows your pending set and a total for regular files (per name, not disk usage).
Enter with a match applies the changes and focuses that entry without opening it.
Esc discards the changes. If a target has changed, refresh before trying again.

**Make room for long names.** `Z` switches to Details. Wider terminals show the
kind, octal permissions and last modification time in UTC alongside size. Kind is
a display hint based on the name and file type, not a content check. `s` keeps its
usual sort cycle. A visible split takes priority; close it with `\` to use Details.
Tabs keep their own paths; the Details preference lasts for this run. Use `1`–`9`
to switch directly or `[` and `]` to reach any tab, including 10–12.

**Compare, then copy only missing files.** Open a split with `\`, visit a destination
on the other side and focus the source. Press `=`. **Here** is the focused side,
not necessarily the left. Both lists use its current filter and hidden-file setting.
Comparison uses exact native names, not the displayed labels. It checks the current
level only (up to 20,000 directory entries per side before filtering). It does not
read file contents, descend into folders or resolve symlinks. **Same size is not
proof of equal content.** `d` hides same-size pairs and shared non-regular entries;
press it again to see all names. Enter locates a row present here; Esc or `q` returns.

Inside comparison, `m` rechecks both lists and **replaces** the source marks with
regular files found only here. If none qualify, existing marks stay unchanged.
Neither comparing nor marking writes files. After a successful selection, inspect
the marks, press `y`, Tab to the destination and `P` to review. This is a snapshot,
not a sync job. Lowercase `p` pastes directly. Use `u` to clear marks and clipboard.

**Find a command.** Press `:` and type a shortcut or words from a description.
Exact shortcuts are case-sensitive; other matches ignore case. Move with arrows
or page keys, then Enter. A × means unavailable; the detail line explains why.
This runs the same checked actions as Browse, not shell text. In read-only
`?` help, use `j/k` or arrows to move and `/` to search. Enter closes help.
In standard prompts use arrows, Home/End, Delete and Backspace (4,096 bytes).
Tab completes directory names in `g`, not files or links, scanning at most
4,096 entries. Completion does not lock the path. Esc cancels.

**Work in two folders.** Press `\` to split, Tab to focus the other side,
then `g` to jump. Header `L*` or `R*` shows which side receives commands.
Use `b` then `s` to swap sides. Below 60×7 only the focused side appears.
Toggle the split again to hide or restore the peer. Use `t` for a new tab,
`[` / `]` to cycle and `w` to close (12 tabs maximum). Each pane has
16 steps of back/forward history (`-` / `+`). Marks stay with their pane;
the clipboard is shared. Switching reloads the view. If a target has changed,
reselect with arrows. If a folder is unavailable, check the path before `r`.
The other side is a snapshot, not a live watcher.

`B` bookmarks the current folder. Press `b` to visit a place with Enter
or review its removal with `d`, then `y`. Only explicit bookmark changes
persist across sessions. Up to 128 entries (64 KiB) go in
`$XDG_CONFIG_HOME/fsx/bookmarks` (default `~/.config/fsx/bookmarks`).
Use a private configuration directory without symlink components; the fsx
directory must be 0700 and the file 0600. A changed path or mount may
invalidate a bookmark.

**Find, reveal and read.** Press `f` for a filename substring. With `*`,
the pattern matches the whole basename, e.g. `*.rs`. Use `F` for literal
text in lines. Tab toggles case sensitivity; arrows and page keys navigate.
Enter reveals the selected entry in the active pane, without opening it.
Esc returns without changing the view. F5 retries a stale or failed search.
The hidden toggle applies, but the Browse filter does not. No directory-link
traversal. Text search skips binary or invalid UTF-8 files. Limits per query:
128 input bytes, 20,000 entries, depth 48, 512 hits, 256 KiB per file,
64 MiB total. Results can be partial. Reveal also bounds the listing at
20,000 entries.

`V` reads a regular file. Scroll with arrows or page keys. Use `x` for hex,
`w` for wrapping and `g` for a byte offset (decimal or 0x). Search with
`/` for literal text or `?` for hex pairs, Enter, then `n` / `N` for
next / previous. Each search covers up to 8 MiB; continue as prompted.
Text uses bounded windows and can split long lines or replace invalid bytes;
hex shows the bytes. `I` inspects metadata or the link itself. `z` ranks
the highlighted folder's children by logical bytes per name, including hidden
entries and counting hard links separately. It skips links and special files;
look for partial totals (100,000 entries, depth 64, top 256). These tools
use Linux openat2 and can refuse paths through symlinks. Esc cancels work
or closes the view.

**Select and rename.** `*` marks all entries in the filtered listing,
including offscreen rows. `i` inverts marks. Press `v`, move, then `v` or
Enter to add a range. `m` adds case-sensitive whole-name matches (`*`, `?`,
backslash to quote; UTF-8 only). `M` acts on marks or the cursor. Use Tab
to move through prefix, suffix, literal find, replacement and digit width
(1–9, numbering from 1). The final file extension is preserved. For example,
type `pre-` then Enter for a prefix-only preview. Review every page with
`n` / Right; `k` / Left goes back. Only `y` on the last page applies.
`U` reviews undo of the last batch in the same folder and session; make
the names visible again first. Changes, collisions or unsupported names
can prevent undo. Maximum 256 targets; fields and names up to 255 bytes.
No swaps through occupied names. Undo is not a transaction or general restore.

**Review a transfer.** Stage with `y` or `x`, switch folders, then `P`.
Use `j/k` or arrows to select conflicts; `s` skips, `b` keeps both under
a new name. `C` prepares a duplicate of the current entry in this folder
without consuming the clipboard. Wait for all mappings, then press `y` to
run. At least 48 columns and room for every row are required. Esc cancels
review or stops work at a checkpoint. Inspect any partial output before
retrying. `J` shows recent reviewed jobs (up to 32, session only).
While you review `P` or `C`, FSX watches the selected files and directories
with Linux inotify. A reported change, even to a row you skip, stops the
batch before it starts. Refresh and review again. If a watch cannot be set
(for example, a watch limit, unreadable file or unavailable `/proc/self/fd`),
review stops rather than falling back to timestamps alone. This is not a
lock: avoid concurrent writers, especially on network filesystems and with
memory-mapped files. Direct `p` does not use this review.

Reviewed jobs reject symlinks and special files, and stop at 256 roots,
32,768 nodes or depth 64. Reviewed moves refuse a staged top-level inode
also found elsewhere in the batch. Direct `p` and Trash can move multiple
names for the same file together using pinned identities. Copies are
independent. Review paths may use ASCII escapes; never confirm uncertain names.

## Safety and limits

- Interactive use requires readable stdin and writable stdout on the same
  terminal. You can still redirect `--help` and `--version`.
- **Check the quoted source.** Trash and single Rename show non-ASCII runs
  as hexadecimal Unicode scalars (e.g. `\u{754c,1161}A`), invalid bytes as
  `\xff`, and literal backslashes doubled. A trailing `+` outside a quote
  continues the same name on the next row. If blocked, cancel and retry
  with more space. Rename checks the current layout again on Enter.
- **No overwrite or merge.** Creation and copying use exclusive destinations.
  Rename and cut use Linux no-replace rename. A cut does nothing until paste.
  Cross-filesystem moves and unsupported no-replace operations fail rather
  than deleting the source. Direct paste refuses the same folder and descendants of a source folder.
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
- Direct paste copies hidden children and duplicates links as links, not their
  targets. A relative link may resolve differently after transfer. Direct copies
  reject special files and depth beyond 128 levels. New directories request
  mode 0700 and files keep only owner permission bits, subject to umask.
  This is not a backup tool: ownership, timestamps, ACLs and hard-link
  relationships are not replicated.
- Ordinary text and hex previews sample up to 32 KiB plus one lookahead byte; NUL or invalid
  UTF-8 switches to a short hex view. Directory previews sample the first
  128 entries before dot filtering, with one lookahead. Links show their target.
  The main directory listing is a snapshot, not a live watcher. Large trees,
  slow storage and foreground helpers can delay keyboard input. Cancellation
  is cooperative; it cannot interrupt a blocked system call. Wait for redraw
  after resizing. Use a terminal with bracketed paste: raw key streams can
  be indistinguishable from typed commands.

## Check a build

Run `./scripts/check` from the repository root, or run the steps below.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
for suite in tests/*.py; do
  python3 -B "$suite" "${CARGO_TARGET_DIR:-$PWD/target}/release/fsx" || exit 1
done
```

The Python suite uses Linux pseudo-terminals and disposable HOME and Trash
directories. Run unprivileged with Python 3, GIO and standard Unix utilities
for full coverage. It checks files on disk and terminal settings, not just
process exit codes.
