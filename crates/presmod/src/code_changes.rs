//! Contains `CodeChange`, the inserted and deleted lines in a source module for one
//! location, and the functions that find the location for each line and the
//! demonstrations that relate to the location.
//!
//! A poster shows only the top-level names of a module. A location is therefore a
//! top-level definition or the module level, and a method belongs to its class. The
//! functions are separate from `diff.rs` because they work on the syntax trees of the
//! source modules and not on the poster content.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::Ranged;

use crate::coverage::CoverageReport;
use crate::diff_model::{Change, DemonstrationChange};
use crate::docstrings::string_statement;
use crate::line_diff::{DiffLine, create_line_diff};
use crate::sources::SourceFile;

/// The location that a code change belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeLocation {
    /// A top-level definition. This is a function, a class, or an assignment to a
    /// name in `__all__`.
    Definition {
        /// The defined item.
        name: String,
    },
    /// The lines outside a top-level definition, such as imports.
    ModuleLevel,
}

/// The state of a demonstration in the new poster, relative to the old poster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemonstrationState {
    /// The demonstration has the same name and content in both posters.
    Unchanged,
    /// The demonstration has a different name or content in the new poster.
    Changed,
    /// The demonstration is only in the new poster.
    Added,
}

/// A demonstration in the new poster that relates to a code change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedDemonstration {
    /// The number on the new poster, such as `1.2`.
    pub number: String,
    /// The state relative to the old poster.
    pub state: DemonstrationState,
}

/// The inserted and deleted lines in a source module for one location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeChange {
    /// The location.
    pub location: CodeLocation,
    /// The number of inserted lines that are not blank.
    pub inserted_lines: u32,
    /// The number of deleted lines that are not blank.
    pub deleted_lines: u32,
    /// The related demonstrations, in the order of the new poster.
    pub demonstrations: Vec<RelatedDemonstration>,
}

/// The data that relates the demonstrations in the new poster to a code change.
pub struct DemonstrationSources<'a> {
    /// The indexes in the new demonstration order of the demonstrations that refer to
    /// each defined item in `__all__`.
    pub references: &'a HashMap<String, Vec<u16>>,
    /// The demonstration changes in the new order, followed by the removed
    /// demonstrations.
    pub demonstrations: &'a [DemonstrationChange],
    /// The project root, which the source path of a change is relative to.
    pub project_root: &'a Path,
    /// The coverage report for the new revision and the path of the new test file.
    pub coverage: Option<(&'a CoverageReport, &'a str)>,
}

/// One revision of a source module, with the items in its `__all__`.
pub struct SourceRevision<'a> {
    /// The parsed source module.
    pub source: &'a SourceFile,
    /// The items in `__all__`.
    pub exported_items: &'a HashSet<&'a str>,
}

/// Returns the name that a top-level statement defines, and whether the statement is a
/// function or a class definition.
fn find_defined_name(statement: &Stmt) -> Option<(&str, bool)> {
    let target = match statement {
        Stmt::FunctionDef(function) => return Some((function.name.as_str(), true)),
        Stmt::ClassDef(class) => return Some((class.name.as_str(), true)),
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [target] => target,
            _ => return None,
        },
        Stmt::AnnAssign(assign) => assign.target.as_ref(),
        Stmt::TypeAlias(alias) => alias.name.as_ref(),
        _ => return None,
    };
    let Expr::Name(name) = target else {
        return None;
    };
    Some((name.id.as_str(), false))
}

/// Returns the top-level definition for each line of a source module, at the index of
/// the line number minus 1, or `None` for a line at the module level.
///
/// An assignment is a definition only when `__all__` contains its name. A string
/// statement directly after such an assignment is its docstring and belongs to it.
fn find_line_locations<'s>(revision: &SourceRevision<'s>) -> Vec<Option<&'s str>> {
    let source = revision.source;
    let mut locations = vec![None; source.text.lines().count() + 1];
    let mut previous_assignment = None;
    for statement in source.statements() {
        let defined = find_defined_name(statement).filter(|(name, is_function_or_class)| {
            *is_function_or_class || revision.exported_items.contains(name)
        });
        let name = match defined {
            Some((name, _)) => Some(name),
            None => string_statement(statement).and(previous_assignment),
        };
        previous_assignment = defined
            .filter(|(_, is_function_or_class)| !is_function_or_class)
            .map(|(name, _)| name);
        let first_line = source.line_number(statement.range().start()) as usize;
        let last_line = source.line_number(statement.range().end()) as usize;
        for location in &mut locations[first_line - 1..last_line] {
            *location = name;
        }
    }
    locations
}

