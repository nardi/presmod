# `tokens`

`demo/tokens`\
`src/tokens.ts`

Splits source text into tokens for the parser.

## Public interface

### `Token` {#Token}

```typescript
interface Token {
  /** The characters of the word. */
  text: string;
}
```

A word in the source text.

Re-exported as:

- `demo/Token`

Demonstrated in: [2.2](#edge-cases.token)

### `tokenize` {#tokenize}

```typescript
function tokenize(text: string): Token[]
```

Splits `text` at whitespace.

Re-exported as:

- `demo/tokenize`

Demonstrated in: [1](#basics), [2.1](#edge-cases.empty)

## Demonstrations {#demonstrations}

How [`tokenize`](#tokenize) turns source text into tokens.

```typescript
const SAMPLE_TEXT = "a bc";
```

### 1. Plain input without surprises {#basics}

#### 1.1. Words become tokens {#basics.words}

Whitespace separates tokens and does not appear in the output.

```typescript
const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
expect(texts).toEqual(["a", "bc"]);
```

### 2. Inputs that tend to break tokenizers {#edge-cases}

#### 2.1. Empty input returns no tokens {#edge-cases.empty}

```typescript
expect(tokenize("")).toEqual([]);
```

#### 2.2. token {#edge-cases.token}

```typescript
const token: Token = { text: "a" };
expect(token.text).toBe("a");
```
