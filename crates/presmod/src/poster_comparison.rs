//! Contains `compare_posters`, which compares two poster markdown texts block by block,
//! and the token comparison for the word highlights.
//!
//! A block is a top-level element of the markdown, such as a heading, a paragraph, a list
//! or a code block. The comparison uses only the markdown text. The HTML writer in
//! `diff_html` and the markdown writer in `diff_markdown` both write the result of
//! `compare_posters`, so the two formats show the same changes. The module also contains
//! `fold_unchanged_blocks`, which selects the unchanged blocks that a page with a
//! limited context leaves out, for both writers.

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
use similar::{Algorithm, DiffTag};

use crate::markdown::markdown_options;

/// The kind of a markdown block, as far as the comparison treats the kinds differently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockKind {
    /// A heading.
    Heading,
    /// A paragraph, and whether it contains emphasis outside a code span.
    Paragraph { has_emphasis: bool },
    /// A code block, with its language and its text.
    CodeBlock { language: String, code: String },
    /// Another block, such as a list, a table or a block quote.
    Other,
}

/// A top-level element of the poster markdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownBlock<'m> {
    /// The markdown text, without the line break at the end.
    pub text: &'m str,
    /// The kind of the block.
    pub kind: BlockKind,
}

/// One element in the comparison of two posters.
///
/// The variants that are not `Unchanged` form the replaced runs. In a replaced run, the
/// blocks at one position in the old and the new run are next to each other, with the
/// old block first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockRun<'m> {
    /// A block in both posters.
    Unchanged(MarkdownBlock<'m>),
    /// A block only in the old poster.
    Deleted(MarkdownBlock<'m>),
    /// A block only in the new poster.
    Inserted(MarkdownBlock<'m>),
    /// Two similar code blocks at the same position, shown as a line diff.
    CodeLineDiff {
        /// The language of the new code block.
        language: String,
        /// The code in the old block.
        old: String,
        /// The code in the new block.
        new: String,
    },
    /// Two paragraphs or two headings at the same position, shown with word highlights.
    WordDiff {
        /// The block in the old poster.
        old: MarkdownBlock<'m>,
        /// The block in the new poster.
        new: MarkdownBlock<'m>,
    },
}

/// Returns the kind of the block that starts with `tag`.
fn find_block_kind(tag: &Tag<'_>) -> BlockKind {
    match tag {
        Tag::Heading { .. } => BlockKind::Heading,
        Tag::Paragraph => BlockKind::Paragraph {
            has_emphasis: false,
        },
        Tag::CodeBlock(kind) => {
            let language = match kind {
                CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
                CodeBlockKind::Indented => "",
            };
            BlockKind::CodeBlock {
                language: language.to_owned(),
                code: String::new(),
            }
        }
        _ => BlockKind::Other,
    }
}

/// Splits markdown into its top-level blocks.
pub fn split_markdown_blocks(markdown: &str) -> Vec<MarkdownBlock<'_>> {
    let mut blocks = Vec::new();
    let mut depth = 0_usize;
    let mut current: Option<(Range<usize>, BlockKind)> = None;
    for (event, range) in Parser::new_ext(markdown, markdown_options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    current = Some((range, find_block_kind(&tag)));
                } else if matches!(tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
                    && let Some((_, BlockKind::Paragraph { has_emphasis })) = &mut current
                {
                    *has_emphasis = true;
                }
                depth += 1;
            }
            Event::End(_) => {
                depth -= 1;
                if depth == 0
                    && let Some((range, kind)) = current.take()
                {
                    let text = markdown[range].trim_end();
                    blocks.push(MarkdownBlock { text, kind });
                }
            }
            Event::Text(text) => {
                if let Some((_, BlockKind::CodeBlock { code, .. })) = &mut current {
                    code.push_str(&text);
                }
            }
            // A thematic break is a block without a start and an end event.
            _ if depth == 0 => {
                let text = markdown[range].trim_end();
                blocks.push(MarkdownBlock {
                    text,
                    kind: BlockKind::Other,
                });
            }
            _ => {}
        }
    }
    blocks
}

