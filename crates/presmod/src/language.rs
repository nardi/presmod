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
    /// JavaScript and TypeScript, with the settings in the settings file only.
    TypeScript,
}

impl Language {
    /// All languages, in the order in which `presmod` lists them.
    pub const ALL: [Language; 4] = [
        Language::Python,
        Language::Rust,
        Language::Cpp,
        Language::TypeScript,
    ];

    /// Returns the name of the language, as in "Rust".
    pub const fn name(self) -> &'static str {
        match self {
            Language::Python => "Python",
            Language::Rust => "Rust",
            Language::Cpp => "C/C++",
            Language::TypeScript => "JavaScript/TypeScript",
        }
    }

    /// Returns the lowercase name that selects the language on the command line, as in
    /// "rust".
    pub const fn identifier(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Rust => "rust",
            Language::Cpp => "cpp",
            Language::TypeScript => "typescript",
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
    /// C/C++ has no project file that every project has, and `package.json` is not a TOML
    /// file. The settings of these languages are in `presmod.toml` only, so the name is the
    /// name of that file.
    pub const fn project_file_name(self) -> &'static str {
        match self {
            Language::Python => "pyproject.toml",
            Language::Rust => "Cargo.toml",
            Language::Cpp | Language::TypeScript => SETTINGS_FILE_NAME,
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
            Language::TypeScript => &[
                "**/node_modules/**",
                "dist/**",
                "build/**",
                "out/**",
                "coverage/**",
                "**/*.d.ts",
                "**/*.d.mts",
                "**/*.d.cts",
                "**/*.config.*",
            ],
            Language::Python | Language::Rust => &[],
        }
    }

    /// Returns whether the language has a project file that can contain the settings. Such
    /// a file selects the language when it is the only project file in the directory.
    pub const fn has_project_file(self) -> bool {
        !matches!(self, Language::Cpp | Language::TypeScript)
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
            Language::TypeScript => &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"],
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
        match tag {
            "cython" => Some(Language::Python),
            "ts" | "tsx" | "js" | "jsx" | "javascript" => Some(Language::TypeScript),
            _ => Language::ALL
                .into_iter()
                .find(|language| tag == language.code_fence_tag()),
        }
    }

    /// Returns the language tag of a fenced code block.
    pub const fn code_fence_tag(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Rust => "rust",
            Language::Cpp => "cpp",
            Language::TypeScript => "typescript",
        }
    }

    /// Returns the text that separates the parts of a module path in the language.
    pub const fn path_separator(self) -> &'static str {
        match self {
            Language::Python => ".",
            Language::Rust | Language::Cpp => "::",
            Language::TypeScript => "/",
        }
    }

    /// Returns the name of the table with the settings, as written in the project file.
    pub const fn settings_table_name(self) -> &'static str {
        match self {
            Language::Python => "[tool.presmod]",
            Language::Rust => "[package.metadata.presmod]",
            Language::Cpp => "[cpp]",
            Language::TypeScript => "[typescript]",
        }
    }

    /// Returns the term for the module docs in the language, as in "`//!` comments".
    pub const fn module_docs_term(self) -> &'static str {
        match self {
            Language::Python => "docstring",
            Language::Rust => "`//!` comments",
            Language::Cpp => "comment block above the first declaration",
            Language::TypeScript => "`/** */` comment at the start of the file",
        }
    }

    /// Returns the term for the docs of an item or a test in the language, as in
    /// "`///` comments".
    pub const fn item_docs_term(self) -> &'static str {
        match self {
            Language::Python => "docstring",
            Language::Rust => "`///` comments",
            Language::Cpp => "comment block",
            Language::TypeScript => "`/** */` comment",
        }
    }

    /// Returns the term for the test module of a source module in the language, as in
    /// "test file".
    pub const fn test_module_term(self) -> &'static str {
        match self {
            Language::Python => "test file",
            Language::Rust => "`tests` module",
            Language::Cpp => "test file",
            Language::TypeScript => "test file",
        }
    }

    /// Returns the term for the public interface of a module in the language, as in
    /// "`__all__`".
    pub const fn interface_term(self) -> &'static str {
        match self {
            Language::Python => "`__all__`",
            Language::Rust | Language::Cpp | Language::TypeScript => "interface",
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
    ///
    /// A JavaScript/TypeScript path can use `/` or `.` as separator and can end with the
    /// extension of a source file. A path that starts with a dot or a slash returns `None`.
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
        if self == Language::TypeScript {
            return parse_script_path(path).map(Cow::Owned);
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

/// Returns the module path component for the name of a JavaScript/TypeScript file or
/// directory. A dot in the name becomes `_`, because `.` separates the components.
pub fn normalize_script_name(name: &str) -> String {
    name.replace('.', "_")
}

/// Returns `path` without the extension of a JavaScript/TypeScript source file, or `None`
/// if it has no such extension.
pub fn strip_script_extension(path: &str) -> Option<&str> {
    Language::TypeScript
        .source_extensions()
        .iter()
        .find_map(|extension| path.strip_suffix(extension)?.strip_suffix('.'))
}

/// Returns a JavaScript/TypeScript path as a path with `.` as separator, as
/// `Language::parse_module_path` describes.
///
/// The name of a file with an extension can contain dots, so `demo/a.utils.ts` is the
/// module path `demo.a_utils`. Without the extension, the text after a dot is an item.
fn parse_script_path(path: &str) -> Option<String> {
    if path.starts_with('/') {
        return None;
    }
    let Some(file) = strip_script_extension(path) else {
        return Some(path.replace('/', "."));
    };
    Some(match file.rsplit_once('/') {
        Some((directory, "index")) => directory.replace('/', "."),
        Some((directory, name)) => {
            format!(
                "{}.{}",
                directory.replace('/', "."),
                normalize_script_name(name)
            )
        }
        None => normalize_script_name(file),
    })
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

/// The name of the file that selects JavaScript/TypeScript for a directory without another
/// project file. It contains the name of the project.
pub const PACKAGE_FILE_NAME: &str = "package.json";

/// Returns the language that the build files in a directory select, or `None` if there is
/// no such file. The function `has_file` returns whether the directory has a file with the
/// given name.
///
/// A `Makefile` does not depend on a language, so `package.json` takes precedence over it.
/// The other names in `CPP_BUILD_FILES` take precedence over `package.json`.
pub fn select_build_file_language(has_file: impl Fn(&str) -> bool) -> Option<Language> {
    let has_package_file = has_file(PACKAGE_FILE_NAME);
    let has_cpp_file = CPP_BUILD_FILES
        .iter()
        .any(|name| has_file(name) && !(has_package_file && *name == "Makefile"));
    if has_cpp_file {
        Some(Language::Cpp)
    } else {
        has_package_file.then_some(Language::TypeScript)
    }
}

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
        // The settings of these languages are in the settings file only.
        Language::Cpp | Language::TypeScript => false,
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
/// C/C++ and JavaScript/TypeScript have no project file with settings. They are selected by
/// their table in the settings file. `build_file_language`, the result of
/// `select_build_file_language`, is selected as well when no other language is selected,
/// which lets a standalone project work without settings.
pub fn choose_languages(
    project_files: &[(Language, &str)],
    presmod_file: Option<&str>,
    build_file_language: Option<Language>,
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
    if selected.is_empty() && project_files.is_empty() {
        selected.extend(build_file_language);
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
        find_build_file_language(directory),
    )
}

/// Returns the language that the build files in `directory` select, as
/// `select_build_file_language` describes.
pub fn find_build_file_language(directory: &Path) -> Option<Language> {
    select_build_file_language(|name| directory.join(name).is_file())
}

/// Returns whether `directory` contains a build file for `language`, also when another
/// build file takes precedence.
pub fn has_build_file(directory: &Path, language: Language) -> bool {
    let names: &[&str] = match language {
        Language::Python | Language::Rust => &[],
        Language::Cpp => &CPP_BUILD_FILES,
        Language::TypeScript => &[PACKAGE_FILE_NAME],
    };
    names.iter().any(|name| directory.join(name).is_file())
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
        CPP_BUILD_FILES, Language, LanguageError, PACKAGE_FILE_NAME, SETTINGS_FILE_NAME,
        choose_languages, detect_language, detect_languages, find_build_file_language,
        has_build_file, has_settings_file_table, has_settings_table, normalize_script_name,
        select_build_file_language, strip_script_extension,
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
            choose_languages(&files, None, None),
            Ok(vec![Language::Rust])
        );
        assert_eq!(
            choose_languages(&files[..1], None, None),
            Ok(vec![Language::Python])
        );
        assert_eq!(choose_languages(&[], None, None), Ok(Vec::new()));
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
            choose_languages(&[python, rust], file, None),
            Ok(vec![Language::Rust])
        );
        assert_eq!(choose_languages(&[], file, None), Ok(vec![Language::Rust]));
        assert_eq!(
            choose_languages(&[python], file, None),
            Ok(vec![Language::Python, Language::Rust])
        );
        assert_eq!(
            choose_languages(&[python, rust], Some("[unrelated]\n"), None),
            Err(LanguageError::Ambiguous)
        );
        assert_eq!(
            choose_languages(&[python, rust], Some("[rust\n"), None),
            Err(LanguageError::Ambiguous)
        );
    }

    /// A build file selects C/C++ when no other language is selected, and a `[cpp]` table
    /// selects it next to another language.
    #[test]
    fn a_build_file_selects_cpp_without_another_language() {
        assert_eq!(
            choose_languages(&[], None, Some(Language::Cpp)),
            Ok(vec![Language::Cpp])
        );
        assert_eq!(choose_languages(&[], None, None), Ok(Vec::new()));
        let rust = (Language::Rust, "");
        assert_eq!(
            choose_languages(&[rust], None, Some(Language::Cpp)),
            Ok(vec![Language::Rust])
        );
        assert_eq!(
            choose_languages(&[rust], Some("[cpp]\n"), None),
            Ok(vec![Language::Rust, Language::Cpp])
        );
        let directory = tempfile::tempdir().unwrap();
        assert!(!has_build_file(directory.path(), Language::Cpp));
        std::fs::write(directory.path().join("meson.build"), "").unwrap();
        assert!(has_build_file(directory.path(), Language::Cpp));
        assert!(!has_build_file(directory.path(), Language::Python));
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

    /// `package.json` selects JavaScript/TypeScript when no project file and no C/C++ build
    /// file other than a `Makefile` is in the directory.
    #[test]
    fn a_package_file_selects_typescript_without_another_language() {
        let select = |names: &[&str]| select_build_file_language(|name| names.contains(&name));
        assert_eq!(select(&[]), None);
        assert_eq!(select(&[PACKAGE_FILE_NAME]), Some(Language::TypeScript));
        assert_eq!(select(&["Makefile"]), Some(Language::Cpp));
        assert_eq!(
            select(&[PACKAGE_FILE_NAME, "Makefile"]),
            Some(Language::TypeScript)
        );
        assert_eq!(
            select(&[PACKAGE_FILE_NAME, "CMakeLists.txt"]),
            Some(Language::Cpp)
        );
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(find_build_file_language(directory.path()), None);
        std::fs::write(directory.path().join(PACKAGE_FILE_NAME), "{}").unwrap();
        assert!(has_build_file(directory.path(), Language::TypeScript));
        assert_eq!(
            detect_languages(directory.path()),
            Ok(vec![Language::TypeScript])
        );
        std::fs::write(directory.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(detect_languages(directory.path()), Ok(vec![Language::Rust]));
    }

    /// JavaScript and TypeScript are one language, with `/` as the separator in a module path.
    #[test]
    fn typescript_has_its_own_names() {
        let language = Language::TypeScript;
        assert_eq!(language.name(), "JavaScript/TypeScript");
        assert_eq!(language.settings_table_name(), "[typescript]");
        assert_eq!(language.project_file_name(), SETTINGS_FILE_NAME);
        assert!(!language.has_project_file());
        assert!(!has_settings_table(language, "[typescript]\n"));
        assert_eq!(language.interface_term(), "interface");
        assert_eq!(language.test_module_term(), "test file");
        assert_eq!(language.item_docs_term(), "`/** */` comment");
        assert_eq!(
            language.module_docs_term(),
            "`/** */` comment at the start of the file"
        );
        assert!(
            language
                .default_lint_excludes()
                .contains(&"**/node_modules/**")
        );
        for path in ["src/a.ts", "src/a.tsx", "src/a.mjs"] {
            assert_eq!(Language::from_path(path), Some(language));
        }
        for tag in ["ts", "tsx", "js", "jsx", "javascript", "typescript"] {
            assert_eq!(Language::from_code_fence_tag(tag), Some(language));
        }
        assert_eq!(
            language.format_module_path("demo.my-module"),
            "demo/my-module"
        );
    }

    /// A JavaScript/TypeScript path can have an extension, and `index` is the directory.
    #[test]
    fn typescript_paths_become_module_paths() {
        let parse = |path| {
            Language::TypeScript
                .parse_module_path(path, "demo", None)
                .map(Cow::into_owned)
        };
        assert_eq!(parse("demo/tokens").as_deref(), Some("demo.tokens"));
        assert_eq!(parse("demo.tokens").as_deref(), Some("demo.tokens"));
        assert_eq!(parse("demo/a.parse").as_deref(), Some("demo.a.parse"));
        assert_eq!(parse("demo/a.utils.ts").as_deref(), Some("demo.a_utils"));
        assert_eq!(parse("demo/a/index.js").as_deref(), Some("demo.a"));
        assert_eq!(parse("a.utils.ts").as_deref(), Some("a_utils"));
        assert_eq!(parse("./a"), None);
        assert_eq!(parse("/a"), None);
        assert_eq!(normalize_script_name("a.b-c"), "a_b-c");
        assert_eq!(strip_script_extension("a.b.tsx"), Some("a.b"));
        assert_eq!(strip_script_extension("a.py"), None);
        assert_eq!(strip_script_extension("ts"), None);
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
