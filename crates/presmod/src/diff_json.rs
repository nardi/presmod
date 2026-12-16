//! Contains `create_diff_json`, which converts a `ProjectDiff` to the JSON output of
//! `presmod diff --format json`.
//!
//! The JSON output contains the structured poster changes, the code changes and the
//! rule violation changes, for the VS Code extension and for CI scripts. The module paths
//! replace the module IDs, because a module ID is only valid in the index of one
//! revision. A list of changes contains only the items that changed.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::code_changes::{CodeChange, CodeLocation, DemonstrationState};
use crate::diff::{
    ModuleChange, NewModuleId, PosterDiff, ProjectDiff, StorylineMark, ViolationChange,
    ViolationChangeKind,
};
use crate::diff_model::{Change, ChapterContent, DemonstrationChange, EntryContent, OrderChange};
use crate::git::RevisionRange;
use crate::index::{ModuleId, ProjectIndex};
use crate::line_diff::{DiffLine, create_line_diff};

/// The inputs for the JSON output of a `ProjectDiff`.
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

/// Returns the name of the kind of a change.
fn name_change<T>(change: &Change<T>) -> &'static str {
    match change {
        Change::Unchanged(_) => "unchanged",
        Change::Added(_) => "added",
        Change::Removed(_) => "removed",
        Change::Changed { .. } => "changed",
    }
}

/// Returns the line diff for two texts as a list of lines with the prefix `+`, `-` or a
/// space, or `null` when the texts are equal.
pub(crate) fn create_line_diff_json(old: &str, new: &str) -> Value {
    if old == new {
        return Value::Null;
    }
    let lines: Vec<String> = create_line_diff(old, new)
        .into_iter()
        .map(|line| match line {
            DiffLine::Equal(text) => format!(" {text}"),
            DiffLine::Deleted(text) => format!("-{text}"),
            DiffLine::Inserted(text) => format!("+{text}"),
        })
        .collect();
    json!(lines)
}

/// Returns the line diff for a text change, or `null` when the text did not change.
fn create_text_change_json(change: &Change<String>) -> Value {
    match change {
        Change::Changed { old, new } => create_line_diff_json(old, new),
        _ => Value::Null,
    }
}

/// Returns the new order for an order change, or `null` when the order did not change.
fn create_order_json(order: &OrderChange) -> Value {
    match order {
        OrderChange::Unchanged => Value::Null,
        OrderChange::Changed(names) => json!(names),
    }
}

/// Returns the old and the new value for a change, with the latest value for both when
/// only one revision contains the item.
fn select_values<T>(change: &Change<T>) -> (&T, &T) {
    match change {
        Change::Changed { old, new } => (old, new),
        _ => (change.latest(), change.latest()),
    }
}

/// Returns the JSON for a changed entry in the public interface.
fn create_entry_json(change: &Change<EntryContent>) -> Value {
    let (old, new) = select_values(change);
    json!({
        "name": new.name,
        "change": name_change(change),
        "declaration": create_line_diff_json(&old.declaration, &new.declaration),
        "docstring": create_line_diff_json(&old.docstring, &new.docstring),
    })
}

/// Returns the JSON for a changed chapter.
///
/// The number is the old number for a removed chapter and the new number otherwise.
fn create_chapter_json(change: &Change<ChapterContent>) -> Value {
    let (old, new) = select_values(change);
    json!({
        "number": new.number,
        "title": new.title,
        "change": name_change(change),
        "title_diff": create_line_diff_json(&old.title, &new.title),
        "introduction": create_line_diff_json(&old.introduction, &new.introduction),
    })
}

/// Returns the JSON for a changed or renamed demonstration.
///
/// The number is the old number for a removed demonstration and the new number
/// otherwise.
fn create_demonstration_json(item: &DemonstrationChange) -> Value {
    let (old, new) = select_values(&item.change);
    json!({
        "name": new.name,
        "renamed_from": item.renamed_from,
        "number": new.number,
        "title": new.title,
        "change": name_change(&item.change),
        "title_diff": create_line_diff_json(&old.title, &new.title),
        "description": create_line_diff_json(&old.description, &new.description),
        "body": create_line_diff_json(&old.body, &new.body),
    })
}