/// Returns the length of a demonstration number with its period and space at the start
/// of `text`, such as `1.2. `, or 0.
fn measure_demonstration_number(text: &str) -> usize {
    let digits_and_periods = text
        .find(|character: char| !character.is_ascii_digit() && character != '.')
        .unwrap_or(text.len());
    let number = &text[..digits_and_periods];
    let is_number = number.ends_with('.')
        && number.starts_with(|character: char| character.is_ascii_digit())
        && text[digits_and_periods..].starts_with(' ');
    if is_number { digits_and_periods + 1 } else { 0 }
}

/// Returns the length of the heading marker at the start of a heading, with the
/// demonstration number, such as `### 1.2. `.
fn measure_heading_prefix(text: &str) -> usize {
    let marker = text.len() - text.trim_start_matches('#').len();
    let spaces = text[marker..].len() - text[marker..].trim_start().len();
    let start = marker + spaces;
    start + measure_demonstration_number(&text[start..])
}

/// Returns the start of the attribute at the end of a heading, such as ` {#tokenize}`,
/// or the length of the heading if it has no attribute.
pub(crate) fn find_heading_attribute(text: &str) -> usize {
    match text.rfind(" {") {
        Some(start) if text.ends_with('}') => start,
        _ => text.len(),
    }
}

/// Splits a heading into the prefix, the content and the attribute.
///
/// The prefix is the heading marker with the demonstration number, such as `### 1.2. `,
/// and the attribute is the text from the space before `{`, such as ` {#tokenize}`.
pub fn split_heading(text: &str) -> (&str, &str, &str) {
    let start = measure_heading_prefix(text);
    let end = find_heading_attribute(text).max(start);
    (&text[..start], &text[start..end], &text[end..])
}

/// Returns the number of `#` characters at the start of a heading.
pub fn measure_heading_level(text: &str) -> usize {
    text.len() - text.trim_start_matches('#').len()
}

/// The text at the start of a paragraph that lists the demonstrations of an entry.
const DEMONSTRATION_LIST_START: &str = "Demonstrated in: ";

/// Returns the text of a block for the comparison, without the demonstration numbers.
///
/// A new or removed demonstration changes the numbers of the demonstrations after it.
/// These numbers are in the demonstration headings and in the link labels of the
/// "Demonstrated in" paragraphs.
pub(crate) fn create_comparison_text(block: &MarkdownBlock<'_>) -> String {
    match block.kind {
        BlockKind::Heading => {
            let level = measure_heading_level(block.text);
            let prefix = measure_heading_prefix(block.text);
            format!("{} {}", &block.text[..level], &block.text[prefix..])
        }
        _ if block.text.starts_with(DEMONSTRATION_LIST_START) => {
            let mut text = String::new();
            for (position, part) in block.text.split('[').enumerate() {
                if position > 0 {
                    text.push('[');
                }
                let label_end = part.find("](").unwrap_or(0);
                let is_number = label_end > 0
                    && part[..label_end]
                        .chars()
                        .all(|character| character.is_ascii_digit() || character == '.');
                if is_number {
                    text.push_str(&part[label_end..]);
                } else {
                    text.push_str(part);
                }
            }
            text
        }
        _ => block.text.to_owned(),
    }
}

