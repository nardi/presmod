//! Contains `Language`, the programming language of a project, and `detect_languages`,
//! which reads the languages from the project files in a directory.
//!
//! The language selects the frontend that reads the source files and the project file
//! that contains the settings. All code after the frontends works on the posters and the
//! project index, which do not depend on the language, so this module is the one place
//! that lists the languages and their file names.

use std::borrow::Cow;
use std::path::Path;

/// A programming language that `presmod` reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    /// Python, with the settings in `pyproject.toml`.
    Python,
    /// Rust, with the settings in `Cargo.toml`.
    Rust,
    /// C and C++, with the settings in the settings file only.
    Cpp,
}

impl Language {
    /// All languages, in the order in which `presmod` lists them.
    pub const ALL: [Language; 3] = [Language::Python, Language::Rust, Language::Cpp];

    /// Returns the name of the language, as in "Rust".
    pub const fn name(self) -> &'static str {
        match self {
            Language::Python => "Python",
            Language::Rust => "Rust",
            Language::Cpp => "C/C++",
        }
    }

    /// Returns the lowercase name that selects the language on the command line, as in
    /// "rust".
    pub const fn identifier(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Rust => "rust",
            Language::Cpp => "cpp",
        }
    }

    /// Returns the language with the lowercase name `identifier`, or `None` if no
    /// language has that name.
    pub fn from_identifier(identifier: &str) -> Option<Language> {
        Language::ALL
            .into_iter()
            .find(|language| language.identifier() == identifier)
    }

    /// Returns the name of the project file that contains the settings. `presmod.toml` can
    /// contain them as well, as `merge_settings_file` describes.
    ///
    /// C/C++ has no project file that every project has. Its settings are in
    /// `presmod.toml` only, so the name is the name of that file.
    pub const fn project_file_name(self) -> &'static str {
        match self {
            Language::Python => "pyproject.toml",
            Language::Rust => "Cargo.toml",
            Language::Cpp => SETTINGS_FILE_NAME,
        }
    }

    /// Returns the glob patterns that the linter excludes when the settings have no
    /// `exclude` list. The patterns match directories with build output and code from
    /// other projects.
    pub const fn default_lint_excludes(self) -> &'static [&'static str] {
        match self {
            Language::Cpp => &[
                "build*/**",
                "cmake-build-*/**",
                "third_party/**",
                "vendor/**",
                "external/**",
                "extern/**",
                "subprojects/**",
                "**/_deps/**",
            ],
            Language::Python | Language::Rust => &[],
        }
    }

    /// Returns whether the language has a project file of its own, which selects the
    /// language when it is the only project file in the directory.
    pub const fn has_project_file(self) -> bool {
        !matches!(self, Language::Cpp)
    }

    /// Returns the file extensions of the source files, without the dot.
    ///
    /// Python projects contain Cython files next to the `.py` files. A `.pyx` file is a
    /// source module, and a `.pxd` or `.pyi` file is the declaration or stub companion of
    /// the module with the same name. In a C/C++ project, a header is the interface of a
    /// module and an implementation file is its companion.
    pub const fn source_extensions(self) -> &'static [&'static str] {
        match self {
            Language::Python => &["py", "pyx", "pxd", "pyi"],
            Language::Rust => &["rs"],
            Language::Cpp => &["h", "hh", "hpp", "hxx", "c", "cc", "cpp", "cxx"],
        }
    }

    /// Returns the language whose source files have the extension of `path`, or `None`
    /// if no language uses that extension.
    pub fn from_path(path: &str) -> Option<Language> {
        let extension = Path::new(path).extension()?.to_str()?;
        Language::ALL
            .into_iter()
            .find(|language| language.source_extensions().contains(&extension))
    }

    /// Returns the language with the code fence tag `tag`, or `None` if no language uses
    /// that tag.
    pub fn from_code_fence_tag(tag: &str) -> Option<Language> {
        if tag == "cython" {
            return Some(Language::Python);
        }
        Language::ALL
            .into_iter()
            .find(|language| tag == language.code_fence_tag())
    }

    /// Returns the language tag of a fenced code block.
    pub const fn code_fence_tag(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Rust => "rust",
            Language::Cpp => "cpp",
        }
    }

    /// Returns the text that separates the parts of a module path in the language.
    pub const fn path_separator(self) -> &'static str {
        match self {
            Language::Python => ".",
            Language::Rust | Language::Cpp => "::",
        }
    }

    /// Returns the name of the table with the settings, as written in the project file.
    pub const fn settings_table_name(self) -> &'static str {
        match self {
            Language::Python => "[tool.presmod]",
            Language::Rust => "[package.metadata.presmod]",
            Language::Cpp => "[cpp]",
        }
    }

    /// Returns the term for the module docs in the language, as in "`//!` comments".
    pub const fn module_docs_term(self) -> &'static str {
        match self {
            Language::Python => "docstring",
            Language::Rust => "`//!` comments",
            Language::Cpp => "comment block above the first declaration",
        }
    }

    /// Returns the term for the docs of an item or a test in the language, as in
    /// "`///` comments".
    pub const fn item_docs_term(self) -> &'static str {
        match self {
            Language::Python => "docstring",
            Language::Rust => "`///` comments",
            Language::Cpp => "comment block",
        }
    }

    /// Returns the term for the test module of a source module in the language, as in
    /// "test file".
    pub const fn test_module_term(self) -> &'static str {
        match self {
            Language::Python => "test file",
            Language::Rust => "`tests` module",
            Language::Cpp => "test file",
        }
    }

    /// Returns the term for the public interface of a module in the language, as in
    /// "`__all__`".
    pub const fn interface_term(self) -> &'static str {
        match self {
            Language::Python => "`__all__`",
            Language::Rust | Language::Cpp => "interface",
        }
    }

    /// Returns `module_path`, which uses `.` as separator internally, with the separator
    /// of the language.
    pub fn format_module_path(self, module_path: &str) -> String {
        module_path.replace('.', self.path_separator())
    }

    /// Returns `path`, in the syntax of the language, as a path with `.` as separator.
    ///
    /// A Python path is returned as it is. A Rust path can use `::` or `.` as separator.
    /// It can start with `crate`, which is replaced by `package`. It can also start with
    /// `self` or with one or more `super`, which are relative to `module_path`. A Rust
    /// path that starts with `::` or a dot, or a relative path without `module_path`,
    /// returns `None`.
    pub fn parse_module_path<'t>(
        self,
        path: &'t str,
        package: &str,
        module_path: Option<&str>,
    ) -> Option<Cow<'t, str>> {
        if self == Language::Python {
            return Some(Cow::Borrowed(path));
        }
        if path.starts_with(['.', ':']) {
            return None;
        }
        let path = path.replace("::", ".");
        let parts: Vec<&str> = path.split('.').collect();
        let super_count = parts.iter().take_while(|part| **part == "super").count();
        let (base, rest) = match parts[0] {
            "crate" => (package, &parts[1..]),
            "self" => (module_path?, &parts[1..]),
            "super" => {
                let mut base = module_path?;
                for _ in 0..super_count {
                    base = base.rsplit_once('.')?.0;
                }
                (base, &parts[super_count..])
            }
            _ => return Some(Cow::Owned(path)),
        };
        let mut result = base.to_owned();
        for part in rest {
            result.push('.');
            result.push_str(part);
        }
        Some(Cow::Owned(result))
    }
}

