//! The `presmod` command.

use std::process::ExitCode;

/// The memory allocator for the command. The parsers allocate many small objects, and
/// `mimalloc` allocates them faster than the system allocator.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    presmod::cli::run()
}