/// Returns the length of the token at the start of `text`, which is not empty.
///
/// A token is a code span, an inline math span, a link, an HTML tag, an escaped
/// character, a word, a run of white space or one other character. A code span, a math
/// span or a link without its end is one character.
fn measure_token(text: &str) -> usize {
    let first = text.chars().next().map_or(0, char::len_utf8);
    let find_end = |start: usize, end: &str| {
        text[start..]
            .find(end)
            .map(|position| start + position + end.len())
    };
    let span = match text.as_bytes()[0] {
        b'`' => {
            let run = text.len() - text.trim_start_matches('`').len();
            find_end(run, &text[..run])
        }
        b'$' if text.starts_with("$$") => find_end(2, "$$"),
        b'$' => find_end(1, "$"),
        b'[' => find_end(1, "](").and_then(|start| find_end(start, ")")),
        b'<' => find_end(1, ">"),
        b'\\' => Some(1 + text[1..].chars().next().map_or(0, char::len_utf8)),
        _ => None,
    };
    if let Some(length) = span {
        return length;
    }
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let first_character = text.chars().next().unwrap_or(' ');
    let same_class = |character: char| {
        if is_word(first_character) {
            is_word(character)
        } else {
            character.is_whitespace()
        }
    };
    if is_word(first_character) || first_character.is_whitespace() {
        text.find(|character: char| !same_class(character))
            .unwrap_or(text.len())
    } else {
        first
    }
}

/// Splits markdown text into tokens, as `measure_token` describes.
pub(crate) fn split_markdown_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let length = measure_token(rest);
        tokens.push(&rest[..length]);
        rest = &rest[length..];
    }
    tokens
}

/// One element in the comparison of two texts token by token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenRun<'t> {
    /// Tokens in both texts.
    Equal(Vec<&'t str>),
    /// Tokens that the new text has in place of the old tokens. One of the two lists can
    /// be empty.
    Replaced {
        /// The tokens in the old text.
        deleted: Vec<&'t str>,
        /// The tokens in the new text.
        inserted: Vec<&'t str>,
    },
}

/// Compares two markdown texts token by token, as `measure_token` splits them.
pub fn compare_tokens<'t>(old: &'t str, new: &'t str) -> Vec<TokenRun<'t>> {
    let old_tokens = split_markdown_tokens(old);
    let new_tokens = split_markdown_tokens(new);
    let mut runs = Vec::new();
    // `capture_diff_slices` returns a deletion next to an insertion as one replace
    // operation, so each replaced stretch is one run.
    for operation in similar::capture_diff_slices(Algorithm::Myers, &old_tokens, &new_tokens) {
        let (tag, old_range, new_range) = operation.as_tag_tuple();
        let deleted = old_tokens[old_range].to_vec();
        let inserted = new_tokens[new_range].to_vec();
        if tag == DiffTag::Equal {
            runs.push(TokenRun::Equal(inserted));
        } else {
            runs.push(TokenRun::Replaced { deleted, inserted });
        }
    }
    runs
}

/// Returns whether a paired old and new block get word highlights.
///
/// Only paragraphs without emphasis outside code spans, and headings with the same level,
/// get word highlights.
fn has_word_highlights(old: &MarkdownBlock<'_>, new: &MarkdownBlock<'_>) -> bool {
    let paragraph = BlockKind::Paragraph {
        has_emphasis: false,
    };
    if old.kind == paragraph && new.kind == paragraph {
        return true;
    }
    old.kind == BlockKind::Heading
        && new.kind == BlockKind::Heading
        && measure_heading_level(old.text) == measure_heading_level(new.text)
}

/// The smallest share of equal characters for which two code blocks at the same position
/// show a line diff.
const CODE_SIMILARITY_LIMIT: f32 = 0.5;

/// Returns whether two code blocks have enough equal characters for a line diff.
///
/// The share is the `similar` ratio, which is twice the number of equal characters
/// divided by the number of characters in both blocks. Two code blocks with a smaller
/// share show as a deleted and an inserted block.
fn is_similar_code(old: &str, new: &str) -> bool {
    similar::TextDiff::from_chars(old, new).ratio() >= CODE_SIMILARITY_LIMIT
}