/// An error in the detection of the language.
#[derive(Debug, PartialEq, Eq)]
pub enum LanguageError {
    /// The directory has more than one project file, and no project file has a `presmod`
    /// settings table.
    Ambiguous,
    /// The directory has a `presmod` settings table for more than one language, and the
    /// caller reads only one language.
    Multiple,
}

/// The name of the optional settings file that can contain the settings of any language.
pub const SETTINGS_FILE_NAME: &str = "presmod.toml";

/// The names of the build files that select C/C++ for a directory without another
/// project file.
pub const CPP_BUILD_FILES: [&str; 5] = [
    "CMakeLists.txt",
    "meson.build",
    "compile_commands.json",
    "Makefile",
    "configure.ac",
];

/// Returns whether a project file contains the table with the `presmod` settings.
pub(crate) fn has_settings_table(language: Language, text: &str) -> bool {
    let Ok(table) = text.parse::<toml::Table>() else {
        return false;
    };
    match language {
        Language::Python => table
            .get("tool")
            .and_then(|tool| tool.get("presmod"))
            .is_some(),
        // The settings of this language are in the settings file only.
        Language::Cpp => false,
        Language::Rust => ["package", "workspace"].iter().any(|section| {
            table
                .get(*section)
                .and_then(|section| section.get("metadata"))
                .and_then(|metadata| metadata.get("presmod"))
                .is_some()
        }),
    }
}

