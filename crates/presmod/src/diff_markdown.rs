//! Contains `write_diff_markdown`, which writes the changed module posters as markdown,
//! and the summary page for the diff pages.
//!
//! A module page is the poster as `presmod show --print` writes it, with the changes
//! from `compare_posters` marked. Each stretch of changed blocks is a blockquote, in
//! which removed text is in `~~` and added text is in `<ins>`. A changed code block is
//! a code block with the language `diff`. The markup is valid markdown, so the output
//! can be a comment on a pull request. The caller creates the poster markdown, so this
//! module does not load projects.

use std::collections::HashMap;
use std::fmt::{self, Write};

use crate::code_changes::{CodeChange, CodeLocation, DemonstrationState};
use crate::diff::{
    DiffLine, ModuleChange, NewModuleId, ProjectDiff, StorylineMark, ViolationChange,
    ViolationChangeKind, create_line_diff,
};
use crate::git::RevisionRange;
use crate::index::ProjectIndex;
use crate::poster_comparison::{
    BlockKind, BlockRun, MarkdownBlock, TokenRun, compare_posters, compare_tokens,
    measure_heading_level, split_heading, split_markdown_blocks,
};

/// The inputs for the markdown output of a `ProjectDiff`.
pub struct DiffDocument<'d> {
    /// The revisions as the user typed them.
    pub range: &'d RevisionRange,
    /// The commit ID for the old revision.
    pub old_commit: &'d str,
    /// The commit ID for the new revision, or `None` for the working tree.
    pub new_commit: Option<&'d str>,
    /// The index for the old revision.
    pub old: &'d ProjectIndex,
    /// The index for the new revision.
    pub new: &'d ProjectIndex,
    /// The poster changes.
    pub diff: &'d ProjectDiff,
    /// The poster markdown for each added module.
    pub added_posters: &'d HashMap<NewModuleId, String>,
}

/// Writes a list of phrases, with commas and "and" before the last phrase.
fn write_phrase_list<W: Write>(output: &mut W, phrases: &[String]) -> fmt::Result {
    for (position, phrase) in phrases.iter().enumerate() {
        if position > 0 {
            let separator = if position + 1 == phrases.len() {
                " and "
            } else {
                ", "
            };
            output.write_str(separator)?;
        }
        output.write_str(phrase)?;
    }
    Ok(())
}