/// Appends the runs for blocks that the comparison replaced.
///
/// The function pairs the deleted and the inserted blocks at the same position in the
/// run. A pair of similar code blocks is a line diff, and a pair of paragraphs or
/// headings is a word diff.
fn append_replaced_blocks<'m>(
    runs: &mut Vec<BlockRun<'m>>,
    old_blocks: &[MarkdownBlock<'m>],
    new_blocks: &[MarkdownBlock<'m>],
) {
    for position in 0..old_blocks.len().max(new_blocks.len()) {
        let pair = (old_blocks.get(position), new_blocks.get(position));
        if let (Some(old_block), Some(new_block)) = pair {
            if let (
                BlockKind::CodeBlock { code: old_code, .. },
                BlockKind::CodeBlock {
                    language,
                    code: new_code,
                },
            ) = (&old_block.kind, &new_block.kind)
                && is_similar_code(old_code, new_code)
            {
                runs.push(BlockRun::CodeLineDiff {
                    language: language.clone(),
                    old: old_code.clone(),
                    new: new_code.clone(),
                });
                continue;
            }
            if has_word_highlights(old_block, new_block) {
                runs.push(BlockRun::WordDiff {
                    old: old_block.clone(),
                    new: new_block.clone(),
                });
                continue;
            }
        }
        if let Some(old_block) = pair.0 {
            runs.push(BlockRun::Deleted(old_block.clone()));
        }
        if let Some(new_block) = pair.1 {
            runs.push(BlockRun::Inserted(new_block.clone()));
        }
    }
}

/// The number of blocks at the start of a poster that form its header: the title and
/// the paragraph with the module path and the file path.
pub const HEADER_BLOCK_COUNT: usize = 2;

/// Compares two poster markdown texts block by block.
///
/// The header blocks are not compared. They come from the new poster as `Unchanged`, so
/// a moved module has a plain header. The other blocks are compared without the
/// demonstration numbers, so a renumbered demonstration is unchanged.
pub fn compare_posters<'m>(old: &'m str, new: &'m str) -> Vec<BlockRun<'m>> {
    let old_blocks = split_markdown_blocks(old);
    let new_blocks = split_markdown_blocks(new);
    let old_start = HEADER_BLOCK_COUNT.min(old_blocks.len());
    let new_start = HEADER_BLOCK_COUNT.min(new_blocks.len());
    let mut runs: Vec<BlockRun<'m>> = new_blocks[..new_start]
        .iter()
        .cloned()
        .map(BlockRun::Unchanged)
        .collect();
    let old_blocks = &old_blocks[old_start..];
    let new_blocks = &new_blocks[new_start..];
    let old_texts: Vec<String> = old_blocks.iter().map(create_comparison_text).collect();
    let new_texts: Vec<String> = new_blocks.iter().map(create_comparison_text).collect();
    for operation in similar::capture_diff_slices(Algorithm::Myers, &old_texts, &new_texts) {
        let (tag, old_range, new_range) = operation.as_tag_tuple();
        if tag == DiffTag::Equal {
            runs.extend(
                new_blocks[new_range]
                    .iter()
                    .cloned()
                    .map(BlockRun::Unchanged),
            );
        } else {
            append_replaced_blocks(&mut runs, &old_blocks[old_range], &new_blocks[new_range]);
        }
    }
    runs
}

/// A block on a module page, as far as the folding of unchanged blocks needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldableBlock {
    /// Whether the block shows a change.
    pub is_changed: bool,
    /// The heading level for an unchanged heading, or `None` for all other blocks.
    pub heading_level: Option<usize>,
}

/// An item on a module page after the folding of unchanged blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldedItem {
    /// The block at this index in the input.
    Block(usize),
    /// A stretch of unchanged blocks that the page leaves out, with the number of blocks.
    /// The number is always 2 or more.
    Fold(usize),
}

