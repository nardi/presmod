# Contributing to presmod

This document contains the rules for changes to `presmod` and the steps for tests,
benchmarks and releases. [README.md](README.md) describes the convention and the
commands.

## Repository layout

| Path | Content |
| --- | --- |
| `crates/presmod/` | The Rust crate, with the library and the `presmod` binary. |
| `crates/presmod/src/language.rs` | The `Language` enum, with a variant for each supported language. |
| `crates/presmod/src/python/`, `crates/presmod/src/rust/`, `crates/presmod/src/cpp/` | The frontend packages, which read the files of one language. |
| `crates/presmod/src/cpp_syntax.rs` | The scanner for C/C++ files, which the C/C++ frontend and the anonymizer use. |
| `crates/presmod/src/cython.rs` | The scanner for the Cython declarations in `.pyx` and `.pxd` files, which the Python frontend merges into the module summaries. |
| `crates/presmod/tests/` | The integration tests, which run the binary on the projects in `tests/fixtures/` and `examples/` and compare the output with `tests/snapshots/`. |
| `crates/presmod/benches/targets.rs` | The benchmark for the performance targets. |
| `examples/` | The example project from the README in each language, with a patch for the poster changes. |
| `editors/vscode/` | The VS Code extension, in TypeScript. |
| `pyproject.toml` | The maturin configuration for the PyPI package, which contains only the binary. |
| `.github/workflows/` | The CI workflow, the release workflow and the workflow that deploys the API documentation to GitHub Pages. |

`rust-toolchain.toml` sets the Rust version, and rustup installs it on the first `cargo`
command. The extension needs Node.js 22.

The crate follows the convention that it checks. The root `Cargo.toml` contains a
`[workspace.metadata.presmod]` table, which selects Rust because `pyproject.toml` also
exists. Run `cargo run -- check` to see the violations. The `python` and `rust` packages
contain the frontends, and `frontend.rs` selects one of them for a file. The other modules
do not depend on a language, so no import cycle is present.

## Code guidelines

These guidelines apply to all Rust code in the crate:

