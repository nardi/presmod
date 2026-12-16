//! Contains `Square`, a shape with four equal sides.
//!
//! The module shows a complete poster for a Rust module.

/// A square with a side length.
pub struct Square {
    /// The length of each side.
    pub side: f64,
}

impl Square {
    /// Returns the area of the square.
    pub fn area(&self) -> f64 {
        self.side * self.side
    }
}

/// Returns a square with the given side length.
pub fn create_square(side: f64) -> Square {
    Square { side }
}

#[cfg(test)]
mod tests {
    //! Shows how to create a square and measure its area.

    /// A square has an area.
    mod area {
        use crate::geometry;

        /// The area of a square with side 3 is 9.
        #[test]
        fn computes_the_area() {
            let square: geometry::Square = geometry::create_square(3.0);
            assert_eq!(square.area(), 9.0);
            assert_eq!(square.side, 3.0);
        }
    }
}
