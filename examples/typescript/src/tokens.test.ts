/** How `tokenize` turns source text into tokens. */

import { describe, expect, test } from "vitest";
import { Token, tokenize } from "./tokens";

const SAMPLE_TEXT = "a bc";

/** Plain input without surprises. */
describe("basics", () => {
  /**
   * Words become tokens.
   *
   * Whitespace separates tokens and does not appear in the output.
   */
  test("words", () => {
    const texts = tokenize(SAMPLE_TEXT).map((token) => token.text);
    expect(texts).toEqual(["a", "bc"]);
  });
});

/** Inputs that tend to break tokenizers. */
describe("edge cases", () => {
  /** Empty input returns no tokens. */
  test("empty", () => {
    expect(tokenize("")).toEqual([]);
  });

  test("token", () => {
    const token: Token = { text: "a" };
    expect(token.text).toBe("a");
  });
});
