//! Contains `write_diff_markdown`, which writes a `ProjectDiff` as markdown for CI and
//! for a comment on a pull request.
//!
//! The output uses the poster markdown format. Each line diff is a code block with the
//! language `diff`. An added module shows its full poster, which the caller renders
//! with the poster renderer, so this module does not create posters.

use std::collections::HashMap;
use std::fmt::{self, Write};

use crate::code_changes::{CodeChange, CodeLocation, DemonstrationState};
use crate::diff::{
    Change, ChapterContent, ChapterIdentity, DeclarationKind, DemonstrationChange,
    DemonstrationContent, DiffLine, EntryContent, ModuleChange, NewModuleId, OrderChange,
    PosterDiff, ProjectDiff, StorylineMark, ViolationChange, ViolationChangeKind, create_line_diff,
};
use crate::git::RevisionRange;
use crate::index::{ModuleId, ProjectIndex};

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

/// The number of unchanged lines that a line diff shows before and after a change.
const CONTEXT_LINES: usize = 3;

/// Writes the line diff for two texts as a code block with the language `diff`.
///
/// The block shows each change with up to `CONTEXT_LINES` unchanged lines around it,
/// as `git diff` does. A line `@@` replaces the unchanged lines between two changes
/// and before the first change.
fn write_line_diff<W: Write>(output: &mut W, old: &str, new: &str) -> fmt::Result {
    let fence = create_fence(&[old, new]);
    writeln!(output, "{fence}diff")?;
    let lines = create_line_diff(old, new);
    let changes: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !matches!(line, DiffLine::Equal(_)))
        .map(|(position, _)| position)
        .collect();
    let mut next_position = 0;
    for (position, line) in lines.iter().enumerate() {
        let is_near_change = changes
            .iter()
            .any(|change| change.abs_diff(position) <= CONTEXT_LINES);
        if !is_near_change {
            continue;
        }
        if position > next_position {
            output.write_str("@@\n")?;
        }
        next_position = position + 1;
        match line {
            DiffLine::Equal(text) => writeln!(output, " {text}")?,
            DiffLine::Deleted(text) => writeln!(output, "-{text}")?,
            DiffLine::Inserted(text) => writeln!(output, "+{text}")?,
        }
    }
    writeln!(output, "{fence}\n")
}

/// Writes the header for a module section.
fn write_module_header<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    module: ModuleId,
) -> fmt::Result {
    write!(
        output,
        "## `{}`\n\n`{}`\\\n`{}`\n\n",
        index.module_name(module),
        index.module_path(module),
        index.module_file(module)
    )
}

/// Writes the poster markdown without its header, with each heading one level lower.
///
/// The header is the module name and the two paths, which the module section already
/// shows. Lines in a fenced code block are not headings.
fn write_lowered_poster<W: Write>(output: &mut W, markdown: &str) -> fmt::Result {
    let body = markdown.splitn(3, "\n\n").nth(2).unwrap_or("");
    let mut open_fence: Option<&str> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        let fence_length = trimmed.len() - trimmed.trim_start_matches(['`', '~']).len();
        let fence = &trimmed[..fence_length];
        match open_fence {
            Some(open) if fence.starts_with(open) && trimmed[fence_length..].trim().is_empty() => {
                open_fence = None;
            }
            Some(_) => {}
            None if fence_length >= 3 => open_fence = Some(fence),
            None if line.starts_with('#') => output.write_char('#')?,
            None => {}
        }
        writeln!(output, "{line}")?;
    }
    output.write_char('\n')
}

/// Writes the changes for the public interface.
fn write_entry_changes<W: Write>(output: &mut W, poster: &PosterDiff) -> fmt::Result {
    let has_changes = poster.entry_order != OrderChange::Unchanged
        || !poster.entries.iter().all(Change::is_unchanged);
    if !has_changes {
        return Ok(());
    }
    output.write_str("### Public interface\n\n")?;
    for change in &poster.entries {
        let name = &change.latest().name;
        match change {
            Change::Unchanged(_) => {}
            Change::Added(_) => writeln!(output, "`{name}`: added.\n")?,
            Change::Removed(_) => writeln!(output, "`{name}`: removed.\n")?,
            Change::Changed { old, new } => write_entry_change(output, old, new)?,
        }
    }
    if let OrderChange::Changed(order) = &poster.entry_order {
        let names: Vec<String> = order.iter().map(|name| format!("`{name}`")).collect();
        output.write_str("The order in `__all__` changed. The new order is ")?;
        write_phrase_list(output, &names)?;
        output.write_str(".\n\n")?;
    }
    Ok(())
}

