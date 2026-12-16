//! Contains `write_poster_diff_html`, which renders the diff page for one module, and the
//! stylesheet for the diff pages.
//!
//! The diff page shows the result of `compare_posters`, with each block rendered by the
//! poster renderer for its revision. This module is separate from `html`, because the
//! comparison does not depend on the conversion of markdown events.

use std::fmt::{self, Write};

use crate::highlighting::{NameKinds, write_escaped_html, write_highlighted_code};
use crate::html::PosterRenderer;
use crate::line_diff::{DiffLine, create_line_diff};
use crate::poster_comparison::{
    BlockKind, BlockRun, FoldableBlock, FoldedItem, HEADER_BLOCK_COUNT, MarkdownBlock, TokenRun,
    compare_posters, compare_tokens, fold_unchanged_blocks, measure_heading_level, split_heading,
    split_markdown_blocks,
};

/// The stylesheet for the diff pages, which follows the poster stylesheet.
pub const DIFF_STYLESHEET: &str = include_str!("assets/diff.css");

/// Writes tokens in an element, such as `del`, with the white space at the two ends
/// outside the element.
pub(crate) fn write_marked_tokens(output: &mut String, tokens: &[&str], element: &str) {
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
    let mut old_marked = String::new();
    let mut new_marked = String::new();
    for run in compare_tokens(old, new) {
        match run {
            TokenRun::Equal(tokens) => {
                old_marked.extend(tokens.iter().copied());
                new_marked.extend(tokens.iter().copied());
            }
            TokenRun::Replaced { deleted, inserted } => {
                write_marked_tokens(&mut old_marked, &deleted, "del");
                write_marked_tokens(&mut new_marked, &inserted, "ins");
            }
        }
    }
    (old_marked, new_marked)
}

/// Returns the text of a word diff pair with word highlights.
///
/// The heading marker, the demonstration number and the heading attribute stay outside
/// the highlights.
fn highlight_changed_words(old: &MarkdownBlock<'_>, new: &MarkdownBlock<'_>) -> (String, String) {
    if old.kind != BlockKind::Heading {
        return mark_changed_tokens(old.text, new.text);
    }
    let (old_prefix, old_content, old_suffix) = split_heading(old.text);
    let (new_prefix, new_content, new_suffix) = split_heading(new.text);
    let (old_marked, new_marked) = mark_changed_tokens(old_content, new_content);
    (
        format!("{old_prefix}{old_marked}{old_suffix}"),
        format!("{new_prefix}{new_marked}{new_suffix}"),
    )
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
    names: &NameKinds,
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
        write_highlighted_code(output, language, text, names)?;
        output.write_str("\n</span>")?;
    }
    output.write_str("</code></pre>\n")
}

