# presmod for VS Code

The presmod extension shows the poster for a module and its changes next to the editor and
shows the presmod rule violations in the Problems panel. It supports the languages that
presmod supports, which are Python, Rust, C/C++ and JavaScript/TypeScript. In this document, a source
file is a file in one of these languages. The [presmod repository](https://github.com/nardi/presmod)
describes the posters and the rules.

## Poster editor

| Command | Key binding | Result |
| --- | --- | --- |
| presmod: Open Poster | Ctrl+Shift+V | Opens the poster for the active source file in a new tab in the same editor group. |
| presmod: Open Poster to the Side | Ctrl+K V | Opens the poster in the editor group beside the editor. |
| presmod: Open Project Poster | none | Opens the poster for the top-level package of a project in a new tab. |
| presmod: Toggle Poster Locking | none | Locks the poster editor to its current module, or unlocks it. |

The key bindings apply when the active editor contains a source file. On macOS, the key
bindings use Cmd in place of Ctrl.

"presmod: Open Project Poster" opens the poster for the project of the active file.
Without such a project, you select one of the directories with a `pyproject.toml`,
`Cargo.toml`, `CMakeLists.txt`, `meson.build`, `package.json` or `presmod.toml` file in the workspace.

The poster editor is a custom editor for the source file, with the name "presmod Poster".
"Reopen Editor With..." also opens it. Because the tab belongs to the source file, the
Explorer selects that file, and the Back and Forward commands go to the posters you opened
before. A link to another module opens the poster for that module in place of the current
poster, so Back returns to the previous poster. For a Python test file, the tab belongs to
the source module.

A poster editor that is not locked shows the poster for the active source file when that
file is in another editor group. For a Python test file, it shows the poster for the
source module. When the poster already contains the active file, such as the Python test
file for the module, the poster keeps its scroll position. The poster updates 300 ms after
the last change in the editor and uses the unsaved content. When the cursor moves, the
poster scrolls to the entry or demonstration at the cursor.

A double-click on a heading opens the file at its line. A double-click on a word in a
description or a code block selects the word in the source file. The extension searches
for the word after the line of the heading above it, and compares the words around it to
find the correct occurrence. When the search finds no match, the cursor goes to the line
of the heading.

The code blocks use the token colors from the active color theme and from the setting
`editor.tokenColorCustomizations`. A name has the color for a module, a class or a
function when the code block, the module or its test module defines or imports it. For a
name that presmod cannot resolve, such as a name from another package, presmod uses the
naming convention of the language: a name in CapWords, such as `OrderedDict` or `HashMap`,
has the class color. In Python, the builtin classes have the class color, and the builtin
functions have the color for builtin functions. The extension has a table of TextMate
scopes for each language, so the poster for a Rust file uses the Rust token colors of the
theme. A C/C++ file uses the colors of the C++ grammar. The extension uses only the presmod tokens, so the colors can differ from the
editor where a language server such as Pylance or rust-analyzer has more information. The
extension ignores a selector that excludes a scope, such as `source - comment`.

## Poster changes

| Command | Result |
| --- | --- |
| presmod: Toggle Poster Changes | Switches the poster editor between the poster and the diff page for the module. |
| presmod: Show Poster Changes | Opens the diff page for the active source file in a poster editor. |
| presmod: Show Poster Changes with Revision... | Opens the diff page against an old revision that you select or type. |

The toolbar of the poster editor also contains a button for "presmod: Toggle Poster
Changes". In the changes mode, the poster editor shows the output of `presmod diff` for
the module, with the same updates, scrolling, links and double-clicks as the poster. The
diff page shows all unchanged blocks.

"presmod: Show Poster Changes" and "presmod: Show Poster Changes with Revision..." are
also in the context menu for a file in the Source Control view. When the active editor
does not contain a source file, the commands open the diff page for the top-level package
of a project.

The setting `presmod.diffBase` contains the old revision, such as `main`. When it is
empty, the old revision is `HEAD`, so the diff pages show the changes in the working tree.
With "presmod: Show Poster Changes with Revision...", the poster editor uses the selected
revision in place of the setting, and the tab title contains the revision.

## Rule violations

The extension runs `presmod check` for each workspace folder when the folder opens and
after each save of a source file or of a project file, such as `pyproject.toml`, `Cargo.toml` or `presmod.toml`. While you type, it
checks the unsaved content of the edited file. The rule levels come from the project file,
and the extension has no linter settings of its own. The quick fix "Explain PMxxx" on a
diagnostic shows the explanation for its rule.

## Binary

The extension package for each platform contains the `presmod` binary. On a platform
without such a package, the extension downloads the binary with the same version from the
GitHub release on first use and checks its SHA-256 checksum. To use another binary, set
`presmod.path` to its path.