/// Returns a count with the noun in the singular or the plural form.
fn format_count(count: usize, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

/// Writes the summary line, which counts the module, storyline and rule violation
/// changes.
fn write_summary<W: Write>(output: &mut W, document: &DiffDocument<'_>) -> fmt::Result {
    let mut counts = [0; 4];
    for change in &document.diff.modules {
        let position = match change {
            ModuleChange::Matched { old, new, .. }
                if document.old.module_path(old.0) == document.new.module_path(new.0) =>
            {
                0
            }
            ModuleChange::Matched { .. } => 1,
            ModuleChange::Added { .. } => 2,
            ModuleChange::Removed { .. } => 3,
        };
        counts[position] += 1;
    }
    let verbs = ["changed", "moved", "added", "removed"];
    let mut phrases: Vec<String> = counts
        .iter()
        .zip(verbs)
        .filter(|(count, _)| **count > 0)
        .map(|(count, verb)| format!("{} {verb}", format_count(*count, "module", "modules")))
        .collect();
    let storyline_count = document.diff.storylines.len();
    if storyline_count > 0 {
        let storylines = format_count(storyline_count, "storyline", "storylines");
        phrases.push(format!("{storylines} changed"));
    }
    if phrases.is_empty() {
        output.write_str("No poster changed.")?;
    } else {
        write_phrase_list(output, &phrases)?;
        output.write_char('.')?;
    }
    let violations = &document.diff.violations;
    let introduced = violations
        .iter()
        .filter(|violation| violation.kind == ViolationChangeKind::Introduced)
        .count();
    let resolved = violations.len() - introduced;
    let mut phrases = Vec::new();
    if introduced > 0 {
        let count = format_count(introduced, "rule violation", "rule violations");
        phrases.push(format!("{count} introduced"));
    }
    if resolved > 0 && introduced > 0 {
        phrases.push(format!("{resolved} resolved"));
    } else if resolved > 0 {
        let count = format_count(resolved, "rule violation", "rule violations");
        phrases.push(format!("{count} resolved"));
    }
    if !phrases.is_empty() {
        output.write_char(' ')?;
        write_phrase_list(output, &phrases)?;
        output.write_char('.')?;
    }
    if document.diff.lint_changed {
        let note = "The `[tool.presmod.lint]` table changed. Both revisions are checked with \
                    the new table.";
        write!(output, " {note}")?;
    }
    output.write_str("\n\n")
}

/// Writes the fence for a code block that does not occur in `texts`.
fn create_fence(texts: &[&str]) -> String {
    let longest_run = texts
        .iter()
        .flat_map(|text| text.split(|character| character != '`'))
        .map(str::len)
        .max()
        .unwrap_or(0);
    "`".repeat(longest_run.max(2) + 1)
}

/// The number of unchanged demonstrations in a code change row above which the row
/// shows only their count.
const UNCHANGED_DEMONSTRATION_LIMIT: usize = 3;

/// Writes the demonstrations cell for a code change.
fn write_related_demonstrations<W: Write>(output: &mut W, change: &CodeChange) -> fmt::Result {
    if change.demonstrations.is_empty() {
        return output.write_str("none");
    }
    if !change.is_on_poster() {
        output.write_str("Not on the poster: ")?;
    }
    let unchanged_count = change
        .demonstrations
        .iter()
        .filter(|demonstration| demonstration.state == DemonstrationState::Unchanged)
        .count();
    let shows_count = unchanged_count > UNCHANGED_DEMONSTRATION_LIMIT;
    let mut items: Vec<String> = change
        .demonstrations
        .iter()
        .filter(|demonstration| {
            !shows_count || demonstration.state != DemonstrationState::Unchanged
        })
        .map(|demonstration| {
            let state = match demonstration.state {
                DemonstrationState::Unchanged => "unchanged",
                DemonstrationState::Changed => "changed",
                DemonstrationState::Added => "added",
            };
            format!("{} ({state})", demonstration.number)
        })
        .collect();
    if shows_count {
        items.push(format!("{unchanged_count} unchanged"));
    }
    output.write_str(&items.join(", "))
}

/// Writes the table with the code changes in a source module, if it has any.
fn write_code_changes<W: Write>(output: &mut W, changes: &[CodeChange]) -> fmt::Result {
    if changes.is_empty() {
        return Ok(());
    }
    output.write_str("### Code changes\n\n")?;
    output.write_str("| Location | Lines | Demonstrations |\n| --- | --- | --- |\n")?;
    for change in changes {
        match &change.location {
            CodeLocation::Definition { name } => write!(output, "| `{name}` ")?,
            CodeLocation::ModuleLevel => output.write_str("| Module level ")?,
        }
        let lines = format!("+{} -{}", change.inserted_lines, change.deleted_lines);
        write!(output, "| {lines} | ")?;
        write_related_demonstrations(output, change)?;
        output.write_str(" |\n")?;
    }
    output.write_char('\n')
}

/// Writes the table with the introduced and resolved rule violations, if there are any.
fn write_violation_changes<W: Write>(
    output: &mut W,
    violations: &[ViolationChange],
) -> fmt::Result {
    if violations.is_empty() {
        return Ok(());
    }
    output.write_str("## Rule violations\n\n")?;
    output.write_str("| Change | Code | Severity | Module | Subject |\n")?;
    output.write_str("| --- | --- | --- | --- | --- |\n")?;
    for violation in violations {
        let change = match violation.kind {
            ViolationChangeKind::Introduced => "Introduced",
            ViolationChangeKind::Resolved => "Resolved",
        };
        let code = violation.rule.code();
        let severity = violation.severity.name();
        let module = &violation.module;
        write!(output, "| {change} | `{code}` | {severity} | `{module}` | ")?;
        match &violation.subject {
            Some(subject) => write!(output, "`{}`", subject.replace('|', "\\|"))?,
            None => output.write_str("none")?,
        }
        output.write_str(" |\n")?;
    }
    output.write_char('\n')
}

/// Writes the title, the summary line and the storyline changes.
fn write_diff_start<W: Write>(output: &mut W, document: &DiffDocument<'_>) -> fmt::Result {
    let range = document.range;
    if range.ends_in_working_tree() {
        writeln!(output, "# Poster changes since `{range}`\n")?;
    } else {
        writeln!(output, "# Poster changes for `{range}`\n")?;
    }
    write_summary(output, document)?;
    for storyline in &document.diff.storylines {
        let package = document.new.module_path(storyline.package.0);
        writeln!(output, "## Storyline of `{package}`\n")?;
        for (position, entry) in storyline.entries.iter().enumerate() {
            let name = document.new.module_name(entry.module.0);
            write!(output, "{}. `{name}`", position + 1)?;
            match entry.mark {
                StorylineMark::Unchanged => {}
                StorylineMark::Added => output.write_str(" (added)")?,
                StorylineMark::Moved => output.write_str(" (moved)")?,
            }
            output.write_char('\n')?;
        }
        output.write_char('\n')?;
        for module in &storyline.removed {
            let name = document.old.module_name(module.0);
            writeln!(output, "- `{name}` (removed)")?;
        }
        if !storyline.removed.is_empty() {
            output.write_char('\n')?;
        }
    }
    Ok(())
}

/// Writes the markdown for the summary page of the diff pages.
///
/// The summary page lists each changed module with a link to its diff page and with its
/// code changes, in place of the poster changes. `document.added_posters` is not used.
pub fn write_diff_summary_markdown<W: Write>(
    output: &mut W,
    document: &DiffDocument<'_>,
) -> fmt::Result {
    write_diff_start(output, document)?;
    for change in &document.diff.modules {
        let (index, module, sentence, code) = match change {
            ModuleChange::Added { new } => (document.new, new.0, "The module was added.", None),
            ModuleChange::Removed { old, .. } => {
                (document.old, old.0, "The module was removed.", None)
            }
            ModuleChange::Matched { old, new, code, .. } => {
                let is_moved = document.old.module_path(old.0) != document.new.module_path(new.0);
                let sentence = if is_moved {
                    "The module was moved."
                } else {
                    "The module was changed."
                };
                (document.new, new.0, sentence, Some(code))
            }
        };
        let name = index.module_name(module);
        let path = index.module_path(module);
        let heading = format!("## [`{name}`]({path}.md)\n\n`{path}`\n\n{sentence}\n");
        writeln!(output, "{heading}")?;
        write_code_changes(output, code.map_or(&[], Vec::as_slice))?;
    }
    write_violation_changes(output, &document.diff.violations)
}

/// The posters for one module page, with the poster markdown of each revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModulePosters {
    /// A module that only the new revision has.
    Added {
        /// The poster markdown in the new revision.
        new: String,
    },
    /// A module that only the old revision has.
    Removed {
        /// The poster markdown in the old revision.
        old: String,
    },
    /// A module in both revisions.
    Matched {
        /// The poster markdown in the old revision.
        old: String,
        /// The poster markdown in the new revision.
        new: String,
        /// The module path in the old revision, if it differs from the new module path.
        moved_from: Option<String>,
    },
}