/// Returns the JSON for the changes in the poster for a module in both revisions.
fn create_poster_json(poster: &PosterDiff) -> Value {
    let entries: Vec<Value> = poster
        .entries
        .iter()
        .filter(|change| !change.is_unchanged())
        .map(create_entry_json)
        .collect();
    let chapters: Vec<Value> = poster
        .chapters
        .iter()
        .filter(|change| !change.is_unchanged())
        .map(create_chapter_json)
        .collect();
    let demonstrations: Vec<Value> = poster
        .demonstrations
        .iter()
        .filter(|item| item.renamed_from.is_some() || !item.change.is_unchanged())
        .map(create_demonstration_json)
        .collect();
    json!({
        "overview": create_text_change_json(&poster.overview),
        "entries": entries,
        "entry_order": create_order_json(&poster.entry_order),
        "introduction": create_text_change_json(&poster.introduction),
        "chapters": chapters,
        "demonstrations": demonstrations,
        "demonstration_order": create_order_json(&poster.demonstration_order),
        "helper_code": create_text_change_json(&poster.helper_code),
    })
}

/// Returns the JSON for the code changes in a source module.
fn create_code_json(changes: &[CodeChange]) -> Value {
    let rows: Vec<Value> = changes
        .iter()
        .map(|change| {
            let location = match &change.location {
                CodeLocation::Definition { name } => Some(name.as_str()),
                CodeLocation::ModuleLevel => None,
            };
            let demonstrations: Vec<Value> = change
                .demonstrations
                .iter()
                .map(|demonstration| {
                    let state = match demonstration.state {
                        DemonstrationState::Unchanged => "unchanged",
                        DemonstrationState::Changed => "changed",
                        DemonstrationState::Added => "added",
                    };
                    json!({"number": demonstration.number, "state": state})
                })
                .collect();
            json!({
                "location": location,
                "inserted_lines": change.inserted_lines,
                "deleted_lines": change.deleted_lines,
                "demonstrations": demonstrations,
            })
        })
        .collect();
    json!(rows)
}

/// Returns the name, the module path and the file path for a module.
fn create_module_identity(index: &ProjectIndex, module: ModuleId) -> Value {
    json!({
        "name": index.module_name(module),
        "path": index.module_path(module),
        "file": index.module_file(module),
    })
}

/// Returns the JSON for a changed module.
///
/// An added module has its full poster markdown. A removed module has the paths in the
/// old revision.
fn create_module_json(document: &DiffDocument<'_>, change: &ModuleChange) -> Value {
    match change {
        ModuleChange::Added { new } => json!({
            "change": "added",
            "new": create_module_identity(document.new, new.0),
            "poster": document.added_posters.get(new),
        }),
        ModuleChange::Removed { old, .. } => json!({
            "change": "removed",
            "old": create_module_identity(document.old, old.0),
        }),
        ModuleChange::Matched {
            old,
            new,
            poster,
            code,
        } => {
            let is_moved = document.old.module_path(old.0) != document.new.module_path(new.0);
            json!({
                "change": if is_moved { "moved" } else { "changed" },
                "old": create_module_identity(document.old, old.0),
                "new": create_module_identity(document.new, new.0),
                "poster": create_poster_json(poster),
                "code": create_code_json(code),
            })
        }
    }
}

/// Returns the JSON for an introduced or resolved rule violation.
fn create_violation_json(violation: &ViolationChange) -> Value {
    let change = match violation.kind {
        ViolationChangeKind::Introduced => "introduced",
        ViolationChangeKind::Resolved => "resolved",
    };
    json!({
        "change": change,
        "code": violation.rule.code(),
        "severity": violation.severity.name(),
        "module": violation.module,
        "subject": violation.subject,
    })
}

