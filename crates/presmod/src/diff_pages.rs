//! Contains the functions that write the diff pages for `presmod diff`: the summary page
//! and the page for one module, as HTML fragments and as full pages.
//!
//! The functions in this module create the posters for the two revisions and the
//! navigation column. The block comparison in `diff_html` uses only the poster markdown,
//! so `diff_html` does not depend on the revisions.

use std::collections::HashMap;

use crate::checks::CheckSelection;
use crate::commands::{CommandError, LoadedDiff, create_poster_markdown};
use crate::diff::{
    LoadedRevisions, ModuleChange, ModuleMatching, NewModuleId, OldModuleId, RevisionProject,
    is_selected, match_modules,
};
use crate::diff_html::{DIFF_STYLESHEET, write_poster_diff_html};
use crate::diff_markdown::write_diff_summary_markdown;
use crate::git::RevisionRange;
use crate::html::{
    NavigationChange, NavigationChanges, PageTheme, PosterRenderer, RemovedNavigationEntry,
    write_navigation, write_page_end, write_page_start,
};
use crate::index::ModuleId;
use crate::layout::LayoutError;
use crate::project::ProjectError;

/// A module in the old revision, the new revision or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModulePair {
    /// The module in the old revision, or `None` for an added module.
    pub old: Option<OldModuleId>,
    /// The module in the new revision, or `None` for a removed module.
    pub new: Option<NewModuleId>,
}

/// Returns the module for a module path, which is a path in the new revision or the
/// path of a module that is only in the old revision.
fn find_module_pair(
    revisions: &LoadedRevisions,
    matching: &ModuleMatching,
    module_path: &str,
) -> Option<ModulePair> {
    let old_index = &revisions.old.project.index;
    let new_index = &revisions.new.project.index;
    if let Some(module) = new_index.find_module(module_path) {
        return Some(ModulePair {
            old: matching.new_to_old[module.index()],
            new: Some(NewModuleId(module)),
        });
    }
    let module = old_index.find_module(module_path)?;
    let new = matching.old_to_new[module.index()];
    Some(ModulePair {
        old: Some(OldModuleId(module)),
        new,
    })
}

/// Returns the module that the paths after `--` select, if they select exactly one
/// module in either revision.
fn find_selected_module(
    revisions: &LoadedRevisions,
    selection: &CheckSelection,
) -> Option<ModulePair> {
    if matches!(selection, CheckSelection::All) {
        return None;
    }
    let old_index = &revisions.old.project.index;
    let new_index = &revisions.new.project.index;
    let matching = match_modules(old_index, new_index, &revisions.renames);
    let mut pairs = Vec::new();
    for module in new_index.module_ids() {
        let old = matching.new_to_old[module.index()];
        let is_old_selected = old.is_some_and(|old| is_selected(old_index, old.0, selection));
        if is_selected(new_index, module, selection) || is_old_selected {
            pairs.push(ModulePair {
                old,
                new: Some(NewModuleId(module)),
            });
        }
    }
    for module in old_index.module_ids() {
        let is_removed = matching.old_to_new[module.index()].is_none();
        if is_removed && is_selected(old_index, module, selection) {
            pairs.push(ModulePair {
                old: Some(OldModuleId(module)),
                new: None,
            });
        }
    }
    match pairs.as_slice() {
        [pair] => Some(*pair),
        _ => None,
    }
}

/// Returns the poster markdown and its renderer for a module in one revision.
fn create_revision_poster(
    revision: &mut RevisionProject,
    module: ModuleId,
) -> Result<(String, PosterRenderer), CommandError> {
    revision.parse_module(module)?;
    let (poster, markdown) = create_poster_markdown(&revision.project, module)?;
    let renderer = PosterRenderer::new(&revision.project.index, &poster);
    Ok((markdown, renderer))
}

/// Writes the diff page content for one module as an HTML fragment.
fn write_module_fragment(
    output: &mut String,
    revisions: &mut LoadedRevisions,
    pair: ModulePair,
) -> Result<(), CommandError> {
    let old = pair
        .old
        .map(|module| create_revision_poster(&mut revisions.old, module.0))
        .transpose()?;
    let new = pair
        .new
        .map(|module| create_revision_poster(&mut revisions.new, module.0))
        .transpose()?;
    let old_input = old
        .as_ref()
        .map(|(markdown, renderer)| (markdown.as_str(), renderer));
    let new_input = new
        .as_ref()
        .map(|(markdown, renderer)| (markdown.as_str(), renderer));
    let old_path = pair
        .old
        .map(|module| revisions.old.project.index.module_path(module.0));
    let new_path = pair
        .new
        .map(|module| revisions.new.project.index.module_path(module.0));
    // Only a module in both revisions can be moved.
    let moved_from = old_path.filter(|path| new_path.is_some_and(|new_path| new_path != *path));
    // Writing into a `String` never returns an error.
    let _ = write_poster_diff_html(output, old_input, new_input, moved_from);
    Ok(())
}