/// A top-level block on a module page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageBlock {
    /// The markdown text, without the line break at the end.
    pub text: String,
    /// Whether the block is a blockquote with changed blocks.
    pub is_changed: bool,
}

/// The side of a change for a block that is only in one poster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChangeSide {
    /// The block is only in the old poster.
    Deleted,
    /// The block is only in the new poster.
    Inserted,
}

impl ChangeSide {
    /// Returns the line prefix in a `diff` code block.
    fn line_prefix(self) -> char {
        match self {
            ChangeSide::Deleted => '-',
            ChangeSide::Inserted => '+',
        }
    }

    /// Returns `text` with the markup for the side: `~~` for deleted text and `<ins>`
    /// for inserted text. Text with only white space stays as it is.
    fn mark(self, text: &str) -> String {
        if text.trim().is_empty() {
            return text.to_owned();
        }
        match self {
            ChangeSide::Deleted => format!("~~{text}~~"),
            ChangeSide::Inserted => format!("<ins>{text}</ins>"),
        }
    }
}

/// Returns the lines of a code block with the language `diff` around `lines`.
fn create_diff_block(lines: &[String]) -> String {
    let texts: Vec<&str> = lines.iter().map(String::as_str).collect();
    let fence = create_fence(&texts);
    format!("{fence}diff\n{}\n{fence}", lines.join("\n"))
}