/// Returns the items of a module page on which unchanged blocks are folded.
///
/// The blocks that are at most `context` blocks before or after a changed block stay.
/// The nearest unchanged heading of each level above a changed block also stays, so
/// that the reader sees the section and the chapter of the change. All other unchanged
/// blocks are folded, but a single block is never folded, because the fold line would
/// not make the page shorter.
pub fn fold_unchanged_blocks(blocks: &[FoldableBlock], context: usize) -> Vec<FoldedItem> {
    let mut is_kept = vec![false; blocks.len()];
    for (index, block) in blocks.iter().enumerate() {
        if !block.is_changed {
            continue;
        }
        let end = index
            .saturating_add(context)
            .saturating_add(1)
            .min(blocks.len());
        is_kept[index.saturating_sub(context)..end].fill(true);
        // The heading levels above the change decrease towards the start of the page.
        let mut level_limit = usize::MAX;
        for (earlier, earlier_block) in blocks[..index].iter().enumerate().rev() {
            if let Some(level) = earlier_block.heading_level
                && level < level_limit
            {
                is_kept[earlier] = true;
                level_limit = level;
            }
        }
    }
    let mut items = Vec::new();
    let mut index = 0;
    while index < blocks.len() {
        let folded_count = is_kept[index..].iter().take_while(|kept| !**kept).count();
        if folded_count >= 2 {
            items.push(FoldedItem::Fold(folded_count));
            index += folded_count;
        } else {
            items.push(FoldedItem::Block(index));
            index += 1;
        }
    }
    items
}

#[cfg(test)]
mod tests {
    //! Shows how the comparison splits, compares and folds poster markdown.
    use super::{
        BlockKind, BlockRun, FoldableBlock, FoldedItem, HEADER_BLOCK_COUNT, MarkdownBlock,
        TokenRun, compare_posters, compare_tokens, create_comparison_text, find_heading_attribute,
        fold_unchanged_blocks, measure_heading_level, split_heading, split_markdown_blocks,
        split_markdown_tokens,
    };

    /// `split_markdown_blocks` gives each top-level block its text and a kind, such as heading or code block.
    #[test]
    fn blocks_have_their_kinds() {
        let markdown = "# Title {#title}\n\nSome *text* `c`.\n\n```python\nx = 1\n```\n\n- item\n\n---\n\n    indented\n";
        let blocks = split_markdown_blocks(markdown);
        let kinds: Vec<&BlockKind> = blocks.iter().map(|block| &block.kind).collect();
        assert_eq!(
            kinds,
            [
                &BlockKind::Heading,
                &BlockKind::Paragraph { has_emphasis: true },
                &BlockKind::CodeBlock {
                    language: "python".to_owned(),
                    code: "x = 1\n".to_owned()
                },
                &BlockKind::Other,
                &BlockKind::Other,
                &BlockKind::CodeBlock {
                    language: String::new(),
                    code: "indented\n".to_owned()
                },
            ]
        );
        assert_eq!(blocks[0].text, "# Title {#title}");
        assert_eq!(blocks[4].text, "---");
    }

    /// `create_comparison_text` removes demonstration numbers from headings and demonstration links, and keeps other numbers.
    #[test]
    fn comparison_texts_omit_the_demonstration_numbers() {
        let compare =
            |text: &str, kind: BlockKind| create_comparison_text(&MarkdownBlock { text, kind });
        assert_eq!(
            compare("### 1.2. Title {#name}", BlockKind::Heading),
            "### Title {#name}"
        );
        assert_eq!(find_heading_attribute("# a {b"), 6);
        assert_eq!(
            compare("## 2025 results", BlockKind::Heading),
            "## 2025 results"
        );
        let paragraph = BlockKind::Paragraph {
            has_emphasis: false,
        };
        assert_eq!(
            compare(
                "Demonstrated in: [1.2](#a), [b](#b), [x[2](#c)",
                paragraph.clone()
            ),
            "Demonstrated in: [](#a), [b](#b), [x[](#c)"
        );
        assert_eq!(compare("Plain [1](#a)", paragraph), "Plain [1](#a)");
    }