/// Writes the summary page content as an HTML fragment.
fn write_summary_fragment(output: &mut String, loaded: &LoadedDiff, range: &RevisionRange) {
    let added_posters = HashMap::new();
    let mut markdown = String::new();
    // Writing into a `String` never returns an error.
    let _ = write_diff_summary_markdown(
        &mut markdown,
        &loaded.create_document(range, &added_posters),
    );
    output.push_str("<article class=\"poster\">\n");
    let _ = PosterRenderer::without_sources().write_html(output, &markdown);
    output.push_str("</article>\n");
}

/// Writes the HTML fragment for `presmod diff --format html`.
///
/// The fragment is the diff page for a module if the paths after `--` select exactly one
/// module, and the summary page in all other cases.
pub fn write_diff_fragment(
    output: &mut String,
    loaded: &mut LoadedDiff,
    range: &RevisionRange,
) -> Result<(), CommandError> {
    match find_selected_module(&loaded.revisions, &loaded.selection) {
        Some(pair) => write_module_fragment(output, &mut loaded.revisions, pair),
        None => {
            write_summary_fragment(output, loaded, range);
            Ok(())
        }
    }
}

/// Returns the module changes and the removed modules for the navigation column.
fn create_navigation_changes<'d>(
    loaded: &'d LoadedDiff,
    matching: &ModuleMatching,
    range: &RevisionRange,
    current_removed: Option<&'d str>,
) -> NavigationChanges<'d> {
    let old_index = &loaded.revisions.old.project.index;
    let new_index = &loaded.revisions.new.project.index;
    let mut changes = NavigationChanges {
        range: range.to_string(),
        module_changes: HashMap::new(),
        removed: Vec::new(),
        current_removed,
    };
    for change in &loaded.diff.modules {
        match change {
            ModuleChange::Added { new } => {
                let change = NavigationChange {
                    letter: 'A',
                    poster_changed: true,
                };
                changes.module_changes.insert(new.0, change);
            }
            ModuleChange::Matched {
                old, new, poster, ..
            } => {
                let is_moved = old_index.module_path(old.0) != new_index.module_path(new.0);
                // The header on the poster for a moved module contains the new path.
                let change = NavigationChange {
                    letter: if is_moved { 'R' } else { 'M' },
                    poster_changed: is_moved || !poster.is_empty(),
                };
                changes.module_changes.insert(new.0, change);
            }
            ModuleChange::Removed { old, after } => {
                // The module appears in the nearest package that contained it in the old
                // revision and that is also in the new revision.
                let mut ancestor = old_index.module(old.0).parent;
                let mut package = new_index.top_package();
                while let Some(candidate) = ancestor {
                    if let Some(new_package) = matching.old_to_new[candidate.index()] {
                        package = new_package.0;
                        break;
                    }
                    ancestor = old_index.module(candidate).parent;
                }
                changes.removed.push(RemovedNavigationEntry {
                    package,
                    anchor: after.map(|module| module.0),
                    name: old_index.module_name(old.0),
                    path: old_index.module_path(old.0),
                });
            }
        }
    }
    changes
}

/// Writes the full HTML page for the summary page, or for the module at `module_path`,
/// for `presmod diff --serve`.
///
/// A module path is a path in the new revision, or the path of a removed module in the
/// old revision. A module path in neither revision is an error.
pub fn write_diff_page(
    output: &mut String,
    loaded: &mut LoadedDiff,
    range: &RevisionRange,
    module_path: Option<&str>,
    theme: PageTheme,
) -> Result<(), CommandError> {
    let revisions = &loaded.revisions;
    let matching = match_modules(
        &revisions.old.project.index,
        &revisions.new.project.index,
        &revisions.renames,
    );
    let pair = module_path
        .map(|path| {
            find_module_pair(revisions, &matching, path).ok_or_else(|| {
                let target = path.to_owned();
                CommandError::Project(ProjectError::Layout(LayoutError::TargetNotFound { target }))
            })
        })
        .transpose()?;
    let mut content = String::new();
    match pair {
        Some(pair) => write_module_fragment(&mut content, &mut loaded.revisions, pair)?,
        None => write_summary_fragment(&mut content, loaded, range),
    }
    let revisions = &loaded.revisions;
    let old_index = &revisions.old.project.index;
    let new_index = &revisions.new.project.index;
    let current = pair.and_then(|pair| pair.new).map(|module| module.0);
    let current_removed = pair
        .filter(|pair| pair.new.is_none())
        .and_then(|pair| pair.old)
        .map(|module| old_index.module_path(module.0));
    let title = match (current, current_removed) {
        (Some(module), _) => new_index.module_name(module),
        (None, Some(path)) => path.rsplit('.').next().unwrap_or(path),
        (None, None) => "Poster changes",
    };
    let changes = create_navigation_changes(loaded, &matching, range, current_removed);
    // Writing into a `String` never returns an error.
    let _ = write_page_start(output, title, theme, DIFF_STYLESHEET);
    let _ = write_navigation(output, new_index, current, Some(&changes));
    output.push_str("<main>\n");
    output.push_str(&content);
    let _ = write_page_end(output);
    Ok(())
}
