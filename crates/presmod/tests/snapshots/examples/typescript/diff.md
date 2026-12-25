Poster changes since `HEAD`.

# `tokens`

`demo/tokens`\
`src/tokens.ts`

Splits source text into tokens for the parser.

## Public interface

*4 unchanged blocks*

- `demo/Token`

Demonstrated in: [2.2](#edge-cases.token)

### `tokenize` {#tokenize}

> ```diff
> -function tokenize(text: string): Token[]
> +function tokenize(text: string, separator?: string): Token[]
> ```
>
> Splits `text` at <ins>`separator`, or at</ins> whitespace <ins>without a separator</ins>.

Re-exported as:

- `demo/tokenize`

Demonstrated in: [1](#basics), [2.1](#edge-cases.empty)

## Demonstrations {#demonstrations}

*2 unchanged blocks*

### 1. Plain input without surprises {#basics}

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

```typescript
const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
expect(texts).toEqual(["a", "bc"]);
```

> #### <ins>1.2. A separator replaces the whitespace</ins> {#basics.separator}
>
> ```diff
> +const texts = tokenize("a,bc", ",").map((token) => token.text);
> +expect(texts).toEqual(["a", "bc"]);
> ```

### 2. Inputs that tend to break tokenizers {#edge-cases}

#### 2.1. Empty input returns no tokens {#edge-cases.empty}

```typescript
expect(tokenize("")).toEqual([]);
```

*2 unchanged blocks*
