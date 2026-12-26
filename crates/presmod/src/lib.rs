// The docs workflow copies `assets/favicon.svg` to the root of the GitHub Pages site.
#![doc(html_favicon_url = "https://nardi.github.io/presmod/favicon.svg")]
// The crate documentation starts with the README. `README.md` in the crate directory is a
// symbolic link to the README in the repository root, so that the crate package contains
// it.
#![doc = include_str!("../README.md")]
//!
//! Contains the modules that implement `presmod`.
//!
//! ## Crate layout
//!
//! The binary calls `cli::run`, the command line entry point. The library exists so that
//! the unit tests and the integration tests can call the modules directly.
//!
//! The `python` and `rust` packages read the files of one language into the summaries and
//! posters of the language-neutral modules. The `frontend` module selects the package for
//! a file. The neutral modules, such as `index`, `poster_model` and `markdown`, import no
//! frontend package.

#[cfg(feature = "native")]
pub mod aliases;
pub mod anonymize;
pub mod cache;
pub mod checks;
#[cfg(feature = "native")]
pub mod cli;
pub mod code_blocks;
pub mod code_changes;
pub mod command_error;
#[cfg(feature = "native")]
pub mod commands;
pub mod coverage;
pub mod cpp;
pub mod cpp_syntax;
pub mod cython;
#[cfg(feature = "native")]
pub mod diff;
#[cfg(feature = "native")]
pub mod diff_html;
#[cfg(feature = "native")]
pub mod diff_json;
#[cfg(feature = "native")]
pub mod diff_markdown;
pub mod diff_model;
#[cfg(feature = "native")]
pub mod diff_pages;
pub mod docstrings;
pub mod frontend;
#[cfg(feature = "native")]
pub mod git;
#[cfg(all(test, feature = "native"))]
mod git_testing;
pub mod highlighting;
pub mod html;
pub mod imports;
pub mod index;
pub mod language;
pub mod layout;
pub mod line_diff;
#[cfg(feature = "native")]
pub mod loaded_diff;
pub mod markdown;
pub mod memory;
pub mod poster_comparison;
pub mod poster_model;
pub mod poster_output;
pub mod posters;
pub mod project;
pub mod project_loading;
pub mod project_location;
#[cfg(test)]
mod project_testing;
pub mod proptest_blocks;
pub mod python;
pub mod references;
#[cfg(feature = "native")]
pub mod report;
pub mod rules;
pub mod rust;
pub mod rust_syntax;
#[cfg(feature = "native")]
pub mod server;
pub mod settings;
pub mod sources;
pub mod summaries;
#[cfg(feature = "native")]
pub mod terminal;
#[cfg(test)]
mod testing;
pub mod titles;
pub mod violations;
pub mod workspaces;
