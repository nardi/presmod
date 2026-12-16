# `geometry`

`shapes::geometry`\
`src/geometry.rs`

Contains [`Square`](#Square), a shape with four equal sides.

The module shows a complete poster for a Rust module.

## Public interface

### `Square` {#Square}

```rust
pub struct Square {
    /// The length of each side.
    pub side: f64,
}
```

A square with a side length.

Demonstrated in: [all](#demonstrations)

### `create_square` {#create_square}

```rust
pub fn create_square(side: f64) -> Square
```

Returns a square with the given side length.

Demonstrated in: [all](#demonstrations)

## Demonstrations {#demonstrations}

Shows how to create a square and measure its area.

### A square has an area {#area}

```rust
use crate::geometry;
```

#### 1. The area of a square with side 3 is 9 {#area.computes_the_area}

```rust
let square: geometry::Square = geometry::create_square(3.0);
assert_eq!(square.area(), 9.0);
assert_eq!(square.side, 3.0);
```