/// Splits a heading into the heading marker with its space, the title and the attribute.
///
/// The title contains the demonstration number, so the markup of a changed heading
/// contains the number. The attribute is the text from the space before `{`.
fn split_heading_title(text: &str) -> (&str, &str, &str) {
    let level = measure_heading_level(text);
    let title_start = level + text[level..].len() - text[level..].trim_start().len();
    let (_, _, attribute) = split_heading(text);
    let title_end = (text.len() - attribute.len()).max(title_start);
    (
        &text[..title_start],
        &text[title_start..title_end],
        &text[title_end..],
    )
}

/// Returns the length of the list item marker at the start of `line`, with the white
/// space around it, or `None` if the line does not start a list item.
fn measure_list_marker(line: &str) -> Option<usize> {
    let content = line.trim_start();
    let indent = line.len() - content.len();
    let digits = content.len()
        - content
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    let marker = match content[digits..].chars().next() {
        Some('.') if digits > 0 => digits + 1,
        Some('-' | '*' | '+') if digits == 0 => 1,
        _ => return None,
    };
    let rest = &content[marker..];
    let spaces = rest.len() - rest.trim_start().len();
    (spaces > 0).then_some(indent + marker + spaces)
}

/// Returns whether a table row is the separator row below the table header.
fn is_table_separator(line: &str) -> bool {
    line.chars().all(|c| matches!(c, '|' | ':' | '-' | ' '))
}

/// Returns a line of a list, a table or a block quote with the markup on its content.
///
/// A list item gets the markup after its marker and a table cell on its content. A
/// line in a block quote gets the markup after `>`, except for the line of a note such
/// as `> [!NOTE]`. The separator row of a table and other lines stay as they are.
fn mark_line(line: &str, side: ChangeSide) -> String {
    if let Some(marker) = measure_list_marker(line) {
        return format!("{}{}", &line[..marker], side.mark(&line[marker..]));
    }
    if line.starts_with('|') && !is_table_separator(line) {
        let cells: Vec<String> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(|cell| side.mark(cell.trim()))
            .collect();
        return format!("| {} |", cells.join(" | "));
    }
    if line.starts_with('>') && !line.contains("[!") {
        return format!("> {}", side.mark(line.trim_start_matches(['>', ' '])));
    }
    line.to_owned()
}

/// Returns whether a paragraph is display math, which cannot contain markup.
fn is_display_math(text: &str) -> bool {
    text.trim_start().starts_with("$$")
}

/// Returns a block that is only in one poster, with the markup for the side.
///
/// A code block cannot contain markup, so it becomes a `diff` code block in which each
/// line is deleted or inserted.
fn mark_block(block: &MarkdownBlock<'_>, side: ChangeSide) -> String {
    match &block.kind {
        BlockKind::CodeBlock { code, .. } => {
            let prefix = side.line_prefix();
            let lines: Vec<String> = code.lines().map(|line| format!("{prefix}{line}")).collect();
            create_diff_block(&lines)
        }
        BlockKind::Heading => {
            let (marker, title, attribute) = split_heading_title(block.text);
            format!("{marker}{}{attribute}", side.mark(title))
        }
        BlockKind::Paragraph { .. } if is_display_math(block.text) => block.text.to_owned(),
        BlockKind::Paragraph { .. } => side.mark(&join_lines(block.text)),
        BlockKind::Other => {
            let lines: Vec<String> = block
                .text
                .lines()
                .map(|line| mark_line(line, side))
                .collect();
            lines.join("\n")
        }
    }
}

