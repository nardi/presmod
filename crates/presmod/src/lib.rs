//! Contains the modules that implement `presmod`. The binary calls `cli::run`, the
//! command line entry point. The library exists so that the unit tests and the
//! integration tests can call the modules directly.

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