    /// `split_markdown_tokens` keeps code spans, math, links and HTML tags as one token each.
    #[test]
    fn tokens_keep_spans_together() {
        let text = "a `b c` $x y$ $$z$$ [l m](u) <br> \\* word_2, `open [open $";
        assert_eq!(
            split_markdown_tokens(text),
            [
                "a", " ", "`b c`", " ", "$x y$", " ", "$$z$$", " ", "[l m](u)", " ", "<br>", " ",
                "\\*", " ", "word_2", ",", " ", "`", "open", " ", "[", "open", " ", "$"
            ]
        );
        assert_eq!(split_markdown_tokens("\\"), ["\\"]);
    }

    /// The header blocks for a poster in a test.
    const HEADER: &str = "# `m`\n\n`m`\\\n`m.py`\n\n";

    /// Returns the comparison of two posters with `HEADER`, as short labels.
    fn compare(old: &str, new: &str) -> Vec<String> {
        let old = format!("{HEADER}{old}");
        let new = format!("{HEADER}{new}");
        compare_posters(&old, &new)
            .iter()
            .skip(HEADER_BLOCK_COUNT)
            .map(|run| match run {
                BlockRun::Unchanged(block) => format!("={}", block.text),
                BlockRun::Deleted(block) => format!("-{}", block.text),
                BlockRun::Inserted(block) => format!("+{}", block.text),
                BlockRun::CodeLineDiff { language, old, new } => {
                    format!("code {language}: {old:?} {new:?}")
                }
                BlockRun::WordDiff { old, new } => format!("words {} {}", old.text, new.text),
            })
            .collect()
    }

    /// Blocks in only one poster become inserted or deleted runs, and shared blocks become unchanged runs.
    #[test]
    fn unchanged_inserted_and_deleted_blocks_are_runs() {
        assert_eq!(compare("A.\n\nB.\n", "A.\n\nB.\n"), ["=A.", "=B."]);
        assert_eq!(compare("A.\n", "A.\n\n- b\n"), ["=A.", "+- b"]);
        assert_eq!(compare("A.\n\n- b\n", "A.\n"), ["=A.", "-- b"]);
        assert_eq!(
            compare("- a\n", "| b |\n| --- |\n"),
            ["-- a", "+| b |\n| --- |"]
        );
    }

    /// A renumbered demonstration stays unchanged in `compare_posters`.
    #[test]
    fn renumbered_demonstrations_are_unchanged() {
        let old = "### 1. Title {#a}\n\nDemonstrated in: [1](#a)\n";
        let new = "### 2. Title {#a}\n\nDemonstrated in: [2](#a)\n";
        assert_eq!(
            compare(old, new),
            ["=### 2. Title {#a}", "=Demonstrated in: [2](#a)"]
        );
    }

    /// Similar code blocks form one line diff, and dissimilar code blocks form a deleted and an inserted block.
    #[test]
    fn similar_code_blocks_are_line_diffs() {
        let old = "```python\nx = 1\ny = 2\n```\n";
        let new = "```python\nx = 1\ny = 3\n```\n";
        assert_eq!(
            compare(old, new),
            ["code python: \"x = 1\\ny = 2\\n\" \"x = 1\\ny = 3\\n\""]
        );
        let different = compare("```\nabc\n```\n", "```\nxyz\n```\n");
        assert_eq!(different, ["-```\nabc\n```", "+```\nxyz\n```"]);
    }

    /// Two paragraphs without emphasis, or two headings of one level, at the same position form a word diff.
    #[test]
    fn paired_prose_blocks_are_word_diffs() {
        assert_eq!(
            compare("One two.\n\n## A\n", "One three.\n\n## B\n"),
            ["words One two. One three.", "words ## A ## B"]
        );
        assert_eq!(
            compare("Some *text*.\n\n# A\n", "Some *word*.\n\n## A\n"),
            ["-Some *text*.", "+Some *word*.", "-# A", "+## A"]
        );
    }

