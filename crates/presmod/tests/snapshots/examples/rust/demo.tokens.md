# `tokens`

`demo::tokens`\
`src/tokens.rs`

Splits source text into tokens for the parser.

## Public interface

### `Token` {#Token}

```rust
pub struct Token {
    /// The characters of the word.
    pub text: String,
}
```

A word in the source text.

Re-exported as:

- `demo::Token`

Demonstrated in: [2.2](#edge_cases.token)

### `tokenize` {#tokenize}

```rust
pub fn tokenize(text: &str) -> Vec<Token>
```

Splits `text` at whitespace.

Re-exported as:

- `demo::tokenize`

Demonstrated in: [1](#basics), [2.1](#edge_cases.empty)

## Demonstrations {#demonstrations}

How [`tokenize`](#tokenize) turns source text into tokens.

```rust
use super::*;

const SAMPLE_TEXT: &str = "a bc";
```

### 1. Plain input without surprises {#basics}

```rust
use super::*;
```

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

```rust
let texts: Vec<String> = tokenize(SAMPLE_TEXT)
    .into_iter()
    .map(|token| token.text)
    .collect();
assert_eq!(texts, ["a", "bc"]);
```

### 2. Inputs that tend to break tokenizers {#edge_cases}

```rust
use super::*;
```

#### 2.1. Empty input returns no tokens {#edge_cases.empty}

```rust
assert_eq!(tokenize(""), []);
```

#### 2.2. Token {#edge_cases.token}

```rust
let token = Token {
    text: "a".to_string(),
};
assert_eq!(token.text, "a");
```