- Performance is a requirement. `presmod check` runs after each save in VS Code, and
  `presmod show` runs for each poster update. [Performance
  targets](#performance-targets) gives the limits.
- The code contains no `dyn Trait`. Alternatives are enums, and shared behavior is
  generic functions.
- The poster types borrow string slices from the source text and contain no copies. A
  module is identified by a `ModuleId`, not by a path string.
- The renderers take a generic writer, `W: std::fmt::Write` or `W: std::io::Write`, and
  write directly into the destination without intermediate strings.
- When the absence of a value has a meaning, an enum names that meaning. For example,
  `InterfaceSection` has the variants `Undeclared`, `NotLiteral` and `Declared`.
  `Option` is only for an absence without another meaning.
- Each type and variable has a noun phrase as its name, and each function has a verb
  phrase. Names are not abbreviated. Each function has a doc comment that says what it
  does.
- Each Rust module starts with a `//!` comment that says what the module contains and
  why it is a separate module. Each module except `lib.rs` and `main.rs` has a
  `#[cfg(test)] mod tests` block for its own unit tests.

`cargo fmt` formats the code, and `cargo clippy --all-targets -- -D warnings` must pass.

## Tests and coverage

`cargo test` runs the unit tests and the integration tests. The integration tests copy
each fixture to a temporary directory, so they do not change the repository. To update
the snapshot files after an intended change in the output, run the tests with
`PRESMOD_UPDATE_SNAPSHOTS=1`, and review the changes in `tests/snapshots/` before the
commit.

Every line in the crate must be executed by at least one test. The CI workflow checks
this on Linux, macOS and Windows with this command:

```sh
cargo llvm-cov --fail-uncovered-lines 0 --show-missing-lines
```

The command fails and lists each line that no test executes. Code for one platform, such
as the `pm.cmd` alias on Windows, is compiled only on that platform, so each platform
checks its own code.

The workflow does not use `--fail-under-lines 100`. That option compares the line
percentage in the summary, and the summary counts each compiled copy of a function
separately. A generic function has one copy for each type, and a function in the library
has one copy in the unit tests and one in the binary that the integration tests run. For
each function, the summary uses the copy that executes the most lines, not the union of
all copies. The summary therefore reports missed lines when each line is executed by
some copy. `--fail-uncovered-lines 0` merges the copies for each line.

A line that is difficult for a test to reach is a reason to change the code. These cases
are common:

- A `write!` call over several lines has its `)?;` on a separate line, which is executed
  only when the write returns an error. Test the error paths with
  `testing::assert_write_errors_are_returned`, which calls a render function with a
  `FailingWriter` that fails at each write in turn.
- When an `if let` without `else` always matches in the tests, its closing `}` counts as
  uncovered. Add a test for the other case, or use a `match` or `expect` that states why
  the other case cannot occur.
- Test code is also measured. A `panic!` in a `let ... else` or in a `match` arm of a
  test is never executed when the test passes. Use `unwrap`, `assert_eq!` or
  `assert!(matches!(...))` in its place.
- On Windows, the integration tests stop the server process with `Child::kill`, so the
  server process writes no coverage data. Test the server code with unit tests that call
  the server functions in the test process, as in the tests in `server.rs`.

## Performance targets

`cargo bench --bench targets` creates one project for each language and runs the release
binary on each project with a warm cache. The Python project has 134 Python files with
about 800 kB of code. The Rust crate has 71 Rust files with about 530 kB of code. The
C/C++ project has 189 files with about 400 kB of code, which are a header, an
implementation file and a test file for each of 63 modules. The TypeScript project has
126 files with about 450 kB of code, which are a module and a test file for each of 63
modules. The targets are the same for each language: 100 ms for `presmod check` and 50
ms for one poster. The benchmark prints the median of 21 runs and fails when a target is
not met. The CI workflow runs it for each pull request and each push to `main`.

## Ruff parser updates

The parser crates `ruff_python_parser`, `ruff_python_ast` and `ruff_text_size` are
internal Ruff components without a stable API. Astral publishes them on crates.io about
once a week, and a release can raise the minimum Rust version. `Cargo.toml` pins an
exact version, as in `ruff_python_parser = "=0.0.22"`. Update the three crates together
in a separate commit. If the new version needs a newer Rust version, update
`rust-toolchain.toml` and `rust-version` in the same commit.

## Oxc parser updates

The parser crates for JavaScript/TypeScript, such as `oxc_parser`, are on crates.io with
versions before 1.0, and a release can change the syntax tree. `Cargo.toml` pins one
exact version for all the `oxc_*` crates. Update them together in a separate commit, and
update the Rust version in the same commit if the new version needs it.

## VS Code extension

Run these commands in `editors/vscode/`:

| Command | Result |
| --- | --- |
| `npm ci` | Installs the dependencies from `package-lock.json`. |
| `npm run check` | Checks the types with `tsc`. |
| `npm test` | Runs the unit tests in `test/` with the Node.js test runner. |
| `npm run build` | Bundles the extension into `out/extension.cjs` with esbuild. |

`npm run build` also copies `crates/presmod/src/assets/diff.css` to `media/diff.css`, so
the poster changes in the extension use the same style as the diff pages of the server.
Change the style in the crate, not in `media/`.

The unit tests cover the modules that do not import `vscode`. To try the extension, open
`editors/vscode/` in VS Code and press F5. The launch configuration builds the extension
and starts it in a second VS Code window. Set `presmod.path` to a local build, such as
`target/release/presmod`, so that the extension does not download a binary.

## Commit messages

Use the Conventional Commits format with one of the types `feat`, `fix`, `refactor`,
`test`, `perf`, `ci`, `deps`, `docs` or `chore`, and no scope. Start the summary with a
capital letter. Keep the body to about 50 words. Each commit contains one change that
can be reviewed on its own.

## Rule definitions

Each rule is an entry in the `define_rules!` call in `rules.rs`. The entry contains the
code, the name and the texts that `presmod explain` prints. The summary and the
explanation are the same for each language. The entry also contains a profile for each
language that the rule applies to, with the details and the fix in the syntax of that
language. The list of profiles is therefore the list of languages for the rule. The macro
creates the `Rule` variant with a doc comment from the same texts. `Rule::default_level`
in `rules.rs` contains the default level for each rule.

A new rule gets the next free code, whatever its languages. The codes do not change when a
rule gets a profile for another language.

## Language profiles

The README defines the convention in terms that apply to each language, and a language
profile maps the terms to one language. These steps add a language:

1. Add a variant to `Language` in `language.rs`, add it to `Language::ALL`, and add its
   arms to the methods of `Language`. The compiler then reports each other `match` on
   `Language` without an arm for the variant, such as in `frontend.rs`, `sources.rs` and
   `settings.rs`. `Language::identifier` names the language for `--language` and for its
   cache subdirectory in a project with more than one language.
2. Add a frontend package next to `python` and `rust`. It reads the files of the language
   into the summaries and posters of the language-neutral modules, and `frontend.rs` calls
   it.
3. Add a highlighter for the code blocks to `highlighting.rs`.
4. Add a profile for the language to each rule in `rules.rs` that applies to it. Add a
   rule for each requirement that applies only to the language. Add a paragraph for the
   language to `describe_language_profile`, which `presmod -h --agent` prints.
5. Add a table of TextMate scopes to `POSTER_TOKEN_SCOPES` in
   `editors/vscode/src/tokenColors.ts`, and add the language to `SOURCE_LANGUAGES` in
   `editors/vscode/src/projects.ts`.
6. Add the example project and its patch to `examples/`. Add the language to
   `example_projects_match_the_snapshots` and to
   `readme_contains_the_examples_and_the_rule_table` in `tests/cli.rs`.
7. Add the language to the README: a column in the table in "Language profiles", a section
   with its profile, the example project in the usage sections, and a row in the
   configuration table.

## API documentation

The API documentation contains the private items, because the readers are contributors.
This command builds it and opens it in the browser:

```sh
cargo doc --no-deps --lib --document-private-items --open
```

The docs workflow builds the same documentation for each push to `main` and deploys it
to GitHub Pages. A rustdoc warning, such as a broken intra-doc link, fails the workflow.
The deployment needs the Pages source "GitHub Actions" in the repository settings.

The crate page contains the README. Rustdoc reads each rule code in brackets, such as
[`PMD001`], as an intra-doc link, so `lib.rs` defines a link from each code to its `Rule`
variant. A new rule code in the README needs a new link definition.

## Release process

The crate, the PyPI package, the extension and the `presmod-wasm` crate have one version.
The extension downloads the binary from the GitHub release with its own version, so the
versions must be equal.
To release a version:

1. Set the version in `crates/presmod/Cargo.toml`, `crates/presmod-wasm/Cargo.toml` and
   `editors/vscode/package.json`.
   Run `cargo check` to update `Cargo.lock`, and commit the change.
2. Create a GitHub release with the tag `vX.Y.Z` for that commit.

The release workflow starts when the release is published. It compares the tag with both
versions and stops when they differ. It then builds these packages:

- A wheel for each platform and a source distribution, which it publishes on PyPI.
- The crate, which it publishes on crates.io.
- An archive with the binary for each platform and the file `SHA256SUMS`, which it
  uploads to the GitHub release.
- An extension package for each VS Code platform, with the binary for that platform, and
  a universal package without a binary. It publishes them on the Visual Studio
  Marketplace after the archives are uploaded. The step that publishes them on Open VSX
  is off.

A manual run of the workflow builds all packages and stores them as workflow artifacts,
but it publishes nothing.

The workflow needs this configuration in the repository and in the package registries:

- A trusted publisher on PyPI for the project `presmod`, with the workflow `release.yml`
  and the environment `pypi`. The repository has an environment with the same name.
- A trusted publisher on crates.io for the crate `presmod`, with the workflow
  `release.yml` and the environment `crates-io`. The repository has an environment with
  the same name. crates.io accepts trusted publishing only for a crate that exists, so
  the first version is published by hand with `cargo publish -p presmod`.
- A trusted publishing policy for the publisher `nardi` on the Visual Studio
  Marketplace, with the repository owner `nardi`, the repository `presmod`, the workflow
  `release.yml` and no environment.
- The repository secret `OVSX_PAT`, an Open VSX access token for the namespace `nardi`,
  when the step for Open VSX is on.
