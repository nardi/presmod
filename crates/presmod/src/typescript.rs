//! Contains the JavaScript/TypeScript frontend, which reads JavaScript and TypeScript
//! source files into the language-neutral summaries and posters.
//!
//! The submodules correspond to the stages that read a project, as in the other frontends.
//! The parser in `js_syntax` is a separate module, because it depends on no other part of
//! the project.

pub mod demonstrations;
pub mod imports;
pub mod interface;
pub mod layout;

pub use demonstrations::{collect_demonstration_anchors, create_typescript_demonstrations_section};
pub use imports::resolve_specifier;
pub use interface::{
    create_typescript_interface_section, read_typescript_module_docstring,
    summarize_typescript_file,
};
pub use layout::discover_typescript_layout;
