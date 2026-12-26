//! Contains `Cache`, which reads and writes the file summaries and the rendered posters
//! in the cache directory.
//!
//! The summaries for files on disk are valid for a file size and modification time. The
//! summaries for files in a git commit are keyed by the blob ID and the path, because the
//! content of a blob never changes.
//!
//! The cache directory is `.presmod_cache/` next to `pyproject.toml`, unless the
//! `cache-dir` setting changes it. As in the Ruff cache, it contains a gitignore file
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

use crate::layout::ProjectFile;
use crate::summaries::FileSummary;

/// The name of the file with the file summaries, in the version directory.
const SUMMARIES_FILE_NAME: &str = "summaries.json";

/// The name of the file with the summaries for files in git commits, in the version
/// directory.
const BLOB_SUMMARIES_FILE_NAME: &str = "blobs.json";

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

/// A table with cache entries, which is stored in one file.
struct EntryTable<E> {
    /// The entries by key, as the cache file contained them.
    entries: HashMap<String, E>,
    /// The keys that the command used, so that `save` can drop the other entries.
    used_keys: HashSet<String>,
    /// Whether an entry was stored since the table was read.
    changed: bool,
}

impl<E: Serialize + for<'d> Deserialize<'d>> EntryTable<E> {
    /// Reads the table from `path`. A file that cannot be read or parsed gives an empty
    /// table.
    fn read(path: &Path) -> EntryTable<E> {
        let entries = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        EntryTable {
            entries,
            used_keys: HashSet::new(),
            changed: false,
        }
    }

    /// Returns the entry for `key` and marks the key as used.
    fn find(&mut self, key: String) -> Option<&E> {
        let entry = self.entries.get(&key);
        self.used_keys.insert(key);
        entry
    }

    /// Stores `entry` for `key`.
    fn store(&mut self, key: String, entry: E) {
        self.used_keys.insert(key.clone());
        self.entries.insert(key, entry);
        self.changed = true;
    }

    /// Drops the entries that the command did not use and returns whether the table
    /// must be written.
    fn retain_used(&mut self) -> bool {
        let count = self.entries.len();
        let used_keys = &self.used_keys;
        self.entries.retain(|key, _| used_keys.contains(key));
        self.changed || self.entries.len() != count
    }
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
    /// The summaries for files on disk, by path.
    summaries: EntryTable<SummaryEntry>,
    /// The summaries for files in git commits, by blob ID and path.
    blob_summaries: EntryTable<FileSummary>,
}

impl Cache {
    /// Opens the cache in `cache_directory` and reads the file summaries.
    pub fn open(cache_directory: &Path) -> Cache {
        let directory = cache_directory.join(env!("CARGO_PKG_VERSION"));
        Cache {
            summaries: EntryTable::read(&directory.join(SUMMARIES_FILE_NAME)),
            blob_summaries: EntryTable::read(&directory.join(BLOB_SUMMARIES_FILE_NAME)),
            directory: Some(directory),
            root: cache_directory.to_path_buf(),
        }
    }

    /// Returns a cache that stores nothing, for `--no-cache`.
    pub fn disabled() -> Cache {
        Cache {
            directory: None,
            root: PathBuf::new(),
            summaries: EntryTable::read(Path::new("")),
            blob_summaries: EntryTable::read(Path::new("")),
        }
    }

    /// Returns the cached summary for a file, if the file size and modification time
    /// are the same as when the summary was stored.
    pub fn find_summary(&mut self, file: &ProjectFile) -> Option<FileSummary> {
        let entry = self.summaries.find(file.path.clone())?;
        (entry.size == file.size && entry.modified == file.modified).then(|| entry.summary.clone())
    }

    /// Stores the summary for a file.
    pub fn store_summary(&mut self, file: &ProjectFile, summary: &FileSummary) {
        if self.directory.is_none() {
            return;
        }
        let entry = SummaryEntry {
            size: file.size,
            modified: file.modified,
            summary: summary.clone(),
        };
        self.summaries.store(file.path.clone(), entry);
    }

    /// Returns the cached summary for the file at `path` with the git blob ID `blob`.
    pub fn find_blob_summary(&mut self, path: &str, blob: &str) -> Option<FileSummary> {
        self.blob_summaries
            .find(create_blob_key(path, blob))
            .cloned()
    }

