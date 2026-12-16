//! Contains `FailingWriter`, a writer for the tests that checks the handling of write
//! errors.
//!
//! The module is compiled only for the tests. The helpers that load a project are in
//! `project::testing`, because they need private items from `project`.

use std::fmt;
use std::io;

/// A writer that accepts a number of writes and then returns an error for each write.
pub struct FailingWriter {
    /// The number of writes that succeed before the first error.
    pub remaining_writes: usize,
    /// Whether a write returned an error.
    pub has_failed: bool,
    /// The kind of the I/O errors.
    pub error_kind: io::ErrorKind,
}

impl FailingWriter {
    /// Creates a writer that accepts `remaining_writes` writes and then returns errors
    /// with the kind `io::ErrorKind::Other`.
    pub fn new(remaining_writes: usize) -> FailingWriter {
        FailingWriter {
            remaining_writes,
            has_failed: false,
            error_kind: io::ErrorKind::Other,
        }
    }

    /// Returns the result for the next write, and counts the write.
    fn count_write(&mut self) -> bool {
        if self.remaining_writes == 0 {
            self.has_failed = true;
            return false;
        }
        self.remaining_writes -= 1;
        true
    }
}

impl fmt::Write for FailingWriter {
    fn write_str(&mut self, _text: &str) -> fmt::Result {
        if self.count_write() {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

impl io::Write for FailingWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.count_write() {
            Ok(buffer.len())
        } else {
            Err(self.error_kind.into())
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Calls `write` with a writer that fails at the first write, then at the second write,
/// and so on, until `write` succeeds. Each call before that must return an error.
///
/// The function therefore runs each error path in `write` that returns a write error.
/// It panics when `write` succeeds after a write error, because then `write` ignored
/// the error.
pub fn assert_write_errors_are_returned<E>(
    mut write: impl FnMut(&mut FailingWriter) -> Result<(), E>,
) {
    for remaining_writes in 0.. {
        let mut writer = FailingWriter::new(remaining_writes);
        let is_ok = write(&mut writer).is_ok();
        assert!(!(is_ok && writer.has_failed), "A write error was ignored.");
        if is_ok {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the failing writer and the write error helper report errors.
    use super::{FailingWriter, assert_write_errors_are_returned};
    use std::fmt;
    use std::fmt::Write;
    use std::io;

    /// The helper calls the closure again with the next write failing, until the closure succeeds.
    #[test]
    fn each_write_fails_in_turn() {
        let mut calls = 0;
        assert_write_errors_are_returned(|writer| {
            calls += 1;
            writer.write_str("a")?;
            writer.write_str("b")
        });
        assert_eq!(calls, 3);
    }

    /// The helper panics when the closure ignores a write error.
    #[test]
    #[should_panic(expected = "A write error was ignored.")]
    fn an_ignored_error_panics() {
        assert_write_errors_are_returned(|writer| {
            let _ = writer.write_str("a");
            Ok::<(), fmt::Error>(())
        });
    }

    /// The `FailingWriter` returns errors from the write after the given number of successful writes.
    #[test]
    fn io_writes_fail_in_turn() {
        let mut writer = FailingWriter::new(1);
        assert!(io::Write::write_all(&mut writer, b"a").is_ok());
        assert!(io::Write::flush(&mut writer).is_ok());
        assert!(io::Write::write_all(&mut writer, b"b").is_err());
    }
}
