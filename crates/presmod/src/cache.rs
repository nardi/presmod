//! Contains `Cache`, which reads and writes the file summaries and the rendered posters
//! in the cache directory.
//!
//! The cache directory is `.presmod_cache/` next to `pyproject.toml`, unless the
//! `cache-dir` setting changes it. As in the Ruff cache, it contains a `.gitignore` file
//! with the pattern `*`, a `CACHEDIR.TAG` file and a subdirectory for each `presmod`
//! version, so that two versions never read the entries of each other.
//!
//! The cache is an optimization only. An entry that cannot be read or parsed is a cache
//! miss, and an entry that cannot be written is skipped.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::index::FileSummary;
use crate::layout::ProjectFile;

/// The name of the file with the file summaries, in the version directory.
const SUMMARIES_FILE_NAME: &str = "summaries.json";

/// The name of the directory with the rendered posters, in the version directory.
const POSTERS_DIRECTORY_NAME: &str = "posters";

/// The content of `CACHEDIR.TAG`, from the Cache Directory Tagging Specification.
const CACHE_DIRECTORY_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n\
# This file is a cache directory tag created by presmod.\n\
# For information about cache directory tags, see https://bford.info/cachedir/\n";

/// A file summary with the file size and modification time that it is valid for.
#[derive(Serialize, Deserialize)]
struct SummaryEntry {
    /// The file size in bytes.
    size: u64,
    /// The modification time in nanoseconds since the Unix epoch.
    modified: u128,
    /// The summary.
    summary: FileSummary,
}

/// A rendered poster with the hash of its inputs.
#[derive(Serialize, Deserialize)]
struct RenderedEntry {
    /// The hash of all inputs for the rendered output.
    input_hash: u64,
    /// The rendered output.
    content: String,
}

/// The kind of rendered output in a poster entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderedKind {
    /// The poster markdown.
    Markdown,
    /// The HTML fragment.
    Fragment,
    /// The HTML page with the navigation column.
    Page,
}

impl RenderedKind {
    /// Returns the file extension for the entry files of this kind.
    fn extension(self) -> &'static str {
        match self {
            RenderedKind::Markdown => "md.json",
            RenderedKind::Fragment => "fragment.json",
            RenderedKind::Page => "html.json",
        }
    }
}

/// The cache for one command.
pub struct Cache {
    /// The version directory, or `None` when the cache is turned off.
    directory: Option<PathBuf>,
    /// The cache directory that contains the version directory.
    root: PathBuf,
    /// The file summaries by path, as the cache file contained them.
    summaries: HashMap<String, SummaryEntry>,
    /// The paths of the files that the command used, so that `save` can drop the others.
    used_paths: HashSet<String>,
    /// Whether the summaries changed since they were read.
    summaries_changed: bool,
}

impl Cache {
    /// Opens the cache in `cache_directory` and reads the file summaries.
    pub fn open(cache_directory: &Path) -> Cache {
        let directory = cache_directory.join(env!("CARGO_PKG_VERSION"));
        let summaries = fs::read(directory.join(SUMMARIES_FILE_NAME))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Cache {
            directory: Some(directory),
            root: cache_directory.to_path_buf(),
            summaries,
            used_paths: HashSet::new(),
            summaries_changed: false,
        }
    }

    /// Returns a cache that stores nothing, for `--no-cache`.
    pub fn disabled() -> Cache {
        Cache {
            directory: None,
            root: PathBuf::new(),
            summaries: HashMap::new(),
            used_paths: HashSet::new(),
            summaries_changed: false,
        }
    }

    /// Returns the cached summary for a file, if the file size and modification time
    /// are the same as when the summary was stored.
    pub fn find_summary(&mut self, file: &ProjectFile) -> Option<FileSummary> {
        self.used_paths.insert(file.path.clone());
        let entry = self.summaries.get(&file.path)?;
        (entry.size == file.size && entry.modified == file.modified).then(|| entry.summary.clone())
    }

    /// Stores the summary for a file.
    pub fn store_summary(&mut self, file: &ProjectFile, summary: &FileSummary) {
        if self.directory.is_none() {
            return;
        }
        self.used_paths.insert(file.path.clone());
        self.summaries.insert(
            file.path.clone(),
            SummaryEntry {
                size: file.size,
                modified: file.modified,
                summary: summary.clone(),
            },
        );
        self.summaries_changed = true;
    }

    /// Returns the path of the entry file for a rendered poster.
    fn rendered_path(&self, kind: RenderedKind, module_path: &str) -> Option<PathBuf> {
        let directory = self.directory.as_ref()?;
        Some(
            directory
                .join(POSTERS_DIRECTORY_NAME)
                .join(format!("{module_path}.{}", kind.extension())),
        )
    }

    /// Returns the cached output for a poster, if its input hash is `input_hash`.
    pub fn find_rendered(
        &self,
        kind: RenderedKind,
        module_path: &str,
        input_hash: u64,
    ) -> Option<String> {
        let bytes = fs::read(self.rendered_path(kind, module_path)?).ok()?;
        let entry: RenderedEntry = serde_json::from_slice(&bytes).ok()?;
        (entry.input_hash == input_hash).then_some(entry.content)
    }

