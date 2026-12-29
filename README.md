<p align="center">
  <img src="docs/assets/fsx.svg" alt="FSX" width="265">
</p>

<p align="center">
  <strong>A keyboard-driven file manager for Linux.</strong><br>
  Pick files as you type, compare folders side by side and preview images in Kitty.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#themes">38 themes</a> ·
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

**Try a theme:** press `T`, type `paper` and press Enter. Press `T` again and type `harbor` to get the original dark palette back.

**Try Quick pick:** press `;`, type `rdm` to narrow the list to `README.md`,
then Enter to focus it. `V` opens the reader. Esc takes you back to the file list.

Want to try the image preview? Run this directly in Kitty:

```sh
cargo run --release --locked -- --select docs/assets/last-light.png
```

PNG, JPEG, GIF and WebP previews appear automatically. Other terminals keep the
text and hex preview. Use `FSX_IMAGES=off` to disable graphics.

## Themes

Press **`T`** to preview colors on your own files. Move with **↑ / ↓** or type a
name. **Tab** cycles all, dark, light and high contrast. **Enter** saves your
choice; **Esc** restores the previous look. The picker never changes your terminal settings.

[![The theme picker previewing Aurora on the current folder alongside color swatches](docs/assets/themes.png)](docs/assets/themes.png)

| Orchid · dark | Paper · light |
| :--- | :--- |
| [![Violet workspace with pink folder names](docs/assets/orchid.png)](docs/assets/orchid.png) | [![Paper with blue highlights and a white background](docs/assets/paper.png)](docs/assets/paper.png) |
| **Ember · dark** | **Phosphor · high contrast** |
| [![Warm copper file list in Ember](docs/assets/ember.png)](docs/assets/ember.png) | [![Bright green highlights with Phosphor](docs/assets/phosphor.png)](docs/assets/phosphor.png) |
| **Gruvbox · dark** | **Gruvbox Light** |
| [![Gruvbox with amber highlights on charcoal](docs/assets/gruvbox.png)](docs/assets/gruvbox.png) | [![Gruvbox Light with rust highlights on cream](docs/assets/gruvbox-light.png)](docs/assets/gruvbox-light.png) |

Type `gruv` in the picker to compare both variants. Run `fsx --list-themes`
to see every name, or try `FSX_THEME=gruvbox fsx` for
one session. [All 38 themes and how saving works](docs/guide.md#themes).

## Screenshots

Every screenshot shows the running application in Kitty. Click a view to enlarge it.

| Quick pick | Folder comparison |
| :--- | :--- |
| [![PNG matches and a selection tray with three files](docs/assets/picker.png)](docs/assets/picker.png) | [![Comparing a print collection with its export folder by name, type and size](docs/assets/compare.png)](docs/assets/compare.png) |
| `;` narrows the list. Tab toggles marks before you commit them. | `=` compares a split. Press `d` to hide matching names of the same kind and size. |
| **Details** | **Text preview** |
| [![Wide list with file types, modes, modification times and sizes](docs/assets/details.png)](docs/assets/details.png) | [![A Markdown file with numbered preview lines](docs/assets/text.png)](docs/assets/text.png) |
| `Z` trades the side panes for more room to read names. | `V` opens the full reader for a regular file. |
| **Split view** | **Command palette** |
| [![FSX in Kitty with ten files staged for copying and the destination pane in focus](docs/assets/split.png)](docs/assets/split.png) | [![FSX command palette listing actions, shortcuts and descriptions in Kitty](docs/assets/commands.png)](docs/assets/commands.png) |
| Press `\` to split, then Tab to switch sides. | Press `:` and type to find a command. |

## A few moves worth learning

| To… | Try this |
| :--- | :--- |
| Collect files from several searches | `;` opens Quick pick. Type, Tab to mark, edit your query and Tab again. Enter applies the marks; Esc cancels. |
| Find a file | `f` searches names, `F` searches contents. Enter reveals a match. |
| Work in two folders | `\` splits the view. Tab switches sides. `t` opens a new tab. `1`–`9` jump to a tab. |
| Copy missing files | Focus the source in a split. `=` compares, `m` replaces marks with missing regular files if any. Check the marks, then `y`, Tab, `P` to review. |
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