/// Returns whether the text of the settings file contains the table of `language`, which
/// is named with the identifier of the language. The file name is `SETTINGS_FILE_NAME`.
pub fn has_settings_file_table(language: Language, text: &str) -> bool {
    text.parse::<toml::Table>()
        .is_ok_and(|table| table.contains_key(language.identifier()))
}

/// Returns the languages of a project that has the project files `project_files`, given
/// as pairs of a language and the text of its project file, in the order of
/// `Language::ALL`. The list is empty if there is no project file.
///
/// A language is selected when its project file has a `presmod` settings table, or when
/// `presmod_file`, the text of the settings file, has the table of the language. A lone
/// project file selects its language without a table. When there is more than one project
/// file, only the languages with a table are the result. This lets a Rust project that a
/// build tool packages for Python have a `pyproject.toml` without settings. When no
/// language has a table, the languages are ambiguous.
///
/// C/C++ has no project file. It is selected by its table in the settings file. It is also
/// selected when `has_build_file` is true and no other language is selected, which lets a
/// standalone C/C++ project work without settings.
pub fn choose_languages(
    project_files: &[(Language, &str)],
    presmod_file: Option<&str>,
    has_build_file: bool,
) -> Result<Vec<Language>, LanguageError> {
    let has_table = |language: Language| {
        presmod_file.is_some_and(|text| has_settings_file_table(language, text))
            || project_files.iter().any(|(candidate, text)| {
                *candidate == language && has_settings_table(language, text)
            })
    };
    let mut selected: Vec<Language> = Language::ALL
        .into_iter()
        .filter(|language| {
            has_table(*language) || (project_files.len() == 1 && project_files[0].0 == *language)
        })
        .collect();
    if selected.is_empty() && project_files.len() > 1 {
        return Err(LanguageError::Ambiguous);
    }
    if selected.is_empty() && project_files.is_empty() && has_build_file {
        selected.push(Language::Cpp);
    }
    Ok(selected)
}

/// Returns the languages of the project in `directory`, as `choose_languages` describes.
/// The list is empty if the directory has no project file.
pub fn detect_languages(directory: &Path) -> Result<Vec<Language>, LanguageError> {
    let texts: Vec<(Language, String)> = Language::ALL
        .into_iter()
        .filter(|language| language.has_project_file())
        .filter_map(|language| {
            let path = directory.join(language.project_file_name());
            path.is_file()
                .then(|| (language, std::fs::read_to_string(path).unwrap_or_default()))
        })
        .collect();
    let project_files: Vec<(Language, &str)> = texts
        .iter()
        .map(|(language, text)| (*language, text.as_str()))
        .collect();
    let presmod_file = std::fs::read_to_string(directory.join(SETTINGS_FILE_NAME)).ok();
    choose_languages(
        &project_files,
        presmod_file.as_deref(),
        has_cpp_build_file(directory),
    )
}

/// Returns whether `directory` contains a file that is named in `CPP_BUILD_FILES`.
pub fn has_cpp_build_file(directory: &Path) -> bool {
    CPP_BUILD_FILES
        .iter()
        .any(|name| directory.join(name).is_file())
}

