// The docs workflow copies `assets/favicon.svg` to the root of the GitHub Pages site.
#![doc(html_favicon_url = "https://nardi.github.io/presmod/favicon.svg")]
// The crate documentation starts with the README. `README.md` in the crate directory is a
// symbolic link to the README in the repository root, so that the crate package contains
// it. The link definitions at the end of the documentation comment resolve each rule code
// in the README to its `Rule` variant.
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
//!
//! [`PM001`]: rules::Rule::MissingModuleDocs
//! [`PM002`]: rules::Rule::MissingAll
//! [`PM003`]: rules::Rule::NonLiteralAll
//! [`PM004`]: rules::Rule::UnresolvedInterfaceName
//! [`PM005`]: rules::Rule::MissingTestModule
//! [`PM006`]: rules::Rule::OrphanTestFile
//! [`PM007`]: rules::Rule::SharedTestFile
//! [`PM008`]: rules::Rule::MissingTestModuleDocs
//! [`PM009`]: rules::Rule::MissingTestDocs
//! [`PM010`]: rules::Rule::GeneratedTitle
//! [`PM011`]: rules::Rule::NestedChapter
//! [`PM012`]: rules::Rule::UndemonstratedName
//! [`PM013`]: rules::Rule::UnresolvedReference
//! [`PM014`]: rules::Rule::ImportCycle
//! [`PM015`]: rules::Rule::UncoveredName
//! [`PM016`]: rules::Rule::EscapedMath
//! [`PM017`]: rules::Rule::MultiSentenceSummary
//! [`PM018`]: rules::Rule::MissingEntryDocs
//! [`PM019`]: rules::Rule::LateTestDefinition
//! [`PM020`]: rules::Rule::DownwardImport
//! [`PM021`]: rules::Rule::HiddenNameImport
//! [`PM022`]: rules::Rule::InlineModule
//! [`PM023`]: rules::Rule::MisplacedTestModule
//! [`PM024`]: rules::Rule::GlobReexport
//! [`PM025`]: rules::Rule::DisplacedInherentImpl
//! [`PM026`]: rules::Rule::DisplacedTraitImpl
//! [`PM027`]: rules::Rule::GlobTestImport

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
#[cfg(test)]
mod project_testing;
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
