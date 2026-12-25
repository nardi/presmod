//! Contains `render_poster`, which returns the rendered poster of a module from the cache
//! or creates it, and `create_poster_markdown`, which creates the poster and its markdown
//! for a parsed module.
//!
//! The commands and the diff pages both render posters, so these functions are not in
//! `commands.rs`.

use xxhash_rust::xxh3::Xxh3;

use crate::cache::RenderedKind;
use crate::command_error::CommandError;
use crate::html::{PageTheme, write_page_html, write_poster_html};
use crate::index::ModuleId;
use crate::markdown::write_poster_markdown;
use crate::poster_model::Poster;
use crate::posters::{PosterInputs, create_poster};
use crate::project::{DiskReader, Project};
use crate::project_loading::LoadedProject;
use crate::violations::ViolationSink;

/// Returns the rendered poster for a module, from the cache or newly rendered.
///
/// The theme applies only to `RenderedKind::Page`. Each new rendering is stored in the
/// cache, unless a file comes from standard input.
pub fn render_poster(
    loaded: &mut LoadedProject,
    module: ModuleId,
    kind: RenderedKind,
    theme: PageTheme,
) -> Result<String, CommandError> {
    let module_path = loaded.project.index.module_path(module).to_owned();
    let entry_hash = loaded.input_hash.map(|input_hash| {
        let mut hasher = Xxh3::new();
        hasher.update(&input_hash.to_le_bytes());
        hasher.update(&[kind as u8, theme as u8]);
        hasher.digest()
    });
    if let Some(entry_hash) = entry_hash
        && let Some(content) = loaded.cache.find_rendered(kind, &module_path, entry_hash)
    {
        return Ok(content);
    }
    // The reader cannot borrow the project root from the project that it parses into.
    let project_root = loaded.project.settings.project_root.clone();
    let mut reader = DiskReader {
        project_root: &project_root,
        override_file: loaded.override_file.clone(),
    };
    loaded.project.parse_module(module, &mut reader)?;
    let content = write_poster_output(&loaded.project, module, kind, theme)?;
    if let Some(entry_hash) = entry_hash {
        loaded
            .cache
            .store_rendered(kind, &module_path, entry_hash, &content);
    }
    Ok(content)
}

/// Creates the poster for a parsed module and returns it with its markdown.
pub(crate) fn create_poster_markdown(
    project: &Project,
    module: ModuleId,
) -> Result<(Poster<'_>, String), CommandError> {
    let index = &project.index;
    let lint = &project.settings.lint;
    let module_levels = lint.levels_for(index.module_file(module))?;
    let test_file = index.test_file(module);
    let test_levels = match test_file {
        Some(test_file) => lint.levels_for(&index.layout.test_files[test_file].path)?,
        None => module_levels,
    };
    let mut sink = ViolationSink::new(module_levels, test_levels);
    let inputs = PosterInputs {
        index,
        project_root: &project.settings.project_root,
        module,
        // `parse_module` parses the source module and the test file before this call.
        source: project
            .module_source(module)
            .expect("The source module is parsed."),
        test_source: test_file.and_then(|test_file| project.test_source(test_file)),
        coverage: None,
    };
    let poster = create_poster(&inputs, &mut sink);
    let mut markdown = String::new();
    // Writing into a `String` never returns an error.
    let _ = write_poster_markdown(&mut markdown, index, &poster, &mut sink);
    Ok((poster, markdown))
}

/// Creates the poster for a parsed module and writes it in the form for `kind`.
pub(crate) fn write_poster_output(
    project: &Project,
    module: ModuleId,
    kind: RenderedKind,
    theme: PageTheme,
) -> Result<String, CommandError> {
    let index = &project.index;
    let (poster, markdown) = create_poster_markdown(project, module)?;
    let mut output = String::new();
    match kind {
        RenderedKind::Markdown => return Ok(markdown),
        RenderedKind::Fragment => {
            let _ = write_poster_html(&mut output, index, &poster, &markdown);
        }
        RenderedKind::Page => {
            let _ = write_page_html(&mut output, index, &poster, &markdown, theme);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    //! Shows how a poster is created, rendered and stored in the cache.
    use std::path::Path;

    use super::{create_poster_markdown, render_poster, write_poster_output};
    use crate::cache::RenderedKind;
    use crate::html::PageTheme;
    use crate::project_loading::{LoadOptions, load_project};
    use crate::project_testing::{DEMO_FILES, load_memory_project, write_project_directory};

    /// The markdown form has no HTML, and the fragment and page forms contain it.
    #[test]
    fn a_poster_is_written_in_each_form() {
        let project = load_memory_project(DEMO_FILES);
        let module = project.index.find_module("demo.tokens").unwrap();
        let markdown =
            write_poster_output(&project, module, RenderedKind::Markdown, PageTheme::Auto).unwrap();
        assert!(markdown.starts_with("# "), "{markdown}");
        let fragment =
            write_poster_output(&project, module, RenderedKind::Fragment, PageTheme::Auto).unwrap();
        assert!(fragment.contains("<h1"), "{fragment}");
        let page =
            write_poster_output(&project, module, RenderedKind::Page, PageTheme::Auto).unwrap();
        assert!(page.contains("<html"), "{page}");
    }

    /// A poster for a parsed module has a markdown form with the module docstring.
    #[test]
    fn a_poster_has_a_markdown_form_with_the_overview() {
        let project = load_memory_project(DEMO_FILES);
        let module = project.index.find_module("demo.tokens").unwrap();
        let (poster, markdown) = create_poster_markdown(&project, module).unwrap();
        assert_eq!(poster.module, module);
        assert!(poster.overview.is_some());
        assert!(markdown.contains("Splits text into tokens."), "{markdown}");
    }

    /// `render_poster` stores a rendered poster in the cache directory only when it uses the cache.
    #[test]
    fn a_rendered_poster_is_stored_only_when_the_cache_is_on() {
        for uses_cache in [false, true] {
            let directory = write_project_directory(DEMO_FILES);
            let options = LoadOptions {
                current_directory: directory.path(),
                uses_cache,
                override_file: None,
            };
            let mut loaded = load_project(options).unwrap();
            let module = loaded.project.index.find_module("demo.tokens").unwrap();
            let markdown =
                render_poster(&mut loaded, module, RenderedKind::Markdown, PageTheme::Auto)
                    .unwrap();
            assert!(markdown.starts_with("# "), "{markdown}");
            assert_eq!(loaded.project.settings.cache_dir.exists(), uses_cache);
        }
    }

    /// A poster for a file from standard input is not stored in the cache.
    #[test]
    fn a_poster_for_standard_input_is_not_cached() {
        let directory = write_project_directory(DEMO_FILES);
        let options = LoadOptions {
            current_directory: directory.path(),
            uses_cache: true,
            override_file: Some((
                Path::new("src/demo/tokens.py"),
                "\"\"\"Changed.\"\"\"\n".to_owned(),
            )),
        };
        let mut loaded = load_project(options).unwrap();
        let module = loaded.project.index.find_module("demo.tokens").unwrap();
        let markdown =
            render_poster(&mut loaded, module, RenderedKind::Markdown, PageTheme::Auto).unwrap();
        assert!(markdown.contains("Changed."), "{markdown}");
        assert!(!loaded.project.settings.cache_dir.exists());
    }
}