/// Writes the change for an entry that is in both revisions.
fn write_entry_change<W: Write>(
    output: &mut W,
    old: &EntryContent,
    new: &EntryContent,
) -> fmt::Result {
    let mut parts = Vec::new();
    if old.declaration != new.declaration {
        let part = match new.kind {
            DeclarationKind::Signature => "the signature",
            DeclarationKind::Declaration => "the declaration",
            DeclarationKind::Import => "the import",
        };
        parts.push(part.to_owned());
    }
    if old.docstring != new.docstring {
        parts.push("the docstring".to_owned());
    }
    write!(output, "`{}`: ", new.name)?;
    write_phrase_list(output, &parts)?;
    output.write_str(" changed.\n\n")?;
    if old.declaration != new.declaration {
        write_line_diff(output, &old.declaration, &new.declaration)?;
    }
    if old.docstring != new.docstring {
        write_line_diff(output, &old.docstring, &new.docstring)?;
    }
    Ok(())
}

/// Writes the label for a chapter, with the old number for a removed chapter.
fn write_chapter_label<W: Write>(
    output: &mut W,
    chapter: &ChapterContent,
    is_removed: bool,
) -> fmt::Result {
    if is_removed {
        output.write_str("was ")?;
    }
    write!(output, "{}. ", chapter.number)?;
    match chapter.identity {
        ChapterIdentity::Untitled => output.write_str("The tests outside a class"),
        ChapterIdentity::TestClass { .. } => output.write_str(&chapter.title),
    }
}

/// Writes the changes for the chapters.
fn write_chapter_changes<W: Write>(output: &mut W, poster: &PosterDiff) -> fmt::Result {
    if poster.chapters.iter().all(Change::is_unchanged) {
        return Ok(());
    }
    output.write_str("### Chapters\n\n")?;
    for change in &poster.chapters {
        let is_removed = matches!(change, Change::Removed(_));
        if !change.is_unchanged() {
            write_chapter_label(output, change.latest(), is_removed)?;
        }
        match change {
            Change::Unchanged(_) => {}
            Change::Added(_) => output.write_str(": added.\n\n")?,
            Change::Removed(_) => output.write_str(": removed.\n\n")?,
            Change::Changed { old, new } => {
                let mut parts = Vec::new();
                if old.title != new.title {
                    parts.push("the title".to_owned());
                }
                if old.introduction != new.introduction {
                    parts.push("the introduction".to_owned());
                }
                output.write_str(": ")?;
                write_phrase_list(output, &parts)?;
                output.write_str(" changed.\n\n")?;
                if old.title != new.title {
                    write_line_diff(output, &old.title, &new.title)?;
                }
                if old.introduction != new.introduction {
                    write_line_diff(output, &old.introduction, &new.introduction)?;
                }
            }
        }
    }
    Ok(())
}

/// Writes the label for a demonstration, with the old number for a removed one.
fn write_demonstration_label<W: Write>(
    output: &mut W,
    demonstration: &DemonstrationContent,
    is_removed: bool,
) -> fmt::Result {
    if is_removed {
        output.write_str("was ")?;
    }
    write!(output, "{}. {}", demonstration.number, demonstration.title)
}

