/** Tests for the source position of a selected word on a poster. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { findWordPosition } from "../src/sourcePositions.ts";

const SOURCE = [
  "def tokenize(text: str) -> list[Token]:",
  '    """Splits `text` into a list of [tokens](calc.Token.md).',
  "",
  "    The list keeps the text order.",
  '    """',
  "    return [Token(text) for text in text.split()]",
].join("\n");

test("the word position comes from the words before it in the block", () => {
  // The second "text" in the paragraph is in "keeps the text order".
  const words = ["The", "list", "keeps", "the", "text", "order"];
  assert.deepEqual(findWordPosition(SOURCE, 0, words, 4), { line: 3, column: 23 });
  // The link target in the source contains words that the poster does not show.
  const linked = ["Splits", "text", "into", "a", "list", "of", "tokens"];
  assert.deepEqual(findWordPosition(SOURCE, 0, linked, 6), { line: 1, column: 37 });
});

test("a word without matching words before it is the first occurrence after the line", () => {
  assert.deepEqual(findWordPosition(SOURCE, 1, ["Re", "exported", "as", "Token"], 3), { line: 1, column: 50 });
  assert.equal(findWordPosition(SOURCE, 0, ["missing"], 0), undefined);
  assert.equal(findWordPosition(SOURCE, 0, ["text"], 1), undefined);
});
