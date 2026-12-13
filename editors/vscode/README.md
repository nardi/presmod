# presmod for VS Code

The presmod extension shows the poster for a Python module and its changes next to the
editor and shows the presmod rule violations in the Problems panel. The [presmod
repository](https://github.com/nardi/presmod) describes the posters and the rules.

## Poster editor

| Command | Key binding | Result |
| --- | --- | --- |
| presmod: Open Poster | Ctrl+Shift+V | Opens the poster for the active Python file in a new tab in the same editor group. |
| presmod: Open Poster to the Side | Ctrl+K V | Opens the poster in the editor group beside the editor. |
| presmod: Toggle Poster Locking | none | Locks the poster editor to its current module, or unlocks it. |

The key bindings apply when the active editor contains a Python file. On macOS, the key
bindings use Cmd in place of Ctrl.

The poster editor is a custom editor for the Python file, with the name "presmod
Poster". "Reopen Editor With..." also opens it. Because the tab belongs to the Python
file, the Explorer selects that file, and the Back and Forward commands go to the
posters you opened before. A link to another module opens the poster for that module in
place of the current poster, so Back returns to the previous poster. The tab title
contains the title of the poster, so for a test file it names the source module.

A poster editor that is not locked shows the poster for the active Python file when that
file is in another editor group. For a test file, it shows the poster for the source
module. The poster updates 300 ms after the last change in the editor and uses the
unsaved content. When the cursor moves, the poster scrolls to the entry or demonstration
at the cursor. A double-click on a heading opens the file at its line.

The code blocks use the token colors from the active color theme and from the setting
`editor.tokenColorCustomizations`. The colors can differ from the editor in some places.
The extension uses only the presmod tokens, so the colors do not contain information
from a language server such as Pylance. A selector that excludes a scope, such as
`source - comment`, is ignored.

## Poster changes

| Command | Result |
| --- | --- |
| presmod: Toggle Poster Changes | Switches the poster editor between the poster and the diff page for the module. |
| presmod: Show Poster Changes | Opens the diff page for the top-level package in a poster editor. |

The toolbar of the poster editor also contains a button for "presmod: Toggle Poster
Changes". In the changes mode, the poster editor shows the output of `presmod diff` for
the module, with the same updates, scrolling, links and double-clicks as the poster. The
diff page shows all unchanged blocks.

The setting `presmod.diffBase` contains the old revision, such as `main`. When it is
empty, the old revision is the merge base of `HEAD` and the default branch of the
`origin` remote. Without that remote, the old revision is `HEAD`, so the diff pages show
the uncommitted changes.

## Rule violations

The extension runs `presmod check` for each workspace folder when the folder opens and
after each save of a Python file or `pyproject.toml`. While you type, it checks the
unsaved content of the edited file. The rule levels come from `pyproject.toml`, and the
extension has no linter settings of its own. The quick fix "Explain PMxxx" on a
diagnostic shows the explanation for its rule.

## Binary

The extension package for each platform contains the `presmod` binary. On a platform
without such a package, the extension downloads the binary with the same version from
the GitHub release on first use and checks its SHA-256 checksum. To use another binary,
set `presmod.path` to its path.