/// Returns the JSON for a `ProjectDiff`.
///
/// `old` is the commit ID for the old revision. `new` is the commit ID for the new
/// revision, or `null` for the working tree.
pub fn create_diff_json(document: &DiffDocument<'_>) -> Value {
    let storylines: Vec<Value> = document
        .diff
        .storylines
        .iter()
        .map(|storyline| {
            let modules: Vec<Value> = storyline
                .entries
                .iter()
                .map(|entry| {
                    let mark = match entry.mark {
                        StorylineMark::Unchanged => "unchanged",
                        StorylineMark::Added => "added",
                        StorylineMark::Moved => "moved",
                    };
                    let mut module = create_module_identity(document.new, entry.module.0);
                    module["mark"] = json!(mark);
                    module
                })
                .collect();
            let removed: Vec<Value> = storyline
                .removed
                .iter()
                .map(|module| create_module_identity(document.old, module.0))
                .collect();
            json!({
                "package": document.new.module_path(storyline.package.0),
                "modules": modules,
                "removed": removed,
            })
        })
        .collect();
    let modules: Vec<Value> = document
        .diff
        .modules
        .iter()
        .map(|change| create_module_json(document, change))
        .collect();
    let violations: Vec<Value> = document
        .diff
        .violations
        .iter()
        .map(create_violation_json)
        .collect();
    json!({
        "old": document.old_commit,
        "new": document.new_commit,
        "lint_changed": document.diff.lint_changed,
        "storylines": storylines,
        "modules": modules,
        "violations": violations,
    })
}

#[cfg(test)]
mod tests {
    //! Shows the JSON document for the poster changes between two revisions.

    use std::collections::HashMap;
    use std::path::Path;

    use super::{DiffDocument, create_diff_json, create_line_diff_json};
    use crate::commands::load_diff;
    use crate::diff::ProjectDiff;
    use crate::diff::RevisionOptions;
    use crate::git::RevisionRange;
    use crate::git_testing::{create_repository, write_files};
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use serde_json::Value;

    /// Returns the JSON for a working tree where the docstring of `demo.tokens` changed.
    fn create_changed_json(directory: &Path) -> Value {
        write_files(
            directory,
            &[(
                "src/demo/tokens.py",
                "\"\"\"Splits text into words.\"\"\"\n\nimport re\n\n__all__ = [\"tokenize\"]\n\n\ndef tokenize(text: str) -> list[str]:\n    \"\"\"Split `text` at whitespace.\"\"\"\n    return re.split(r\"\\s+\", text)\n",
            )],
        );
        let range = RevisionRange::parse(None);
        let options = RevisionOptions {
            current_directory: directory,
            uses_cache: false,
            range: &range,
            override_file: None,
        };
        let loaded = load_diff(options, &[], None).unwrap();
        let added_posters = HashMap::new();
        create_diff_json(&loaded.create_document(&range, &added_posters))
    }

    /// The document names the revisions and lists the changed module.
    #[test]
    fn the_document_lists_the_changed_modules() {
        let directory = create_repository(DEMO_FILES);
        let json = create_changed_json(directory.path());
        let text = json.to_string();
        assert!(text.contains("demo.tokens"), "{text}");
        assert!(text.contains("words"), "{text}");
    }

    /// Equal texts have no line diff, and different texts have one line for each change.
    #[test]
    fn a_line_diff_is_null_for_equal_texts() {
        assert_eq!(create_line_diff_json("a\n", "a\n"), Value::Null);
        let diff = create_line_diff_json("a\n", "b\n");
        assert_eq!(diff, serde_json::json!(["-a", "+b"]));
    }

    /// A document that has no changes names the two commits and contains empty lists.
    #[test]
    fn a_document_without_changes_has_the_commits_and_empty_lists() {
        let project = load_memory_project(DEMO_FILES);
        let range = RevisionRange::parse(Some("old..new"));
        let diff = ProjectDiff {
            storylines: Vec::new(),
            modules: Vec::new(),
            violations: Vec::new(),
            lint_changed: true,
        };
        let added_posters = HashMap::new();
        let document = DiffDocument {
            range: &range,
            old_commit: "1111111",
            new_commit: Some("2222222"),
            old: &project.index,
            new: &project.index,
            diff: &diff,
            added_posters: &added_posters,
        };
        let expected = serde_json::json!({
            "old": "1111111",
            "new": "2222222",
            "lint_changed": true,
            "storylines": [],
            "modules": [],
            "violations": [],
        });
        assert_eq!(create_diff_json(&document), expected);
    }
}