/// Returns the language of the project in `directory`, or `None` if the directory has no
/// project file.
///
/// The directory must have the settings of one language only, as `detect_languages`
/// describes.
pub fn detect_language(directory: &Path) -> Result<Option<Language>, LanguageError> {
    match detect_languages(directory)?.as_slice() {
        [] => Ok(None),
        [language] => Ok(Some(*language)),
        _ => Err(LanguageError::Multiple),
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the project language is detected and how each language formats its names.
    use super::{
        CPP_BUILD_FILES, Language, LanguageError, SETTINGS_FILE_NAME, choose_languages,
        detect_language, detect_languages, has_cpp_build_file, has_settings_file_table,
        has_settings_table,
    };
    use std::borrow::Cow;

    /// Writes the project files in a new directory and returns the detected language.
    fn detect_with(files: &[(&str, &str)]) -> Result<Option<Language>, LanguageError> {
        let directory = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(directory.path().join(name), text).unwrap();
        }
        detect_language(directory.path())
    }

    /// `detect_language` returns the language of the only project file, or `None` without a project file.
    #[test]
    fn one_project_file_sets_the_language() {
        assert_eq!(detect_with(&[]), Ok(None));
        assert_eq!(
            detect_with(&[("pyproject.toml", "")]),
            Ok(Some(Language::Python))
        );
        assert_eq!(detect_with(&[("Cargo.toml", "")]), Ok(Some(Language::Rust)));
    }

    /// The settings table in one project file decides the language, a directory with neither table is ambiguous, and a directory with both tables has more than one language.
    #[test]
    fn the_settings_table_decides_between_two_project_files() {
        let rust_table = "[workspace.metadata.presmod]\n";
        assert_eq!(
            detect_with(&[("pyproject.toml", ""), ("Cargo.toml", rust_table)]),
            Ok(Some(Language::Rust))
        );
        assert_eq!(
            detect_with(&[("pyproject.toml", "[tool.presmod]\n"), ("Cargo.toml", "")]),
            Ok(Some(Language::Python))
        );
        assert_eq!(
            detect_with(&[("pyproject.toml", ""), ("Cargo.toml", "")]),
            Err(LanguageError::Ambiguous)
        );
        assert_eq!(
            detect_with(&[
                ("pyproject.toml", "[tool.presmod]\n"),
                ("Cargo.toml", "[package.metadata.presmod]\n")
            ]),
            Err(LanguageError::Multiple)
        );
    }

    /// `choose_languages` selects from the text of the project files without a file system.
    #[test]
    fn project_file_texts_select_the_languages() {
        let table = "[workspace.metadata.presmod]\n";
        let files = [(Language::Python, ""), (Language::Rust, table)];
        assert_eq!(
            choose_languages(&files, None, false),
            Ok(vec![Language::Rust])
        );
        assert_eq!(
            choose_languages(&files[..1], None, false),
            Ok(vec![Language::Python])
        );
        assert_eq!(choose_languages(&[], None, false), Ok(Vec::new()));
    }

    /// `has_settings_file_table` is true for the table of a language, and `SETTINGS_FILE_NAME`
    /// is the name of the file with the table.
    #[test]
    fn the_settings_file_has_a_table_for_each_language() {
        assert_eq!(SETTINGS_FILE_NAME, "presmod.toml");
        assert!(has_settings_file_table(Language::Rust, "[rust]\n"));
        assert!(!has_settings_file_table(Language::Python, "[rust]\n"));
        assert!(!has_settings_file_table(Language::Rust, "[rust\n"));
    }

    /// A table in `presmod.toml` selects its language, with or without a project file.
    #[test]
    fn a_table_in_the_settings_file_selects_a_language() {
        let python = (Language::Python, "");
        let rust = (Language::Rust, "");
        let file = Some("[rust.lint]\ninclude = []\n");
        assert_eq!(
            choose_languages(&[python, rust], file, false),
            Ok(vec![Language::Rust])
        );
        assert_eq!(choose_languages(&[], file, false), Ok(vec![Language::Rust]));
        assert_eq!(
            choose_languages(&[python], file, false),
            Ok(vec![Language::Python, Language::Rust])
        );
        assert_eq!(
            choose_languages(&[python, rust], Some("[unrelated]\n"), false),
            Err(LanguageError::Ambiguous)
        );
        assert_eq!(
            choose_languages(&[python, rust], Some("[rust\n"), false),
            Err(LanguageError::Ambiguous)
        );
    }

    /// A build file selects C/C++ when no other language is selected, and a `[cpp]` table
    /// selects it next to another language.
    #[test]
    fn a_build_file_selects_cpp_without_another_language() {
        assert_eq!(choose_languages(&[], None, true), Ok(vec![Language::Cpp]));
        assert_eq!(choose_languages(&[], None, false), Ok(Vec::new()));
        let rust = (Language::Rust, "");
        assert_eq!(
            choose_languages(&[rust], None, true),
            Ok(vec![Language::Rust])
        );
        assert_eq!(
            choose_languages(&[rust], Some("[cpp]\n"), false),
            Ok(vec![Language::Rust, Language::Cpp])
        );
        let directory = tempfile::tempdir().unwrap();
        assert!(!has_cpp_build_file(directory.path()));
        std::fs::write(directory.path().join("meson.build"), "").unwrap();
        assert!(has_cpp_build_file(directory.path()));
        assert_eq!(detect_languages(directory.path()), Ok(vec![Language::Cpp]));
    }

    /// C/C++ has no project file, so its settings are in `presmod.toml`.
    #[test]
    fn cpp_has_no_project_file() {
        assert!(!Language::Cpp.has_project_file());
        assert!(Language::Python.has_project_file());
        assert_eq!(Language::Cpp.project_file_name(), SETTINGS_FILE_NAME);
        assert_eq!(Language::Cpp.name(), "C/C++");
        assert_eq!(Language::from_identifier("cpp"), Some(Language::Cpp));
        assert_eq!(Language::from_path("src/a.hpp"), Some(Language::Cpp));
        assert_eq!(Language::from_code_fence_tag("cpp"), Some(Language::Cpp));
        assert_eq!(Language::Cpp.format_module_path("a.b"), "a::b");
        assert!(Language::Cpp.default_lint_excludes().contains(&"build*/**"));
        assert!(Language::Rust.default_lint_excludes().is_empty());
    }

    /// `detect_languages` returns every language whose project file has a settings table.
    #[test]
    fn every_settings_table_selects_a_language() {
        let detect = |files: &[(&str, &str)]| {
            let directory = tempfile::tempdir().unwrap();
            for (name, text) in files {
                std::fs::write(directory.path().join(name), text).unwrap();
            }
            detect_languages(directory.path())
        };
        let python_table = "[tool.presmod]\n";
        let rust_table = "[package.metadata.presmod]\n";
        assert_eq!(
            detect(&[("pyproject.toml", python_table), ("Cargo.toml", rust_table)]),
            Ok(vec![Language::Python, Language::Rust])
        );
        assert_eq!(
            detect(&[("pyproject.toml", ""), ("Cargo.toml", rust_table)]),
            Ok(vec![Language::Rust])
        );
        assert_eq!(detect(&[]), Ok(Vec::new()));
        assert_eq!(
            detect(&[("pyproject.toml", ""), ("Cargo.toml", "")]),
            Err(LanguageError::Ambiguous)
        );
    }

    /// A project file that is not valid TOML has no settings table, so the other project file decides.
    #[test]
    fn an_invalid_project_file_has_no_settings_table() {
        let rust_table = "[package.metadata.presmod]\n";
        assert_eq!(
            detect_with(&[
                ("pyproject.toml", "[tool.presmod\n"),
                ("Cargo.toml", rust_table)
            ]),
            Ok(Some(Language::Rust))
        );
    }

    /// Each `Language` gives its code fence tag, source extension, settings table name and module path format.
    #[test]
    fn each_language_has_its_own_names() {
        assert_eq!(Language::Rust.code_fence_tag(), "rust");
        assert_eq!(
            Language::Python.source_extensions(),
            ["py", "pyx", "pxd", "pyi"]
        );
        assert_eq!(Language::Python.settings_table_name(), "[tool.presmod]");
        assert_eq!(
            Language::Rust.settings_table_name(),
            "[package.metadata.presmod]"
        );
        assert_eq!(Language::Rust.format_module_path("a.b"), "a::b");
        assert_eq!(Language::Python.format_module_path("a.b"), "a.b");
        let parse = |path, module_path| {
            Language::Rust
                .parse_module_path(path, "demo", module_path)
                .map(Cow::into_owned)
        };
        assert_eq!(parse("demo::a::b", None).as_deref(), Some("demo.a.b"));
        assert_eq!(parse("demo.a", None).as_deref(), Some("demo.a"));
        assert_eq!(parse("crate::a", None).as_deref(), Some("demo.a"));
        assert_eq!(parse("crate", None).as_deref(), Some("demo"));
        assert_eq!(
            parse("self::f", Some("demo.a")).as_deref(),
            Some("demo.a.f")
        );
        assert_eq!(parse("super::b", Some("demo.a")).as_deref(), Some("demo.b"));
        assert_eq!(parse("super", Some("demo.a")).as_deref(), Some("demo"));
        assert_eq!(
            parse("super::super::c", Some("demo.a.b")).as_deref(),
            Some("demo.c")
        );
        assert_eq!(parse("super::b", Some("demo")), None);
        assert_eq!(parse("self::f", None), None);
        assert_eq!(parse("::std::fmt", None), None);
        assert_eq!(parse(".a", None), None);
        assert_eq!(
            Language::Python.parse_module_path("a::b", "demo", None),
            Some(Cow::Borrowed("a::b"))
        );
        assert_eq!(Language::Python.name(), "Python");
        assert_eq!(Language::Rust.name(), "Rust");
    }

    /// A path or a code fence tag selects a language only when a language uses its extension or tag.
    #[test]
    fn paths_and_tags_select_a_language() {
        assert_eq!(Language::from_path("src/a.py"), Some(Language::Python));
        assert_eq!(Language::from_path("src/a.pyx"), Some(Language::Python));
        assert_eq!(Language::from_path("src/a.pxd"), Some(Language::Python));
        assert_eq!(Language::from_path("src/a.pyi"), Some(Language::Python));
        assert_eq!(Language::from_path("src/a.rs"), Some(Language::Rust));
        assert_eq!(Language::from_path("README.md"), None);
        assert_eq!(Language::from_path("Makefile"), None);
        assert_eq!(
            Language::from_code_fence_tag("python"),
            Some(Language::Python)
        );
        assert_eq!(Language::from_code_fence_tag("rust"), Some(Language::Rust));
        assert_eq!(
            Language::from_code_fence_tag("cython"),
            Some(Language::Python)
        );
        assert_eq!(Language::from_code_fence_tag("diff"), None);
        for language in Language::ALL {
            assert_eq!(
                Language::from_identifier(language.identifier()),
                Some(language)
            );
        }
        assert_eq!(Language::from_identifier("Rust"), None);
    }

    /// Each name in `CPP_BUILD_FILES` selects C/C++ when the file is in the directory.
    #[test]
    fn every_build_file_selects_cpp() {
        for name in CPP_BUILD_FILES {
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(directory.path().join(name), "").unwrap();
            assert_eq!(detect_languages(directory.path()), Ok(vec![Language::Cpp]));
        }
    }

    /// Each language has a term for its module docs and its item docs, and C/C++ has no
    /// settings table in a project file.
    #[test]
    fn each_language_names_its_docs() {
        assert_eq!(Language::Python.module_docs_term(), "docstring");
        assert_eq!(Language::Rust.module_docs_term(), "`//!` comments");
        assert_eq!(
            Language::Cpp.module_docs_term(),
            "comment block above the first declaration"
        );
        assert_eq!(Language::Python.item_docs_term(), "docstring");
        assert_eq!(Language::Rust.item_docs_term(), "`///` comments");
        assert_eq!(Language::Cpp.item_docs_term(), "comment block");
        assert!(!has_settings_table(Language::Cpp, "[cpp]\n"));
        assert!(!has_settings_table(Language::Python, "["));
    }
}
