<p align="center">
  <img src="docs/assets/fsx.svg" alt="FSX" width="265">
</p>

<p align="center">
  <strong>A keyboard-driven file manager for Linux.</strong><br>
  Browse three panes, preview images in Kitty and review changes before they land.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="docs/guide.md#keyboard">Keys</a> ·
  <a href="docs/guide.md#kitty-previews">Kitty previews</a> ·
  <a href="docs/guide.md#safety-and-limits">Safety</a>
</p>

![FSX in Kitty: the parent folder, a print collection and the selected sunset illustration](docs/assets/kitty.png)

## Quick start

From the repository root, use Rust 1.85 or newer in a UTF-8 terminal:

```sh
cargo run --release --locked -- .
```

Press **`j` / `k`** to move, **`l`** to enter a folder and **`h`** to go back.
Press **`:`** to search commands, **`?`** for shortcuts and **`q`** to quit.

Want to try the image preview? Run this directly in Kitty:

```sh
cargo run --release --locked -- --select docs/assets/last-light.png
```

PNG, JPEG, GIF and WebP previews appear automatically. Other terminals keep the
text and hex preview. Use `FSX_IMAGES=off` to disable graphics.

## Screenshots

| Split view | Command palette |
| :--- | :--- |
| [![FSX in Kitty with two prints staged for copying and the destination pane in focus](docs/assets/split.png)](docs/assets/split.png) | [![FSX command palette listing actions, shortcuts and descriptions in Kitty](docs/assets/commands.png)](docs/assets/commands.png) |
| Press `\` to split, then Tab to switch sides. | Press `:` and type to find a command. |

## A few moves worth learning

| To… | Try this |
| :--- | :--- |
| Find a file | `f` searches names, `F` searches contents. Enter reveals a match. |
| Work in two folders | `\` splits the view. Tab switches sides. `t` opens a new tab. |
| Inspect a file | `V` opens the viewer, `x` toggles hex. `I` shows metadata. |
| Review a copy | Mark files with Space, press `y`, visit the destination and press `P` to review conflicts. |
| Rename a series | `m` marks a glob. `M` previews the rename. `U` reviews undo of the last batch in this folder and session. |
| See where space went | `z` ranks a folder’s children by logical size. |

**Before moving files:** `P` reviews a transfer; lowercase `p` pastes directly.
Moves across filesystems are refused. A stopped batch can leave completed items
in place. `D` uses GIO Trash, not permanent deletion. Read the
[recovery notes and limits](docs/guide.md#safety-and-limits) before a large job.

## Install or contribute

```sh
cargo install --path . --locked
fsx --help
```

FSX is written in Rust with Ratatui and Crossterm. `gio` enables Trash;
`xdg-open` and `$VISUAL` / `$EDITOR` handle external programs.
See the [field guide](docs/guide.md) for all shortcuts and optional tools.

Run `./scripts/check` as an ordinary user for formatting, Clippy, Rust tests
and Linux terminal tests. The latter use Python 3.11+, GIO and disposable files.
