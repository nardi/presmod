//! Contains the Python frontend, which reads Python source files into the
//! language-neutral summaries and posters.
//!
//! The submodules correspond to the stages that read a Python project. They exist next
//! to the Rust code, because each stage depends on the syntax of the language, and the
//! code after the stages does not.

pub mod definition_order;
pub mod demonstrations;
pub mod imports;
pub mod interface;
pub mod layout;
pub mod summary;

pub use demonstrations::{create_python_demonstrations_section, find_python_demonstrated_names};
pub use interface::create_python_interface_section;
pub use layout::discover_python_layout;
pub use summary::summarize_python_file;