/// Writes the blocks of a poster comparison, with each replaced run as a run of deleted
/// blocks and a run of inserted blocks.
///
/// A line diff ends the replaced run before it. A word diff pair adds its old block to
/// the deleted run and its new block to the inserted run.
fn write_block_runs<W: Write>(
    output: &mut W,
    runs: &[BlockRun<'_>],
    old_renderer: &PosterRenderer,
    new_renderer: &PosterRenderer,
) -> fmt::Result {
    let mut deleted = Vec::new();
    let mut inserted = Vec::new();
    for run in runs {
        match run {
            BlockRun::Deleted(block) => deleted.push(block.text.to_owned()),
            BlockRun::Inserted(block) => inserted.push(block.text.to_owned()),
            BlockRun::WordDiff { old, new } => {
                let (old_text, new_text) = highlight_changed_words(old, new);
                deleted.push(old_text);
                inserted.push(new_text);
            }
            BlockRun::Unchanged(block) => {
                write_block_run(output, &deleted, old_renderer, BlockSide::Deleted)?;
                write_block_run(output, &inserted, new_renderer, BlockSide::Inserted)?;
                deleted.clear();
                inserted.clear();
                new_renderer.write_html(output, block.text)?;
            }
            BlockRun::CodeLineDiff { language, old, new } => {
                write_block_run(output, &deleted, old_renderer, BlockSide::Deleted)?;
                write_block_run(output, &inserted, new_renderer, BlockSide::Inserted)?;
                deleted.clear();
                inserted.clear();
                write_code_line_diff(output, language, old, new, &new_renderer.names)?;
            }
        }
    }
    write_block_run(output, &deleted, old_renderer, BlockSide::Deleted)?;
    write_block_run(output, &inserted, new_renderer, BlockSide::Inserted)
}

/// Writes the runs of a poster body, with each stretch of unchanged runs that
/// `fold_unchanged_blocks` selects as one `<p class="folded">`.
fn write_folded_runs<W: Write>(
    output: &mut W,
    runs: &[BlockRun<'_>],
    context: usize,
    old_renderer: &PosterRenderer,
    new_renderer: &PosterRenderer,
) -> fmt::Result {
    let foldable_blocks: Vec<FoldableBlock> = runs
        .iter()
        .map(|run| match run {
            BlockRun::Unchanged(block) => FoldableBlock {
                is_changed: false,
                heading_level: (block.kind == BlockKind::Heading)
                    .then(|| measure_heading_level(block.text)),
            },
            _ => FoldableBlock {
                is_changed: true,
                heading_level: None,
            },
        })
        .collect();
    // The runs between two folds are written together, so that the changed runs in
    // them form one replaced run.
    let mut segment_start = 0;
    let mut segment_end = 0;
    for item in fold_unchanged_blocks(&foldable_blocks, context) {
        match item {
            FoldedItem::Block(index) => segment_end = index + 1,
            FoldedItem::Fold(count) => {
                let segment = &runs[segment_start..segment_end];
                write_block_runs(output, segment, old_renderer, new_renderer)?;
                writeln!(output, "<p class=\"folded\">{count} unchanged blocks</p>")?;
                segment_start = segment_end + count;
                segment_end = segment_start;
            }
        }
    }
    let segment = &runs[segment_start..segment_end];
    write_block_runs(output, segment, old_renderer, new_renderer)
}

/// Returns the blocks of a poster as unchanged runs.
fn create_unchanged_runs(markdown: &str) -> Vec<BlockRun<'_>> {
    split_markdown_blocks(markdown)
        .into_iter()
        .map(BlockRun::Unchanged)
        .collect()
}

/// Writes the diff page content for one module as an HTML fragment.
///
/// `old` and `new` are the poster markdown and its renderer for each revision that
/// contains the module, and `moved_from` is the old module path of a moved module. An
/// added or a removed module is the plain poster with a sentence after the header,
/// such as "The module was added.". A moved module has a sentence in the same place.
///
/// With `context` set to a number, the page keeps that many unchanged blocks before
/// and after each changed block, and the other unchanged blocks are folded, as
/// `fold_unchanged_blocks` describes. The pages for added and removed modules are
/// always whole.
pub fn write_poster_diff_html<W: Write>(
    output: &mut W,
    old: Option<(&str, &PosterRenderer)>,
    new: Option<(&str, &PosterRenderer)>,
    moved_from: Option<&str>,
    context: Option<usize>,
) -> fmt::Result {
    let empty_renderer = PosterRenderer::without_sources();
    let (old_markdown, old_renderer) = old.unwrap_or(("", &empty_renderer));
    let (new_markdown, new_renderer) = new.unwrap_or(("", &empty_renderer));
    output.write_str("<article class=\"poster diff\">\n")?;
    // The renderer for the unchanged blocks is the renderer for the poster that is shown.
    let (runs, sentence, unchanged_renderer, context) = match (old, new) {
        (Some(_), Some(_)) => (
            compare_posters(old_markdown, new_markdown),
            moved_from.map(|path| format!("The module was moved from `{path}`.")),
            new_renderer,
            context,
        ),
        (_, Some(_)) => (
            create_unchanged_runs(new_markdown),
            Some("The module was added.".to_owned()),
            new_renderer,
            None,
        ),
        _ => (
            create_unchanged_runs(old_markdown),
            Some("The module was removed.".to_owned()),
            old_renderer,
            None,
        ),
    };
    let (header, body) = runs.split_at(HEADER_BLOCK_COUNT.min(runs.len()));
    write_block_runs(output, header, old_renderer, unchanged_renderer)?;
    if let Some(sentence) = sentence {
        unchanged_renderer.write_html(output, &sentence)?;
    }
    match context {
        Some(context) => {
            write_folded_runs(output, body, context, old_renderer, unchanged_renderer)?;
        }
        None => write_block_runs(output, body, old_renderer, unchanged_renderer)?,
    }
    output.write_str("</article>\n")
}

#[cfg(test)]
mod tests {
    //! Shows how poster diffs are rendered as HTML, with changed words, lines and blocks marked.
    use super::{DIFF_STYLESHEET, write_marked_tokens, write_poster_diff_html};
    use crate::html::PosterRenderer;

    /// The header blocks for a poster in a test, which `compare_posters` does not compare.
    const HEADER: &str = "# `m`\n\n`m`\\\n`m.py`\n\n";

    /// Returns the diff page content for two poster texts.
    fn render_diff(old: Option<&str>, new: Option<&str>) -> String {
        let renderer = PosterRenderer::without_sources();
        let mut output = String::new();
        write_poster_diff_html(
            &mut output,
            old.map(|markdown| (markdown, &renderer)),
            new.map(|markdown| (markdown, &renderer)),
            None,
            None,
        )
        .unwrap();
        output
    }

    /// Marked tokens keep the leading and trailing white space outside the mark element.
    #[test]
    fn marked_tokens_exclude_the_white_space_at_the_ends() {
        let mut output = String::new();
        write_marked_tokens(&mut output, &[" ", "a", " ", "b", " "], "ins");
        assert_eq!(output, " <ins>a b</ins> ");
        output.clear();
        write_marked_tokens(&mut output, &[" "], "ins");
        assert_eq!(output, " ");
    }

    /// Changed words in a paragraph are marked as deleted or inserted.
    #[test]
    fn changed_paragraphs_have_word_highlights() {
        let output = render_diff(
            Some(&format!("{HEADER}One two three.\n")),
            Some(&format!("{HEADER}One four three.\n")),
        );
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

    /// Changed heading words are highlighted in the heading text, not in the section number.
    #[test]
    fn changed_headings_have_highlights_in_the_content_only() {
        let output = render_diff(
            Some(&format!("{HEADER}### 1. Old title {{#name}}\n")),
            Some(&format!("{HEADER}### 2. New title {{#name}}\n")),
        );
        assert!(output.contains("2. <ins>New</ins> title</h3>"), "{output}");
        assert!(output.contains("1. <del>Old</del> title</h3>"), "{output}");
    }

    /// A changed heading level and a changed paragraph with emphasis get no word highlights.
    #[test]
    fn other_changed_blocks_have_no_word_highlights() {
        let output = render_diff(
            Some(&format!("{HEADER}# Title\n\nSome *text*.\n")),
            Some(&format!("{HEADER}## Title\n\nSome *word*.\n")),
        );
        assert!(!output.contains("<ins>"), "{output}");
        assert!(output.contains("<h2"), "{output}");
    }

    /// Changed code blocks show line diffs, with deleted and unchanged lines marked in the gutter.
    #[test]
    fn changed_code_blocks_have_line_diffs() {
        let output = render_diff(
            Some(&format!(
                "{HEADER}Before.\n\n```python\nx = 1\ny = 2\n```\n\n```\na\n```\n"
            )),
            Some(&format!(
                "{HEADER}After.\n\n```python\nx = 1\ny = 3\n```\n\n```\nb\n```\n\nNew.\n"
            )),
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

    /// A changed code block is highlighted with the highlighter for the language of its tag.
    #[test]
    fn changed_code_blocks_are_highlighted_for_their_language() {
        let output = render_diff(
            Some(&format!("{HEADER}Before.\n\n```rust\nlet x = 1;\n```\n")),
            Some(&format!("{HEADER}Before.\n\n```rust\nlet x = 2;\n```\n")),
        );
        assert!(
            output.contains("<code class=\"language-rust\">"),
            "{output}"
        );
        assert!(output.contains("<span class=\"kd\">let</span>"), "{output}");
    }

    /// An added, removed or moved poster gets a sentence that says what happened.
    #[test]
    fn added_removed_and_moved_posters_have_a_sentence() {
        let poster = format!("{HEADER}Text.\n");
        let page = |sentence: &str| {
            format!(
                "<article class=\"poster diff\">\n<h1><code>m</code></h1>\n\
                 <p><code>m</code><br />\n<code>m.py</code></p>\n<p>{sentence}</p>\n\
                 <p>Text.</p>\n</article>\n"
            )
        };
        let added = render_diff(None, Some(&poster));
        assert_eq!(added, page("The module was added."));
        let removed = render_diff(Some(&poster), None);
        assert_eq!(removed, page("The module was removed."));
        let renderer = PosterRenderer::without_sources();
        let mut moved = String::new();
        let input = Some((poster.as_str(), &renderer));
        write_poster_diff_html(&mut moved, input, input, Some("old.m"), None).unwrap();
        assert_eq!(moved, page("The module was moved from <code>old.m</code>."));
        let unchanged = render_diff(Some("Text.\n"), Some("Text.\n"));
        assert_eq!(
            unchanged,
            "<article class=\"poster diff\">\n<p>Text.</p>\n</article>\n"
        );
    }

    /// The stylesheet has a rule for each class of a deleted block and an inserted block.
    #[test]
    fn the_stylesheet_styles_the_classes_in_the_output() {
        let output = render_diff(
            Some(&format!("{HEADER}Old paragraph.\n")),
            Some(&format!("{HEADER}New paragraph.\n")),
        );
        for class in ["deleted", "inserted"] {
            assert!(
                output.contains(&format!("class=\"diff-block {class}\"")),
                "{output}"
            );
            assert!(DIFF_STYLESHEET.contains(&format!(".diff-block.{class} {{")));
        }
    }
}