    /// `compare_posters` returns the header from the new poster as an unchanged run.
    #[test]
    fn the_header_comes_from_the_new_poster() {
        let runs = compare_posters("# `a`\n\n`a`\n", "# `b`\n\n`b`\n");
        let texts: Vec<&BlockRun<'_>> = runs.iter().collect();
        assert!(matches!(texts[0], BlockRun::Unchanged(block) if block.text == "# `b`"));
        assert_eq!(runs.len(), 2);
    }

    /// `compare_tokens` puts each replaced stretch into one `TokenRun::Replaced` run.
    #[test]
    fn replaced_tokens_form_one_run() {
        assert_eq!(
            compare_tokens("a b c", "a x c"),
            [
                TokenRun::Equal(vec!["a", " "]),
                TokenRun::Replaced {
                    deleted: vec!["b"],
                    inserted: vec!["x"]
                },
                TokenRun::Equal(vec![" ", "c"]),
            ]
        );
        assert_eq!(
            compare_tokens("a", "a b"),
            [
                TokenRun::Equal(vec!["a"]),
                TokenRun::Replaced {
                    deleted: vec![],
                    inserted: vec![" ", "b"]
                },
            ]
        );
    }

    /// Returns the foldable blocks for a page that the characters in `layout` describe:
    /// `c` is a changed block, a digit is an unchanged heading of that level, and `.` is
    /// another unchanged block.
    fn create_foldable_blocks(layout: &str) -> Vec<FoldableBlock> {
        layout
            .chars()
            .map(|character| FoldableBlock {
                is_changed: character == 'c',
                heading_level: character.to_digit(10).map(|level| level as usize),
            })
            .collect()
    }

    /// Returns the folded page for `layout` as text, with each fold as its count in
    /// brackets.
    fn fold_layout(layout: &str, context: usize) -> String {
        let characters: Vec<char> = layout.chars().collect();
        fold_unchanged_blocks(&create_foldable_blocks(layout), context)
            .into_iter()
            .map(|item| match item {
                FoldedItem::Block(index) => characters[index].to_string(),
                FoldedItem::Fold(count) => format!("[{count}]"),
            })
            .collect()
    }

    /// `fold_unchanged_blocks` folds unchanged blocks far from a change, but keeps single blocks in place.
    #[test]
    fn unchanged_blocks_far_from_a_change_are_folded() {
        // A change at the start, in the middle and at the end of the page.
        assert_eq!(fold_layout("c.......", 1), "c.[6]");
        assert_eq!(fold_layout("....c....", 1), "[3].c.[3]");
        assert_eq!(fold_layout(".......c", 2), "[5]..c");
        // A single block is written in place of a fold line.
        assert_eq!(fold_layout(".c...c.", 1), ".c...c.");
        assert_eq!(fold_layout("cc", 0), "cc");
        assert_eq!(fold_layout("....", 3), "[4]");
    }

    /// The nearest heading of each level above a change stays on the page.
    #[test]
    fn the_enclosing_headings_of_a_change_stay() {
        assert_eq!(fold_layout("2..3..3....c..", 1), "2[5]3[3].c..");
        assert_eq!(fold_layout("2..2...3..c", 0), "[3]2[3]3[2]c");
    }

    /// A heading splits into its prefix with the demonstration number, its content and its attribute.
    #[test]
    fn headings_split_into_prefix_content_and_attribute() {
        assert_eq!(
            split_heading("### 1.2. Title {#name}"),
            ("### 1.2. ", "Title", " {#name}")
        );
        assert_eq!(
            split_heading("## 2025 results"),
            ("## ", "2025 results", "")
        );
        assert_eq!(split_heading("# `m`"), ("# ", "`m`", ""));
        assert_eq!(split_heading("# a {b"), ("# ", "a {b", ""));
    }

    /// The level of a heading is the number of `#` characters at its start.
    #[test]
    fn heading_levels_count_the_number_signs() {
        assert_eq!(measure_heading_level("# Title"), 1);
        assert_eq!(measure_heading_level("### 1.2. Title"), 3);
        assert_eq!(measure_heading_level("Title #"), 0);
    }
}
