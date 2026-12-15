//! Contains `double`, which doubles a number, and a second line.
//!
//! The module has several violations.

pub use crate::geometry::*;

pub mod inline {
    pub fn nothing() {}
}

pub fn double(value: i32) -> i32 {
    value * 2
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_works() {}
}

pub fn after_tests() {}
