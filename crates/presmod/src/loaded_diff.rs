//! Contains `LoadedDiff`, the two loaded revisions of a project with their poster changes.
//!
//! The commands and the diff pages both use it, so it is not in `commands.rs`.

use std::collections::HashMap;

use crate::checks::CheckSelection;
use crate::diff::{LoadedRevisions, NewModuleId, ProjectDiff};
use crate::diff_json::DiffDocument;
use crate::git::RevisionRange;

/// The two loaded revisions and their poster changes.
pub struct LoadedDiff {
    /// The loaded revisions.
    pub revisions: LoadedRevisions,
    /// The poster changes.
    pub diff: ProjectDiff,
    /// The selection for the paths after `--`.
    pub selection: CheckSelection,
}

impl LoadedDiff {
    /// Returns the inputs for the markdown and the JSON output.
    pub fn create_document<'d>(
        &'d self,
        range: &'d RevisionRange,
        added_posters: &'d HashMap<NewModuleId, String>,
    ) -> DiffDocument<'d> {
        DiffDocument {
            range,
            old_commit: &self.revisions.old_commit,
            new_commit: self.revisions.new_commit.as_deref(),
            old: &self.revisions.old.project.index,
            new: &self.revisions.new.project.index,
            diff: &self.diff,
            added_posters,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows how a loaded diff creates the document for the output formats.
    use std::path::PathBuf;

    use super::LoadedDiff;
    use crate::commands::load_diff;
    use crate::diff::RevisionOptions;
    use crate::git::RevisionRange;
    use crate::git_testing::create_repository;
    use crate::project_testing::DEMO_FILES;
    use std::collections::HashMap;

    /// The document refers to the two loaded revisions and the range.
    #[test]
    fn the_document_refers_to_both_revisions() {
        let directory = create_repository(DEMO_FILES);
        let range = RevisionRange::parse(None);
        let loaded: LoadedDiff = load_diff(
            RevisionOptions {
                current_directory: directory.path(),
                uses_cache: false,
                range: &range,
                override_file: None,
            },
            &[] as &[PathBuf],
            None,
        )
        .unwrap();
        let added_posters = HashMap::new();
        let document = loaded.create_document(&range, &added_posters);
        assert!(loaded.diff.modules.is_empty());
        assert!(document.new_commit.is_none());
        assert_eq!(document.old_commit, loaded.revisions.old_commit);
    }
}