/// The counts for one location while the line diff is read.
struct LocationTally<'s> {
    /// The definition name, or `None` for the module level.
    name: Option<&'s str>,
    /// The number of inserted lines.
    inserted_lines: u32,
    /// The number of deleted lines.
    deleted_lines: u32,
    /// The line numbers in the new revision of the inserted lines.
    inserted_line_numbers: Vec<u32>,
}

/// Returns the code changes between two revisions of a source module.
///
/// The locations are in the order of their first changed line, and the module level is
/// last. Blank lines are not counted.
pub fn create_code_changes(
    old: &SourceRevision<'_>,
    new: &SourceRevision<'_>,
    sources: &DemonstrationSources<'_>,
) -> Vec<CodeChange> {
    let old_locations = find_line_locations(old);
    let new_locations = find_line_locations(new);
    let mut tallies: Vec<LocationTally<'_>> = Vec::new();
    let (mut old_line, mut new_line) = (0, 0);
    for line in create_line_diff(&old.source.text, &new.source.text) {
        let (text, name, inserted_line) = match line {
            DiffLine::Equal(_) => {
                old_line += 1;
                new_line += 1;
                continue;
            }
            DiffLine::Deleted(text) => {
                old_line += 1;
                (text, old_locations[old_line - 1], None)
            }
            DiffLine::Inserted(text) => {
                new_line += 1;
                (text, new_locations[new_line - 1], Some(new_line))
            }
        };
        if text.trim().is_empty() {
            continue;
        }
        let position = tallies.iter().position(|tally| tally.name == name);
        let position = position.unwrap_or_else(|| {
            tallies.push(LocationTally {
                name,
                inserted_lines: 0,
                deleted_lines: 0,
                inserted_line_numbers: Vec::new(),
            });
            tallies.len() - 1
        });
        let tally = &mut tallies[position];
        match inserted_line {
            Some(line) => {
                tally.inserted_lines += 1;
                tally
                    .inserted_line_numbers
                    .push(u32::try_from(line).unwrap_or(u32::MAX));
            }
            None => tally.deleted_lines += 1,
        }
    }
    tallies.sort_by_key(|tally| tally.name.is_none());
    tallies
        .into_iter()
        .map(|tally| CodeChange {
            location: match tally.name {
                Some(name) => CodeLocation::Definition {
                    name: name.to_owned(),
                },
                None => CodeLocation::ModuleLevel,
            },
            inserted_lines: tally.inserted_lines,
            deleted_lines: tally.deleted_lines,
            demonstrations: relate_demonstrations(new.source, &tally, sources),
        })
        .collect()
}

