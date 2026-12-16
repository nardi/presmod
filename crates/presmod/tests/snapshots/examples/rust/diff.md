Poster changes since `HEAD`.

# `tokens`

`demo::tokens`\
`src/tokens.rs`

Splits source text into tokens for the parser.

## Public interface

*4 unchanged blocks*

- `demo::Token`

Demonstrated in: [2.2](#edge_cases.token)

### `tokenize` {#tokenize}

> ```diff
> -pub fn tokenize(text: &str) -> Vec<Token>
> +pub fn tokenize(text: &str, separator: Option<&str>) -> Vec<Token>
> ```
>
> Splits `text` at <ins>`separator`, or at</ins> whitespace <ins>without a separator</ins>.

Re-exported as:

- `demo::tokenize`

Demonstrated in: [1](#basics), [2.1](#edge_cases.empty)

## Demonstrations {#demonstrations}

*2 unchanged blocks*

### 1. Plain input without surprises {#basics}

```rust
use super::SAMPLE_TEXT;
use crate::tokens;
```

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

> ```diff
> -let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT)
> +let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT, None)
>      .into_iter()
>      .map(|token| token.text)
>      .collect();
>  assert_eq!(texts, ["a", "bc"]);
> ```
>
> #### <ins>1.2. A separator replaces the whitespace</ins> {#basics.separator}
>
> ```diff
> +let texts: Vec<String> = tokens::tokenize("a,bc", Some(","))
> +    .into_iter()
> +    .map(|token| token.text)
> +    .collect();
> +assert_eq!(texts, ["a", "bc"]);
> ```

### 2. Inputs that tend to break tokenizers {#edge_cases}

```rust
use crate::tokens;
```

#### 2.1. Empty input returns no tokens {#edge_cases.empty}

> ```diff
> -assert_eq!(tokens::tokenize(""), []);
> +assert_eq!(tokens::tokenize("", None), []);
> ```

#### 2.2. Token {#edge_cases.token}

```rust
let token = tokens::Token {
    text: "a".to_string(),
};
assert_eq!(token.text, "a");
```
