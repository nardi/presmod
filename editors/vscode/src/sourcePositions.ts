/**
 * Contains the search for the source position of a word that the user selects on a
 * poster.
 *
 * A poster contains the docstrings and the code from the source files, but the HTML has
 * a source line only for the headings. The search compares the words in the selected
 * block with the words in the source file after the line of the heading. Markdown syntax
 * such as backticks contains no words, so the comparison ignores it. The module has no
 * dependency on the `vscode` API, so that the tests can import it.
 */

/** A position in a text, with a line and a column that are counted from 0. */
export interface TextPosition {
  /** The line, counted from 0. */
  line: number;
  /** The column in UTF-16 code units, counted from 0. */
  column: number;
}

/** A word in the source text and its position. */
interface SourceWord extends TextPosition {
  /** The text of the word. */
  text: string;
}

/** The pattern for a word: letters, digits and underscores. */
const WORD_PATTERN = /[\p{L}\p{N}_]+/gu;

/**
 * The maximum number of source words between two words of the block that are next to
 * each other. Words in the source that the poster does not show, such as the target of
 * a Markdown link, are skipped.
 */
const MAXIMUM_SKIPPED_WORDS = 12;

/** Returns the words in `lines` from the line `startLine` on, with their positions. */
function collectSourceWords(lines: string[], startLine: number): SourceWord[] {
  const words: SourceWord[] = [];
  for (let line = Math.max(startLine, 0); line < lines.length; line++) {
    for (const match of lines[line].matchAll(WORD_PATTERN)) {
      words.push({ text: match[0], line, column: match.index });
    }
  }
  return words;
}

/**
 * Returns the index in `sourceWords` of the word that matches `blockWords[target]`, when
 * the block words up to `target` match source words in order from `start` on.
 */
function alignBlockWords(sourceWords: SourceWord[], start: number, blockWords: string[], target: number): number | undefined {
  let sourceIndex = start;
  for (let blockIndex = 1; blockIndex <= target; blockIndex++) {
    const limit = Math.min(sourceWords.length, sourceIndex + 2 + MAXIMUM_SKIPPED_WORDS);
    let next = sourceIndex + 1;
    while (next < limit && sourceWords[next].text !== blockWords[blockIndex]) {
      next++;
    }
    if (next >= limit) {
      return undefined;
    }
    sourceIndex = next;
  }
  return sourceIndex;
}

/**
 * Returns the source position of the word `blockWords[target]` in `text`, or `undefined`
 * when the word does not occur after the line `startLine`.
 *
 * `blockWords` contains the words of the block on the poster, such as a paragraph or a
 * code block. The result is the first place after `startLine` where the block words up
 * to `target` match source words in the same order. Without such a place, the result is
 * the first occurrence of the word after `startLine`, because the block can contain
 * text that the poster creates, such as a list of re-exports.
 */
export function findWordPosition(text: string, startLine: number, blockWords: string[], target: number): TextPosition | undefined {
  const word = blockWords[target];
  if (word === undefined) {
    return undefined;
  }
  const sourceWords = collectSourceWords(text.split(/\r?\n/), startLine);
  for (let start = 0; start < sourceWords.length; start++) {
    if (sourceWords[start].text !== blockWords[0]) {
      continue;
    }
    const found = alignBlockWords(sourceWords, start, blockWords, target);
    if (found !== undefined) {
      return { line: sourceWords[found].line, column: sourceWords[found].column };
    }
  }
  const first = sourceWords.find((candidate) => candidate.text === word);
  return first === undefined ? undefined : { line: first.line, column: first.column };
}
