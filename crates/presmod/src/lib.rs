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
//! [`PM001`]: checks::Rule::MissingModuleDocstring
//! [`PM002`]: checks::Rule::MissingAll
//! [`PM003`]: checks::Rule::NonLiteralAll
//! [`PM004`]: checks::Rule::UnresolvedAllName
//! [`PM005`]: checks::Rule::MissingTestFile
//! [`PM006`]: checks::Rule::OrphanTestFile
//! [`PM007`]: checks::Rule::SharedTestFile
//! [`PM008`]: checks::Rule::MissingTestFileDocstring
//! [`PM009`]: checks::Rule::MissingTestDocstring
//! [`PM010`]: checks::Rule::GeneratedTitle
//! [`PM011`]: checks::Rule::NestedTestClass
//! [`PM012`]: checks::Rule::UndemonstratedName
//! [`PM013`]: checks::Rule::UnresolvedReference
//! [`PM014`]: checks::Rule::ImportCycle
//! [`PM015`]: checks::Rule::UncoveredName
//! [`PM016`]: checks::Rule::EscapedMath

pub mod aliases;
pub mod cache;
pub mod checks;
pub mod cli;
pub mod code_changes;
pub mod commands;
pub mod coverage;
pub mod demonstrations;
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
pub mod interface;
pub mod layout;
pub mod markdown;
pub mod poster_comparison;
pub mod posters;
pub mod project;
pub mod references;
pub mod rules;
pub mod server;
pub mod settings;
pub mod sources;
pub mod terminal;
#[cfg(test)]
mod testing;
pub mod titles;
