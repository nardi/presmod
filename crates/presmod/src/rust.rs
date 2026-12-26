//! Contains the Rust frontend, which reads Rust source files into the language-neutral
//! summaries and posters.
//!
//! The submodules correspond to the stages that read a Rust project. They exist next
//! to the Python code, because each stage depends on the syntax of the language, and
//! the code after the stages does not.

pub mod demonstrations;
pub mod imports;
pub mod interface;
pub mod layout;
pub mod placement;

pub use demonstrations::{create_rust_demonstrations_section, find_rust_demonstrated_items};
pub use interface::{
    create_rust_interface_section, find_test_module, read_rust_module_docstring,
    summarize_rust_file,
};
pub use layout::{discover_rust_layout, find_external_test_files};
pub use placement::report_placement_violations;