/// Returns the demonstrations in the new poster that refer to the location of a tally
/// or that execute one of its inserted lines.
fn relate_demonstrations(
    source: &SourceFile,
    tally: &LocationTally<'_>,
    sources: &DemonstrationSources<'_>,
) -> Vec<RelatedDemonstration> {
    let shown: Vec<&DemonstrationChange> = sources
        .demonstrations
        .iter()
        .filter(|item| !matches!(item.change, Change::Removed(_)))
        .collect();
    let references = tally.name.and_then(|name| sources.references.get(name));
    let mut indexes: BTreeSet<usize> = references
        .into_iter()
        .flatten()
        .map(|index| usize::from(*index))
        .collect();
    if let Some((report, test_path)) = sources.coverage {
        for &line in &tally.inserted_line_numbers {
            for test in
                report.find_executing_tests(sources.project_root, &source.path, line, test_path)
            {
                let position = shown
                    .iter()
                    .position(|item| item.change.latest().name == test);
                indexes.extend(position);
            }
        }
    }
    indexes
        .into_iter()
        .filter_map(|index| shown.get(index))
        .map(|item| RelatedDemonstration {
            number: item.change.latest().number.clone(),
            state: match (&item.change, &item.renamed_from) {
                (Change::Added(_), None) => DemonstrationState::Added,
                (Change::Unchanged(_), None) => DemonstrationState::Unchanged,
                _ => DemonstrationState::Changed,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Shows how the line changes in a source module are assigned to locations.

    use super::{
        CodeChange, CodeLocation, DemonstrationSources, DemonstrationState, RelatedDemonstration,
        SourceRevision, create_code_changes,
    };
    use crate::diff_model::Change;
    use crate::diff_model::DemonstrationChange;
    use crate::diff_model::DemonstrationContent;
    use crate::language::Language;
    use crate::sources::SourceFile;
    use std::collections::HashMap;
    use std::collections::HashSet;
    use std::path::Path;

    /// Returns the code changes between two texts for a module that exports `exported`.
    fn find_changes(old: &str, new: &str, exported: &[&str]) -> Vec<CodeChange> {
        let old_source = SourceFile::parse(Language::Python, "old.py".to_owned(), old.to_owned());
        let new_source = SourceFile::parse(Language::Python, "new.py".to_owned(), new.to_owned());
        let names: HashSet<&str> = exported.iter().copied().collect();
        let references = HashMap::new();
        create_code_changes(
            &SourceRevision {
                source: &old_source,
                exported_items: &names,
            },
            &SourceRevision {
                source: &new_source,
                exported_items: &names,
            },
            &DemonstrationSources {
                references: &references,
                demonstrations: &[],
                project_root: Path::new(""),
                coverage: None,
            },
        )
    }

    /// A changed line in a function is counted for the function and not for the module level.
    #[test]
    fn a_changed_line_belongs_to_its_definition() {
        let changes = find_changes(
            "import os\n\n\ndef run():\n    return 1\n",
            "import os\n\n\ndef run():\n    return 2\n",
            &[],
        );
        assert_eq!(changes.len(), 1);
        assert_eq!(
            changes[0].location,
            CodeLocation::Definition {
                name: "run".to_owned()
            }
        );
        assert_eq!(
            (changes[0].inserted_lines, changes[0].deleted_lines),
            (1, 1)
        );
    }

    /// A changed import is counted at the module level, and blank lines are not counted.
    #[test]
    fn imports_and_blank_lines_belong_to_the_module_level() {
        let changes = find_changes("import os\n", "import os\nimport re\n\n\n", &[]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].location, CodeLocation::ModuleLevel);
        assert_eq!(
            (changes[0].inserted_lines, changes[0].deleted_lines),
            (1, 0)
        );
    }

    /// An assignment is a definition only when `__all__` contains its name.
    #[test]
    fn an_assignment_is_a_definition_only_when_exported() {
        let exported = find_changes("LIMIT = 1\n", "LIMIT = 2\n", &["LIMIT"]);
        assert_eq!(
            exported[0].location,
            CodeLocation::Definition {
                name: "LIMIT".to_owned()
            }
        );
        let private = find_changes("LIMIT = 1\n", "LIMIT = 2\n", &[]);
        assert_eq!(private[0].location, CodeLocation::ModuleLevel);
    }

    /// Returns a demonstration content that has the name and the number.
    fn create_demonstration(name: &str, number: &str) -> DemonstrationContent {
        DemonstrationContent {
            name: name.to_owned(),
            number: number.to_owned(),
            title: format!("Title of {name}."),
            description: String::new(),
            docstring: String::new(),
            body: String::new(),
        }
    }

    /// A changed definition relates to the demonstrations that refer to it, with their states.
    #[test]
    fn related_demonstrations_have_the_state_of_their_change() {
        let renamed = DemonstrationChange {
            renamed_from: Some("test_old".to_owned()),
            change: Change::Unchanged(create_demonstration("test_new", "1.2")),
        };
        let demonstrations = [
            DemonstrationChange {
                renamed_from: None,
                change: Change::Unchanged(create_demonstration("test_same", "1.1")),
            },
            renamed,
            DemonstrationChange {
                renamed_from: None,
                change: Change::Added(create_demonstration("test_added", "1.3")),
            },
            DemonstrationChange {
                renamed_from: None,
                change: Change::Removed(create_demonstration("test_removed", "1.4")),
            },
        ];
        let references = HashMap::from([("run".to_owned(), vec![0, 1, 2])]);
        let old_source = SourceFile::parse(
            Language::Python,
            "old.py".to_owned(),
            "def run():\n    return 1\n".to_owned(),
        );
        let new_source = SourceFile::parse(
            Language::Python,
            "new.py".to_owned(),
            "def run():\n    return 2\n".to_owned(),
        );
        let names = HashSet::new();
        let changes = create_code_changes(
            &SourceRevision {
                source: &old_source,
                exported_items: &names,
            },
            &SourceRevision {
                source: &new_source,
                exported_items: &names,
            },
            &DemonstrationSources {
                references: &references,
                demonstrations: &demonstrations,
                project_root: Path::new(""),
                coverage: None,
            },
        );
        let expected = vec![
            RelatedDemonstration {
                number: "1.1".to_owned(),
                state: DemonstrationState::Unchanged,
            },
            RelatedDemonstration {
                number: "1.2".to_owned(),
                state: DemonstrationState::Changed,
            },
            RelatedDemonstration {
                number: "1.3".to_owned(),
                state: DemonstrationState::Added,
            },
        ];
        assert_eq!(changes[0].demonstrations, expected);
    }
}
