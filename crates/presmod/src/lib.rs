// The docs workflow copies `assets/favicon.svg` to the root of the GitHub Pages site.
#![doc(html_favicon_url = "https://nardi.github.io/presmod/favicon.svg")]
// The crate documentation starts with the README. The link definitions at the end of
// the documentation comment resolve each rule code in the README to its `Rule` variant.
#![doc = include_str!("../../../README.md")]
//!
//! ## Crate layout
//!
//! Contains the modules that implement `presmod`. The binary calls `cli::run`, the
//! command line entry point. The library exists so that the unit tests and the
//! integration tests can call the modules directly.
//!
//! [`PM001`]: rules::Rule::MissingModuleDocstring
//! [`PM002`]: rules::Rule::MissingAll
//! [`PM003`]: rules::Rule::NonLiteralAll
//! [`PM004`]: rules::Rule::UnresolvedAllName
//! [`PM005`]: rules::Rule::MissingTestFile
//! [`PM006`]: rules::Rule::OrphanTestFile
//! [`PM007`]: rules::Rule::SharedTestFile
//! [`PM008`]: rules::Rule::MissingTestFileDocstring
//! [`PM009`]: rules::Rule::MissingTestDocstring
//! [`PM010`]: rules::Rule::GeneratedTitle
//! [`PM011`]: rules::Rule::NestedTestClass
//! [`PM012`]: rules::Rule::UndemonstratedName
//! [`PM013`]: rules::Rule::UnresolvedReference
//! [`PM014`]: rules::Rule::ImportCycle
//! [`PM015`]: rules::Rule::UncoveredName
//! [`PM016`]: rules::Rule::EscapedMath
//! [`PM017`]: rules::Rule::MultiSentenceSummary
//! [`PM018`]: rules::Rule::MissingEntryDocstring
//! [`PM019`]: rules::Rule::LateTestDefinition
//! [`PM020`]: rules::Rule::DownwardImport
//! [`PM021`]: rules::Rule::HiddenNameImport

pub mod aliases;
pub mod cache;
pub mod checks;
pub mod cli;
pub mod code_blocks;
pub mod code_changes;
pub mod commands;
pub mod coverage;
pub mod diff;
pub mod diff_html;
pub mod diff_json;
pub mod diff_markdown;
pub mod diff_pages;
pub mod docstrings;
pub mod git;
pub mod highlighting;
pub mod html;
pub mod imports;
pub mod index;
pub mod layout;
pub mod markdown;
pub mod poster_comparison;
pub mod poster_model;
pub mod posters;
pub mod project;
pub mod python;
pub mod references;
pub mod rules;
pub mod server;
pub mod settings;
pub mod sources;
pub mod summaries;
pub mod terminal;
#[cfg(test)]
mod testing;
pub mod titles;
pub mod violations;
