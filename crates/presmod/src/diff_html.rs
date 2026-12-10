//! Contains `write_poster_diff_html`, which renders the diff page for one module, and the
//! stylesheet for the diff pages.
//!
//! The diff page compares the old and the new poster markdown block by block. A block is
//! a top-level element of the markdown, such as a heading, a paragraph, a list or a code
//! block. The comparison uses the markdown text, and the blocks are rendered with the
//! poster renderer for their revision. This module is separate from `html`, because the
//! comparison does not depend on the conversion of markdown events.

use std::fmt::{self, Write};
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
use similar::{Algorithm, DiffTag};

use crate::diff::{DiffLine, create_line_diff};
use crate::highlighting::{write_escaped_html, write_highlighted_python};
use crate::html::PosterRenderer;
use crate::markdown::markdown_options;

/// The stylesheet for the diff pages, which follows the poster stylesheet.
pub const DIFF_STYLESHEET: &str = include_str!("assets/diff.css");

/// The kind of a markdown block, as far as the comparison treats the kinds differently.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BlockKind {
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
struct MarkdownBlock<'m> {
    /// The markdown text, without the line break at the end.
    text: &'m str,
    /// The kind of the block.
    kind: BlockKind,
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
fn split_markdown_blocks(markdown: &str) -> Vec<MarkdownBlock<'_>> {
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
fn find_heading_attribute(text: &str) -> usize {
    match text.rfind(" {") {
        Some(start) if text.ends_with('}') => start,
        _ => text.len(),
    }
}

/// The text at the start of a paragraph that lists the demonstrations of an entry.
const DEMONSTRATION_LIST_START: &str = "Demonstrated in: ";

/// Returns the text of a block for the comparison, without the demonstration numbers.
///
/// A new or removed demonstration changes the numbers of the demonstrations after it.
/// These numbers are in the demonstration headings and in the link labels of the
/// "Demonstrated in" paragraphs.
fn create_comparison_text(block: &MarkdownBlock<'_>) -> String {
    match block.kind {
        BlockKind::Heading => {
            let level = block.text.len() - block.text.trim_start_matches('#').len();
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
fn split_markdown_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let length = measure_token(rest);
        tokens.push(&rest[..length]);
        rest = &rest[length..];
    }
    tokens
}

/// Writes tokens in an element, such as `del`, with the white space at the two ends
/// outside the element.
fn write_marked_tokens(output: &mut String, tokens: &[&str], element: &str) {
    let is_space = |token: &&str| token.trim().is_empty();
    let start = tokens.iter().position(|token| !is_space(token));
    let end = tokens.iter().rposition(|token| !is_space(token));
    let (Some(start), Some(end)) = (start, end) else {
        output.extend(tokens.iter().copied());
        return;
    };
    output.extend(tokens[..start].iter().copied());
    output.push_str(&format!("<{element}>"));
    output.extend(tokens[start..=end].iter().copied());
    output.push_str(&format!("</{element}>"));
    output.extend(tokens[end + 1..].iter().copied());
}

/// Returns the old and the new text with a `del` element around each run of deleted
/// tokens and an `ins` element around each run of inserted tokens.
fn mark_changed_tokens(old: &str, new: &str) -> (String, String) {
    let old_tokens = split_markdown_tokens(old);
    let new_tokens = split_markdown_tokens(new);
    let mut old_marked = String::new();
    let mut new_marked = String::new();
    for operation in similar::capture_diff_slices(Algorithm::Myers, &old_tokens, &new_tokens) {
        let (tag, old_range, new_range) = operation.as_tag_tuple();
        let old_part = &old_tokens[old_range];
        let new_part = &new_tokens[new_range];
        if tag == DiffTag::Equal {
            old_marked.extend(old_part.iter().copied());
            new_marked.extend(new_part.iter().copied());
        } else {
            write_marked_tokens(&mut old_marked, old_part, "del");
            write_marked_tokens(&mut new_marked, new_part, "ins");
        }
    }
    (old_marked, new_marked)
}

/// Returns the text of a paired old and new block with word highlights, or `None` if the
/// blocks get no word highlights.
///
/// Only paragraphs without emphasis outside code spans, and headings with the same level,
/// get word highlights. The heading marker, the demonstration number and the heading
/// attribute stay outside the highlights.
fn highlight_changed_words(
    old: &MarkdownBlock<'_>,
    new: &MarkdownBlock<'_>,
) -> Option<(String, String)> {
    let paragraph = BlockKind::Paragraph {
        has_emphasis: false,
    };
    if old.kind == paragraph && new.kind == paragraph {
        return Some(mark_changed_tokens(old.text, new.text));
    }
    let level = |text: &str| text.len() - text.trim_start_matches('#').len();
    let are_headings = old.kind == BlockKind::Heading && new.kind == BlockKind::Heading;
    if !are_headings || level(old.text) != level(new.text) {
        return None;
    }
    let (old_prefix, old_content, old_suffix) = split_heading(old.text);
    let (new_prefix, new_content, new_suffix) = split_heading(new.text);
    let (old_marked, new_marked) = mark_changed_tokens(old_content, new_content);
    Some((
        format!("{old_prefix}{old_marked}{old_suffix}"),
        format!("{new_prefix}{new_marked}{new_suffix}"),
    ))
}

/// Splits a heading into the prefix, the content and the attribute.
fn split_heading(text: &str) -> (&str, &str, &str) {
    let start = measure_heading_prefix(text);
    let end = find_heading_attribute(text).max(start);
    (&text[..start], &text[start..end], &text[end..])
}

/// The two revisions for a block run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockSide {
    /// The blocks in the old poster, which are deleted.
    Deleted,
    /// The blocks in the new poster, which are inserted.
    Inserted,
}

