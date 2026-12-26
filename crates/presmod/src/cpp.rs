//! Contains the C/C++ frontend, which reads C/C++ source files into the language-neutral
//! summaries and posters.
//!
//! The submodules correspond to the stages that read a C/C++ project, as in the Rust
//! frontend. The scanner in `cpp_syntax` is a separate module, because it depends on no
//! other part of the project.

pub mod demonstrations;
pub mod imports;
pub mod interface;
pub mod layout;

pub use demonstrations::{collect_demonstration_anchors, create_cpp_demonstrations_section};
pub use imports::{IncludeScope, resolve_include};
pub use interface::{create_cpp_interface_section, read_cpp_module_docstring, summarize_cpp_file};
pub use layout::discover_cpp_layout;