    /// Stores the summary for the file at `path` with the git blob ID `blob`.
    pub fn store_blob_summary(&mut self, path: &str, blob: &str, summary: &FileSummary) {
        if self.directory.is_some() {
            let key = create_blob_key(path, blob);
            self.blob_summaries.store(key, summary.clone());
        }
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
        if self.summaries.retain_used() {
            self.prepare_directory(directory)?;
            write_table(&directory.join(SUMMARIES_FILE_NAME), &self.summaries)?;
        }
        if self.blob_summaries.retain_used() {
            self.prepare_directory(directory)?;
            let path = directory.join(BLOB_SUMMARIES_FILE_NAME);
            write_table(&path, &self.blob_summaries)?;
        }
        Ok(())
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

/// Returns the key for the summary of the file at `path` with the git blob ID `blob`.
fn create_blob_key(path: &str, blob: &str) -> String {
    format!("{blob} {path}")
}

/// Writes the entries in `table` to `path`.
fn write_table<E: Serialize>(path: &Path, table: &EntryTable<E>) -> io::Result<()> {
    let bytes = serde_json::to_vec(&table.entries).map_err(io::Error::other)?;
    fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    //! Shows how the cache stores summaries and rendered output, and when it reuses them.
    use super::{Cache, RenderedKind};
    use crate::layout::ProjectFile;
    use crate::summaries::{AllItems, CInterface, FileSummary, TestModule};
    use std::fs;

    fn summary(text: &str) -> FileSummary {
        FileSummary {
            docstring_summary: Some(text.to_owned()),
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        }
    }

    fn file(path: &str, size: u64) -> ProjectFile {
        ProjectFile {
            path: path.to_owned(),
            size,
            modified: 1_700_000_000_000_000_000_000,
        }
    }

    /// A file summary is found again only for the same file size, and unused summaries are dropped on save.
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

    /// A summary table without the field `test_module` is ignored, so `presmod` reads the files again.
    #[test]
    fn summaries_without_a_required_field_are_not_reused() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(".presmod_cache");
        let mut cache = Cache::open(&root);
        cache.store_summary(&file("a.rs", 1), &summary("A."));
        cache.save().unwrap();
        let path = cache.directory.unwrap().join("summaries.json");
        let table = fs::read_to_string(&path).unwrap();
        let old_table = table.replace(",\"test_module\":\"Absent\"", "");
        assert_ne!(old_table, table);
        fs::write(&path, old_table).unwrap();

        let mut cache = Cache::open(&root);
        assert_eq!(cache.find_summary(&file("a.rs", 1)), None);
    }

    /// A blob summary is found only for the same path and blob hash.
    #[test]
    fn blob_summaries_need_the_same_blob_and_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(".presmod_cache");
        let mut cache = Cache::open(&root);
        cache.store_blob_summary("a.py", "1234", &summary("A."));
        cache.store_blob_summary("b.py", "5678", &summary("B."));
        cache.save().unwrap();

        let mut cache = Cache::open(&root);
        assert_eq!(cache.find_blob_summary("a.py", "1234"), Some(summary("A.")));
        assert_eq!(cache.find_blob_summary("c.py", "1234"), None);
        // The summary for `b.py` was not used, so `save` drops it.
        cache.save().unwrap();
        let mut cache = Cache::open(&root);
        assert_eq!(cache.find_blob_summary("b.py", "5678"), None);
        cache.save().unwrap();
    }

    /// A rendered output is found only for the same kind, name and input hash.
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

    /// A disabled cache returns no stored summaries or rendered output.
    #[test]
    fn a_disabled_cache_stores_nothing() {
        let mut cache = Cache::disabled();
        cache.store_summary(&file("a.py", 1), &summary("A."));
        assert_eq!(cache.find_summary(&file("a.py", 1)), None);
        cache.store_blob_summary("a.py", "1234", &summary("A."));
        assert_eq!(cache.find_blob_summary("a.py", "1234"), None);
        cache.store_rendered(RenderedKind::Markdown, "demo", 1, "text");
        assert_eq!(cache.find_rendered(RenderedKind::Markdown, "demo", 1), None);
        cache.save().unwrap();
    }

    /// Saving a cache at an unwritable path returns an error, and the cache finds no rendered output.
    #[test]
    fn an_unwritable_cache_is_skipped() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("file");
        fs::write(&blocker, "").unwrap();
        let mut cache = Cache::open(&blocker);
        cache.store_summary(&file("a.py", 1), &summary("A."));
        assert!(cache.save().is_err());
        let mut cache = Cache::open(&blocker);
        cache.store_blob_summary("a.py", "1234", &summary("A."));
        assert!(cache.save().is_err());
        cache.store_rendered(RenderedKind::Markdown, "demo", 1, "text");
        assert_eq!(cache.find_rendered(RenderedKind::Markdown, "demo", 1), None);
    }
}