/// Writes the change for one demonstration, and nothing for an unchanged one.
fn write_demonstration_change<W: Write>(output: &mut W, item: &DemonstrationChange) -> fmt::Result {
    let mut parts = Vec::new();
    if let Some(old_name) = &item.renamed_from {
        parts.push(format!("renamed from `{old_name}`"));
    }
    let content_parts = match &item.change {
        Change::Unchanged(_) if parts.is_empty() => return Ok(()),
        Change::Unchanged(_) => Vec::new(),
        // A renamed test is never `Change::Added`, as `match_demonstrations` describes.
        Change::Added(_) => vec!["added".to_owned()],
        Change::Removed(_) => vec!["removed".to_owned()],
        Change::Changed { old, new } => {
            let mut changed = Vec::new();
            if old.title != new.title {
                changed.push("the title".to_owned());
            }
            if old.description != new.description {
                changed.push("the description".to_owned());
            }
            if old.body != new.body {
                changed.push("the body".to_owned());
            }
            let mut text = String::new();
            write_phrase_list(&mut text, &changed)?;
            text.push_str(" changed");
            vec![text]
        }
    };
    parts.extend(content_parts);
    let is_removed = matches!(item.change, Change::Removed(_));
    write_demonstration_label(output, item.change.latest(), is_removed)?;
    output.write_str(": ")?;
    write_phrase_list(output, &parts)?;
    output.write_str(".\n\n")?;
    if let Change::Changed { old, new } = &item.change {
        for (old_text, new_text) in [
            (&old.title, &new.title),
            (&old.description, &new.description),
            (&old.body, &new.body),
        ] {
            if old_text != new_text {
                write_line_diff(output, old_text, new_text)?;
            }
        }
    }
    Ok(())
}

/// Writes the changes for the demonstrations and the code between them.
fn write_demonstration_changes<W: Write>(output: &mut W, poster: &PosterDiff) -> fmt::Result {
    let has_changes = poster.demonstration_order != OrderChange::Unchanged
        || !poster.helper_code.is_unchanged()
        || poster
            .demonstrations
            .iter()
            .any(|item| item.renamed_from.is_some() || !item.change.is_unchanged());
    if !has_changes {
        return Ok(());
    }
    output.write_str("### Demonstrations\n\n")?;
    for item in &poster.demonstrations {
        write_demonstration_change(output, item)?;
    }
    if let OrderChange::Changed(order) = &poster.demonstration_order {
        let names: Vec<String> = order.iter().map(|name| format!("`{name}`")).collect();
        output.write_str("The order of the demonstrations changed. The new order is ")?;
        write_phrase_list(output, &names)?;
        output.write_str(".\n\n")?;
    }
    if let Change::Changed { old, new } = &poster.helper_code {
        output.write_str("The code between the demonstrations changed.\n\n")?;
        write_line_diff(output, old, new)?;
    }
    Ok(())
}

/// Writes the section for a changed module.
fn write_module_change<W: Write>(
    output: &mut W,
    document: &DiffDocument<'_>,
    change: &ModuleChange,
) -> fmt::Result {
    match change {
        ModuleChange::Added { new } => {
            write_module_header(output, document.new, new.0)?;
            output.write_str("The module was added. Its full poster follows.\n\n")?;
            let markdown = document.added_posters.get(new).map_or("", String::as_str);
            write_lowered_poster(output, markdown)
        }
        ModuleChange::Removed { old, .. } => {
            write_module_header(output, document.old, old.0)?;
            output.write_str("The module was removed.\n\n")
        }
        ModuleChange::Matched {
            old,
            new,
            poster,
            code,
        } => {
            write_module_header(output, document.new, new.0)?;
            let old_path = document.old.module_path(old.0);
            let old_file = document.old.module_file(old.0);
            if old_path != document.new.module_path(new.0) {
                let text = format!("The module was moved from `{old_path}` in `{old_file}`.");
                writeln!(output, "{text}\n")?;
            }
            if let Change::Changed { old, new } = &poster.overview {
                output.write_str("### Overview\n\n")?;
                write_line_diff(output, old, new)?;
            }
            write_entry_changes(output, poster)?;
            if let Change::Changed { old, new } = &poster.introduction {
                output.write_str("### Test file introduction\n\n")?;
                write_line_diff(output, old, new)?;
            }
            write_chapter_changes(output, poster)?;
            write_demonstration_changes(output, poster)?;
            write_code_changes(output, code)
        }
    }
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

/// Writes the markdown for a `ProjectDiff`.
pub fn write_diff_markdown<W: Write>(output: &mut W, document: &DiffDocument<'_>) -> fmt::Result {
    write_diff_start(output, document)?;
    for change in &document.diff.modules {
        write_module_change(output, document, change)?;
    }
    write_violation_changes(output, &document.diff.violations)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_changes::RelatedDemonstration;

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
