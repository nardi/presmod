/** Splits source text into tokens for the parser. */

/** A word in the source text. */
export interface Token {
  /** The characters of the word. */
  text: string;
}

/** Splits `text` at whitespace. */
export function tokenize(text: string): Token[] {
  return text
    .split(/\s+/)
    .filter((word) => word !== "")
    .map((word) => ({ text: word }));
}