/// Returns a paragraph on one line, with each run of white space as one space.
fn join_lines(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns the new text with the deleted tokens in `~~` and the inserted tokens in
/// `<ins>`, as `compare_tokens` compares them.
///
/// A replaced stretch is the deleted text followed by the inserted text. White space at
/// the edges of a stretch stays outside the markup.
fn mark_changed_tokens(old: &str, new: &str) -> String {
    let mut text = String::new();
    for run in compare_tokens(old, new) {
        let (deleted, inserted) = match run {
            TokenRun::Equal(tokens) => {
                text.push_str(&tokens.concat());
                continue;
            }
            TokenRun::Replaced { deleted, inserted } => (deleted, inserted),
        };
        let edge_tokens = if deleted.is_empty() {
            &inserted
        } else {
            &deleted
        };
        let is_space = |token: Option<&&str>| token.is_some_and(|token| token.trim().is_empty());
        let marks: Vec<String> = [
            (ChangeSide::Deleted, deleted.concat()),
            (ChangeSide::Inserted, inserted.concat()),
        ]
        .into_iter()
        .filter(|(_, tokens)| !tokens.trim().is_empty())
        .map(|(side, tokens)| side.mark(tokens.trim()))
        .collect();
        if marks.is_empty() {
            // A change in white space alone has no text to mark.
            text.push_str(&inserted.concat());
            continue;
        }
        if is_space(edge_tokens.first()) {
            text.push(' ');
        }
        text.push_str(&marks.join(" "));
        if is_space(edge_tokens.last()) {
            text.push(' ');
        }
    }
    text
}

/// Returns a heading or paragraph pair as the new block with the changed tokens marked.
///
/// A heading shows the new demonstration number without markup, because the comparison
/// ignores the numbers.
fn mark_word_diff(old: &MarkdownBlock<'_>, new: &MarkdownBlock<'_>) -> String {
    if new.kind == BlockKind::Heading {
        let (_, old_title, _) = split_heading(old.text);
        let (marker, new_title, attribute) = split_heading(new.text);
        return format!(
            "{marker}{}{attribute}",
            mark_changed_tokens(old_title, new_title)
        );
    }
    mark_changed_tokens(&join_lines(old.text), &join_lines(new.text))
}

/// Returns a `diff` code block for two similar code blocks, with each unchanged line as
/// context.
fn create_code_line_diff(old: &str, new: &str) -> String {
    let lines: Vec<String> = create_line_diff(old, new)
        .into_iter()
        .map(|line| match line {
            DiffLine::Equal(text) => format!(" {text}"),
            DiffLine::Deleted(text) => format!("-{text}"),
            DiffLine::Inserted(text) => format!("+{text}"),
        })
        .collect();
    create_diff_block(&lines)
}

/// Returns `text` as a blockquote, with `>` alone on an empty line.
fn quote_text(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            if line.is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    lines.join("\n")
}

/// The changed blocks in a blockquote that is not complete yet.
///
/// A `CodeLineDiff` stays in its place. Between two of them, the deleted blocks come
/// first, followed by the inserted blocks and the word diffs in their order.
#[derive(Default)]
struct ChangedBlocks {
    /// The blocks up to the last `CodeLineDiff`.
    blocks: Vec<String>,
    /// The deleted blocks after the last `CodeLineDiff`.
    deleted: Vec<String>,
    /// The inserted blocks and word diffs after the last `CodeLineDiff`.
    inserted: Vec<String>,
}

impl ChangedBlocks {
    /// Adds the deleted and the inserted blocks to the blocks in their order.
    fn append_pending_blocks(&mut self) {
        self.blocks.append(&mut self.deleted);
        self.blocks.append(&mut self.inserted);
    }

    /// Adds a changed run.
    ///
    /// A word diff with display math becomes a deleted and an inserted block, because
    /// markup breaks display math.
    fn push_run(&mut self, run: &BlockRun<'_>) {
        match run {
            BlockRun::CodeLineDiff { old, new, .. } => {
                self.append_pending_blocks();
                self.blocks.push(create_code_line_diff(old, new));
            }
            BlockRun::WordDiff { old, new }
                if is_display_math(old.text) || is_display_math(new.text) =>
            {
                self.deleted.push(old.text.to_owned());
                self.inserted.push(new.text.to_owned());
            }
            BlockRun::WordDiff { old, new } => self.inserted.push(mark_word_diff(old, new)),
            BlockRun::Deleted(block) => {
                self.deleted.push(mark_block(block, ChangeSide::Deleted));
            }
            // `create_page_blocks` never adds an `Unchanged` run.
            BlockRun::Inserted(block) | BlockRun::Unchanged(block) => {
                self.inserted.push(mark_block(block, ChangeSide::Inserted));
            }
        }
    }

    /// Returns the blockquote with all blocks, or `None` if there are no blocks, and
    /// removes the blocks.
    fn take_quote(&mut self) -> Option<PageBlock> {
        self.append_pending_blocks();
        if self.blocks.is_empty() {
            return None;
        }
        let text = quote_text(&self.blocks.join("\n\n"));
        self.blocks.clear();
        Some(PageBlock {
            text,
            is_changed: true,
        })
    }
}

/// The number of blocks at the start of a poster that form its header: the title and
/// the paragraph with the module path and the file path.
const HEADER_BLOCK_COUNT: usize = 2;

/// Returns the blocks of a poster that is only in one revision, with `sentence` after
/// the header.
fn create_whole_poster_blocks(markdown: &str, sentence: &str) -> Vec<PageBlock> {
    let mut blocks: Vec<PageBlock> = split_markdown_blocks(markdown)
        .into_iter()
        .map(|block| PageBlock {
            text: block.text.to_owned(),
            is_changed: false,
        })
        .collect();
    let sentence = PageBlock {
        text: sentence.to_owned(),
        is_changed: false,
    };
    blocks.insert(HEADER_BLOCK_COUNT.min(blocks.len()), sentence);
    blocks
}

/// Returns the blocks of the module page for `posters`.
///
/// An unchanged block is the poster markdown. Each stretch of changed runs from
/// `compare_posters` is one blockquote, as `quote_changed_runs` describes. A page for
/// an added, a removed or a moved module has a sentence after the header.
pub fn create_page_blocks(posters: &ModulePosters) -> Vec<PageBlock> {
    let (old, new, moved_from) = match posters {
        ModulePosters::Added { new } => {
            return create_whole_poster_blocks(new, "The module was added.");
        }
        ModulePosters::Removed { old } => {
            return create_whole_poster_blocks(old, "The module was removed.");
        }
        ModulePosters::Matched {
            old,
            new,
            moved_from,
        } => (old, new, moved_from),
    };
    let mut blocks = Vec::new();
    let mut changed_blocks = ChangedBlocks::default();
    for run in compare_posters(old, new) {
        let BlockRun::Unchanged(block) = run else {
            changed_blocks.push_run(&run);
            continue;
        };
        blocks.extend(changed_blocks.take_quote());
        blocks.push(PageBlock {
            text: block.text.to_owned(),
            is_changed: false,
        });
    }
    blocks.extend(changed_blocks.take_quote());
    if let Some(old_path) = moved_from {
        let sentence = PageBlock {
            text: format!("The module was moved from `{old_path}`."),
            is_changed: false,
        };
        blocks.insert(HEADER_BLOCK_COUNT.min(blocks.len()), sentence);
    }
    blocks
}

/// Writes the module page for `posters`, with a blank line between the blocks.
pub fn write_module_page<W: Write>(output: &mut W, posters: &ModulePosters) -> fmt::Result {
    for block in create_page_blocks(posters) {
        writeln!(output, "{}\n", block.text)?;
    }
    Ok(())
}

/// Writes the poster changes for `range`: a line with the range, followed by the page
/// of each module in `pages`.
pub fn write_diff_markdown<W: Write>(
    output: &mut W,
    range: &RevisionRange,
    pages: &[ModulePosters],
) -> fmt::Result {
    if range.ends_in_working_tree() {
        writeln!(output, "Poster changes since `{range}`.\n")?;
    } else {
        writeln!(output, "Poster changes for `{range}`.\n")?;
    }
    if pages.is_empty() {
        output.write_str("No poster changed.\n")?;
    }
    for posters in pages {
        write_module_page(output, posters)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_changes::RelatedDemonstration;
    use crate::testing::assert_write_errors_are_returned;

    /// The header blocks that each test poster starts with.
    const HEADER: &str = "# `tokens`\n\n`demo.tokens`\\\n`src/demo/tokens.py`\n\n";

    /// Returns the page blocks after the header for two poster bodies.
    fn create_body_blocks(old: &str, new: &str) -> Vec<PageBlock> {
        let posters = ModulePosters::Matched {
            old: format!("{HEADER}{old}"),
            new: format!("{HEADER}{new}"),
            moved_from: None,
        };
        create_page_blocks(&posters).split_off(HEADER_BLOCK_COUNT)
    }

    /// Returns the text of the only changed block for two poster bodies.
    fn create_quote(old: &str, new: &str) -> String {
        let blocks = create_body_blocks(old, new);
        let changed: Vec<&PageBlock> = blocks.iter().filter(|block| block.is_changed).collect();
        assert_eq!(changed.len(), 1, "{blocks:?}");
        changed[0].text.clone()
    }

    #[test]
    fn deleted_and_inserted_blocks_get_markup() {
        let quote = create_quote(
            "Kept.\n\n### 1.2. Old {#old}\n\n- one\n- two\n\n| a | b |\n| --- | --- |\n| c | |",
            "Kept.\n\n```python\nx = 1\n```",
        );
        let expected = "> ### ~~1.2. Old~~ {#old}\n>\n> - ~~one~~\n> - ~~two~~\n>\n\
                        > | ~~a~~ | ~~b~~ |\n> | --- | --- |\n> | ~~c~~ |  |\n>\n\
                        > ```diff\n> +x = 1\n> ```";
        assert_eq!(quote, expected);
    }

    #[test]
    fn a_note_keeps_its_first_line() {
        let quote = create_quote(
            "Kept.",
            "Kept.\n\n> [!NOTE]\n> **PM002** No `__all__`.\n\n1. first\n2.\n\nnot a list",
        );
        let expected = "> > [!NOTE]\n> > <ins>**PM002** No `__all__`.</ins>\n>\n\
                        > 1. <ins>first</ins>\n> 2.\n>\n> <ins>not a list</ins>";
        assert_eq!(quote, expected);
    }

    #[test]
    fn a_paragraph_is_joined_and_marked_whole() {
        let quote = create_quote("Kept.\n\n- item", "Kept.\n\nTwo\nlines.");
        assert_eq!(quote, "> - ~~item~~\n>\n> <ins>Two lines.</ins>");
    }

    #[test]
    fn display_math_has_no_markup() {
        let quote = create_quote("Kept.\n\n$$\na\n$$", "Kept.\n\n$$\nb\n$$");
        assert_eq!(quote, "> $$\n> a\n> $$\n>\n> $$\n> b\n> $$");
        let quote = create_quote("Kept.", "Kept.\n\n$$ x $$");
        assert_eq!(quote, "> $$ x $$");
    }

    #[test]
    fn similar_blocks_mark_the_changed_tokens() {
        let quote = create_quote(
            "Kept.\n\n### 1. Old title {#a}\n\nUse `f` and [g](#g) here.",
            "Kept.\n\n### 2. New title {#a}\n\nUse `h` and [g](#g) there now.",
        );
        let expected = "> ### 2. ~~Old~~ <ins>New</ins> title {#a}\n>\n\
                        > Use ~~`f`~~ <ins>`h`</ins> and [g](#g) ~~here~~ <ins>there now</ins>.";
        assert_eq!(quote, expected);
    }

    #[test]
    fn white_space_changes_have_no_markup() {
        assert_eq!(mark_changed_tokens("a  b", "a b"), "a b");
        assert_eq!(mark_changed_tokens("a b c", "a c"), "a ~~b~~ c");
        assert_eq!(mark_changed_tokens("a", "a b"), "a <ins>b</ins>");
    }

    #[test]
    fn similar_code_blocks_are_a_line_diff_in_place() {
        let quote = create_quote(
            "Kept.\n\nOld text.\n\n```python\nx = 1\ny = 2\n```\n\n- gone",
            "Kept.\n\n- new\n\n```python\nx = 1\ny = 3\n```\n\nAdded text.",
        );
        let expected = "> ~~Old text.~~\n>\n> - <ins>new</ins>\n>\n\
                        > ```diff\n>  x = 1\n> -y = 2\n> +y = 3\n> ```\n>\n\
                        > - ~~gone~~\n>\n> <ins>Added text.</ins>";
        assert_eq!(quote, expected);
    }

    #[test]
    fn a_fence_is_longer_than_each_backtick_run() {
        let quote = create_quote("Kept.", "Kept.\n\n````python\nx = \"```\"\n````");
        assert_eq!(quote, "> ````diff\n> +x = \"```\"\n> ````");
    }

    #[test]
    fn unchanged_blocks_end_a_quote() {
        let blocks = create_body_blocks("A.\n\nB.\n\nC.", "A.\n\nX.\n\nC.\n\nD.");
        let texts: Vec<(&str, bool)> = blocks
            .iter()
            .map(|block| (block.text.as_str(), block.is_changed))
            .collect();
        let expected = [
            ("A.", false),
            ("> ~~B~~ <ins>X</ins>.", true),
            ("C.", false),
            ("> <ins>D.</ins>", true),
        ];
        assert_eq!(texts, expected);
    }

    #[test]
    fn the_page_states_an_added_removed_or_moved_module() {
        let poster = format!("{HEADER}Text.\n");
        let pages = [
            ModulePosters::Added {
                new: poster.clone(),
            },
            ModulePosters::Removed {
                old: poster.clone(),
            },
            ModulePosters::Matched {
                old: poster.clone(),
                new: poster.clone(),
                moved_from: Some("demo.old".to_owned()),
            },
        ];
        let sentences = [
            "The module was added.",
            "The module was removed.",
            "The module was moved from `demo.old`.",
        ];
        for (posters, sentence) in pages.iter().zip(sentences) {
            let mut page = String::new();
            write_module_page(&mut page, posters).unwrap();
            assert_eq!(page, format!("{HEADER}{sentence}\n\nText.\n\n"));
        }
    }

    #[test]
    fn write_errors_are_returned() {
        let range = RevisionRange::parse(Some("HEAD..HEAD"));
        let pages = [ModulePosters::Added {
            new: format!("{HEADER}Text.\n"),
        }];
        assert_write_errors_are_returned(|output| write_diff_markdown(output, &range, &pages));
        let range = RevisionRange::parse(None);
        let mut markdown = String::new();
        write_diff_markdown(&mut markdown, &range, &[]).unwrap();
        assert_eq!(
            markdown,
            "Poster changes since `HEAD`.\n\nNo poster changed.\n"
        );
    }

    /// Returns the demonstrations cell for demonstrations with the given states.
    fn write_cell(states: &[DemonstrationState]) -> String {
        let change = CodeChange {
            location: CodeLocation::ModuleLevel,
            inserted_lines: 1,
            deleted_lines: 0,
            demonstrations: states
                .iter()
                .enumerate()
                .map(|(index, state)| RelatedDemonstration {
                    number: format!("1.{}", index + 1),
                    state: *state,
                })
                .collect(),
        };
        let mut cell = String::new();
        write_related_demonstrations(&mut cell, &change).unwrap();
        cell
    }

    #[test]
    fn many_unchanged_demonstrations_appear_as_a_count() {
        use DemonstrationState::{Added, Unchanged};
        assert_eq!(write_cell(&[]), "none");
        assert_eq!(
            write_cell(&[Unchanged, Unchanged]),
            "Not on the poster: 1.1 (unchanged), 1.2 (unchanged)"
        );
        assert_eq!(
            write_cell(&[Unchanged, Added, Unchanged, Unchanged, Unchanged]),
            "1.2 (added), 4 unchanged"
        );
    }
}