    /// Stores the output for a poster. A write error leaves the cache without the entry.
    pub fn store_rendered(
        &self,
        kind: RenderedKind,
        module_path: &str,
        input_hash: u64,
        content: &str,
    ) {
        let (Some(directory), Some(path)) =
            (&self.directory, self.rendered_path(kind, module_path))
        else {
            return;
        };
        let entry = RenderedEntry {
            input_hash,
            content: content.to_owned(),
        };
        let _ = self.prepare_directory(directory).and_then(|()| {
            fs::create_dir_all(path.parent().unwrap_or(&path))?;
            fs::write(&path, serde_json::to_vec(&entry).unwrap_or_default())
        });
    }

    /// Writes the file summaries if they changed, without the summaries for files that
    /// the command did not use.
    pub fn save(&mut self) -> io::Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        let used_paths = &self.used_paths;
        let count = self.summaries.len();
        self.summaries.retain(|path, _| used_paths.contains(path));
        if !self.summaries_changed && self.summaries.len() == count {
            return Ok(());
        }
        self.prepare_directory(directory)?;
        let bytes = serde_json::to_vec(&self.summaries).map_err(io::Error::other)?;
        fs::write(directory.join(SUMMARIES_FILE_NAME), bytes)
    }

    /// Creates the cache directory `directory` with `.gitignore` and `CACHEDIR.TAG`, if
    /// it does not exist.
    fn prepare_directory(&self, directory: &Path) -> io::Result<()> {
        if directory.is_dir() {
            return Ok(());
        }
        fs::create_dir_all(directory)?;
        fs::write(self.root.join(".gitignore"), "*\n")?;
        fs::write(self.root.join("CACHEDIR.TAG"), CACHE_DIRECTORY_TAG)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface::AllNames;

    fn summary(text: &str) -> FileSummary {
        FileSummary {
            docstring_summary: Some(text.to_owned()),
            all_names: AllNames::Undeclared,
            definitions: Vec::new(),
            imports: Vec::new(),
            tests: Vec::new(),
        }
    }

    fn file(path: &str, size: u64) -> ProjectFile {
        ProjectFile {
            path: path.to_owned(),
            size,
            modified: 1_700_000_000_000_000_000_000,
        }
    }

    #[test]
    fn summaries_persist_until_the_file_changes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(".presmod_cache");
        let mut cache = Cache::open(&root);
        assert_eq!(cache.find_summary(&file("a.py", 1)), None);
        cache.store_summary(&file("a.py", 1), &summary("A."));
        cache.store_summary(&file("b.py", 1), &summary("B."));
        cache.save().unwrap();
        assert_eq!(fs::read_to_string(root.join(".gitignore")).unwrap(), "*\n");
        assert!(root.join("CACHEDIR.TAG").is_file());

        let mut cache = Cache::open(&root);
        assert_eq!(cache.find_summary(&file("a.py", 1)), Some(summary("A.")));
        assert_eq!(cache.find_summary(&file("a.py", 2)), None);
        // The summary for `b.py` was not used, so `save` drops it.
        cache.save().unwrap();
        let mut cache = Cache::open(&root);
        assert_eq!(cache.find_summary(&file("b.py", 1)), None);
        cache.save().unwrap();
    }

    #[test]
    fn rendered_posters_need_the_same_input_hash() {
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::open(&directory.path().join("cache"));
        cache.store_rendered(RenderedKind::Markdown, "demo.tokens", 7, "# `tokens`");
        cache.store_rendered(RenderedKind::Page, "demo.tokens", 7, "<html>");
        cache.store_rendered(RenderedKind::Fragment, "demo.tokens", 7, "<h1>");
        assert_eq!(
            cache
                .find_rendered(RenderedKind::Markdown, "demo.tokens", 7)
                .as_deref(),
            Some("# `tokens`")
        );
        assert_eq!(
            cache
                .find_rendered(RenderedKind::Page, "demo.tokens", 7)
                .as_deref(),
            Some("<html>")
        );
        assert_eq!(
            cache
                .find_rendered(RenderedKind::Fragment, "demo.tokens", 7)
                .as_deref(),
            Some("<h1>")
        );
        assert_eq!(
            cache.find_rendered(RenderedKind::Markdown, "demo.tokens", 8),
            None
        );
        assert_eq!(
            cache.find_rendered(RenderedKind::Markdown, "demo.parse", 7),
            None
        );
    }

    #[test]
    fn a_disabled_cache_stores_nothing() {
        let mut cache = Cache::disabled();
        cache.store_summary(&file("a.py", 1), &summary("A."));
        assert_eq!(cache.find_summary(&file("a.py", 1)), None);
        cache.store_rendered(RenderedKind::Markdown, "demo", 1, "text");
        assert_eq!(cache.find_rendered(RenderedKind::Markdown, "demo", 1), None);
        cache.save().unwrap();
    }

    #[test]
    fn an_unwritable_cache_is_skipped() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("file");
        fs::write(&blocker, "").unwrap();
        let mut cache = Cache::open(&blocker);
        cache.store_summary(&file("a.py", 1), &summary("A."));
        assert!(cache.save().is_err());
        cache.store_rendered(RenderedKind::Markdown, "demo", 1, "text");
        assert_eq!(cache.find_rendered(RenderedKind::Markdown, "demo", 1), None);
    }
}