/// Writes a run of deleted or inserted blocks, with the sign and the text for a screen
/// reader.
fn write_block_run<W: Write>(
    output: &mut W,
    texts: &[String],
    renderer: &PosterRenderer,
    side: BlockSide,
) -> fmt::Result {
    if texts.is_empty() {
        return Ok(());
    }
    let (class, sign, label) = match side {
        BlockSide::Deleted => ("deleted", '-', "Deleted"),
        BlockSide::Inserted => ("inserted", '+', "Inserted"),
    };
    let start = format!(
        "<div class=\"diff-block {class}\"><span class=\"diff-sign\" aria-hidden=\"true\">{sign}</span>\
         <span class=\"visually-hidden\">{label}: </span>"
    );
    output.write_str(&start)?;
    for text in texts {
        renderer.write_html(output, text)?;
    }
    output.write_str("</div>\n")
}

/// Writes a code block that changed at the same position as a line diff.
fn write_code_line_diff<W: Write>(
    output: &mut W,
    language: &str,
    old: &str,
    new: &str,
) -> fmt::Result {
    output.write_str("<pre class=\"code diff\"><code")?;
    if !language.is_empty() {
        output.write_str(" class=\"language-")?;
        write_escaped_html(output, language)?;
        output.write_char('"')?;
    }
    output.write_char('>')?;
    for line in create_line_diff(old, new) {
        let (class, sign, label, text) = match line {
            DiffLine::Equal(text) => ("unchanged", ' ', "", text),
            DiffLine::Deleted(text) => ("deleted", '-', "Deleted: ", text),
            DiffLine::Inserted(text) => ("inserted", '+', "Inserted: ", text),
        };
        let start = format!(
            "<span class=\"line {class}\"><span class=\"gutter\" aria-hidden=\"true\">{sign}</span>"
        );
        output.write_str(&start)?;
        if !label.is_empty() {
            write!(output, "<span class=\"visually-hidden\">{label}</span>")?;
        }
        if language == "python" {
            write_highlighted_python(output, text)?;
        } else {
            write_escaped_html(output, text)?;
        }
        output.write_str("\n</span>")?;
    }
    output.write_str("</code></pre>\n")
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

/// Writes a run of blocks that the comparison replaced.
///
/// The function pairs the deleted and the inserted blocks at the same position in the
/// run. A pair of similar code blocks is a line diff in place, and the blocks between two such
/// pairs form one run of deleted blocks and one run of inserted blocks. A pair of
/// paragraphs or headings gets word highlights.
fn write_replaced_blocks<W: Write>(
    output: &mut W,
    old: (&[MarkdownBlock<'_>], &PosterRenderer),
    new: (&[MarkdownBlock<'_>], &PosterRenderer),
) -> fmt::Result {
    let (old_blocks, old_renderer) = old;
    let (new_blocks, new_renderer) = new;
    let mut deleted = Vec::new();
    let mut inserted = Vec::new();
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
                write_block_run(output, &deleted, old_renderer, BlockSide::Deleted)?;
                write_block_run(output, &inserted, new_renderer, BlockSide::Inserted)?;
                deleted.clear();
                inserted.clear();
                write_code_line_diff(output, language, old_code, new_code)?;
                continue;
            }
            if let Some((old_text, new_text)) = highlight_changed_words(old_block, new_block) {
                deleted.push(old_text);
                inserted.push(new_text);
                continue;
            }
        }
        if let Some(old_block) = pair.0 {
            deleted.push(old_block.text.to_owned());
        }
        if let Some(new_block) = pair.1 {
            inserted.push(new_block.text.to_owned());
        }
    }
    write_block_run(output, &deleted, old_renderer, BlockSide::Deleted)?;
    write_block_run(output, &inserted, new_renderer, BlockSide::Inserted)
}

/// Writes the diff page content for one module as an HTML fragment.
///
/// `old` and `new` are the poster markdown and its renderer for each revision that
/// contains the module. For an added module, the whole new poster is inserted. For a
/// removed module, the whole old poster is deleted.
pub fn write_poster_diff_html<W: Write>(
    output: &mut W,
    old: Option<(&str, &PosterRenderer)>,
    new: Option<(&str, &PosterRenderer)>,
) -> fmt::Result {
    let empty_renderer = PosterRenderer::without_sources();
    let (old_markdown, old_renderer) = old.unwrap_or(("", &empty_renderer));
    let (new_markdown, new_renderer) = new.unwrap_or(("", &empty_renderer));
    let old_blocks = split_markdown_blocks(old_markdown);
    let new_blocks = split_markdown_blocks(new_markdown);
    let old_texts: Vec<String> = old_blocks.iter().map(create_comparison_text).collect();
    let new_texts: Vec<String> = new_blocks.iter().map(create_comparison_text).collect();
    output.write_str("<article class=\"poster diff\">\n")?;
    for operation in similar::capture_diff_slices(Algorithm::Myers, &old_texts, &new_texts) {
        let (tag, old_range, new_range) = operation.as_tag_tuple();
        if tag == DiffTag::Equal {
            for block in &new_blocks[new_range] {
                new_renderer.write_html(output, block.text)?;
            }
        } else {
            let old_run = (&old_blocks[old_range], old_renderer);
            let new_run = (&new_blocks[new_range], new_renderer);
            write_replaced_blocks(output, old_run, new_run)?;
        }
    }
    output.write_str("</article>\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the diff page content for two poster texts.
    fn render_diff(old: Option<&str>, new: Option<&str>) -> String {
        let renderer = PosterRenderer::without_sources();
        let mut output = String::new();
        write_poster_diff_html(
            &mut output,
            old.map(|markdown| (markdown, &renderer)),
            new.map(|markdown| (markdown, &renderer)),
        )
        .unwrap();
        output
    }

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

    #[test]
    fn marked_tokens_exclude_the_white_space_at_the_ends() {
        let mut output = String::new();
        write_marked_tokens(&mut output, &[" ", "a", " ", "b", " "], "ins");
        assert_eq!(output, " <ins>a b</ins> ");
        output.clear();
        write_marked_tokens(&mut output, &[" "], "ins");
        assert_eq!(output, " ");
    }

    #[test]
    fn changed_paragraphs_have_word_highlights() {
        let output = render_diff(Some("One two three.\n"), Some("One four three.\n"));
        assert!(
            output.contains("<p>One <del>two</del> three.</p>"),
            "{output}"
        );
        assert!(
            output.contains("<p>One <ins>four</ins> three.</p>"),
            "{output}"
        );
        assert!(output.contains("<span class=\"visually-hidden\">Deleted: </span>"));
    }

    #[test]
    fn changed_headings_have_highlights_in_the_content_only() {
        let output = render_diff(
            Some("### 1. Old title {#name}\n"),
            Some("### 2. New title {#name}\n"),
        );
        assert!(output.contains("2. <ins>New</ins> title</h3>"), "{output}");
        assert!(output.contains("1. <del>Old</del> title</h3>"), "{output}");
    }

    #[test]
    fn other_changed_blocks_have_no_word_highlights() {
        let output = render_diff(
            Some("# Title\n\nSome *text*.\n"),
            Some("## Title\n\nSome *word*.\n"),
        );
        assert!(!output.contains("<ins>"), "{output}");
        assert!(output.contains("<h2"), "{output}");
    }

    #[test]
    fn changed_code_blocks_have_line_diffs() {
        let output = render_diff(
            Some("Before.\n\n```python\nx = 1\ny = 2\n```\n\n```\na\n```\n"),
            Some("After.\n\n```python\nx = 1\ny = 3\n```\n\n```\nb\n```\n\nNew.\n"),
        );
        assert!(
            output.contains("<pre class=\"code diff\"><code class=\"language-python\">"),
            "{output}"
        );
        assert!(output.contains("<span class=\"line deleted\"><span class=\"gutter\" aria-hidden=\"true\">-</span><span class=\"visually-hidden\">Deleted: </span>"));
        assert!(output.contains(
            "<span class=\"line unchanged\"><span class=\"gutter\" aria-hidden=\"true\"> </span>"
        ));
        assert!(output.contains("<pre class=\"code diff\"><code><span class=\"line deleted\"><span class=\"gutter\" aria-hidden=\"true\">-</span><span class=\"visually-hidden\">Deleted: </span>a\n</span>"), "{output}");
        assert!(output.contains("<p>New.</p>"), "{output}");
    }

    #[test]
    fn added_and_removed_posters_are_one_block_run() {
        let added = render_diff(None, Some("# Title\n\nText.\n"));
        assert!(
            added.starts_with(
                "<article class=\"poster diff\">\n<div class=\"diff-block inserted\">"
            ),
            "{added}"
        );
        assert_eq!(added.matches("diff-block").count(), 1);
        let removed = render_diff(Some("Text.\n"), None);
        assert!(removed.contains("diff-block deleted"), "{removed}");
        let unchanged = render_diff(Some("Text.\n"), Some("Text.\n"));
        assert_eq!(
            unchanged,
            "<article class=\"poster diff\">\n<p>Text.</p>\n</article>\n"
        );
    }
}
