//! Contains `ReferenceResolver`, which maps the dotted labels of reference links and the
//! content of code spans in a docstring to the posters, entries and demonstrations that
//! they refer to.
//!
//! A docstring on a poster resolves names in one namespace. The namespace for a source
//! module docstring contains the names that the module defines or imports. The namespace
//! for a test file docstring contains the names that the test file imports and the tests
//! that it defines. In both namespaces, absolute paths in the project also resolve.

use std::fmt;

use crate::index::{ModuleId, NameTarget, ProjectIndex};

/// The namespace in which a docstring resolves names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceNamespace {
    /// The names that a source module defines or imports.
    SourceModule { module: ModuleId },
    /// The names that a test file imports, and the tests that it defines.
    TestFile { test_file: usize },
}

/// An object on a poster that a link can refer to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkTarget<'i> {
    /// The poster for a module.
    Poster { module: ModuleId },
    /// The entry for a name in the public interface of a module.
    Entry { module: ModuleId, name: &'i str },
    /// A chapter or demonstration on the poster for a module.
    Demonstration { module: ModuleId, anchor: &'i str },
}

/// The result of the resolution for a label or a code span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceResolution<'i> {
    /// The reference refers to an object on a poster.
    Linked(LinkTarget<'i>),
    /// The reference refers to an object outside the project, or to an object in the
    /// project that has no poster entry, such as a private helper function.
    NotOnPoster,
    /// The reference does not refer to any known object.
    Unresolved,
    /// The code span is not a name or dotted path, so it is not a reference.
    NotReference,
}

/// Resolves the references in the docstrings on one poster.
pub struct ReferenceResolver<'i> {
    /// The project index.
    pub index: &'i ProjectIndex,
    /// The module whose poster contains the docstring.
    pub poster_module: ModuleId,
    /// The namespace for the docstring.
    pub namespace: ReferenceNamespace,
}

impl<'i> ReferenceResolver<'i> {
    /// Returns the resolution for the label of a reference link.
    ///
    /// A label with a leading dot is relative to the package that contains the poster
    /// module. Another label is an absolute path, or a name in the namespace.
    pub fn resolve_label(&self, label: &str) -> ReferenceResolution<'i> {
        let label = label.trim();
        // A label with only dots refers to a package, as in `from .. import name`.
        let is_package_label = !label.is_empty() && label.trim_start_matches('.').is_empty();
        if !is_dotted_path(label) && !is_package_label {
            return ReferenceResolution::Unresolved;
        }
        let target = self.resolve_path(label, true);
        match self.convert_target(target) {
            ReferenceResolution::NotOnPoster => ReferenceResolution::Unresolved,
            resolution => resolution,
        }
    }

    /// Returns the resolution for the content of a code span.
    ///
    /// The content can be a name in the namespace, an absolute or relative dotted path,
    /// a call such as `tokenize()` or the file name of a module in the same package.
    pub fn resolve_code_span(&self, content: &str) -> ReferenceResolution<'i> {
        let content = content.trim();
        let content = content.strip_suffix("()").unwrap_or(content);
        if let Some(stem) = content.strip_suffix(".py") {
            return self.resolve_file_name(stem);
        }
        if !is_dotted_path(content) {
            return ReferenceResolution::NotReference;
        }
        let target = self.resolve_path(content, false);
        self.convert_target(target)
    }

    /// Returns whether an unresolved code span looks like a reference into the project.
    ///
    /// Such a code span starts with the top-level package name or with a dot.
    pub fn is_project_path(&self, content: &str) -> bool {
        let content = content.trim();
        let content = content.strip_suffix("()").unwrap_or(content);
        let package = self.index.layout.package.as_str();
        is_dotted_path(content)
            && (content.starts_with('.')
                || content == package
                || content
                    .strip_prefix(package)
                    .is_some_and(|rest| rest.starts_with('.')))
    }

    /// Returns the module for a file name without `.py` in the package of the poster module.
    fn resolve_file_name(&self, stem: &str) -> ReferenceResolution<'i> {
        if !is_identifier(stem) {
            return ReferenceResolution::NotReference;
        }
        let package = self.index.containing_package(self.poster_module);
        let module = if stem == "__init__" {
            self.index.find_module(package)
        } else {
            self.index.find_module(&format!("{package}.{stem}"))
        };
        match module {
            Some(module) => ReferenceResolution::Linked(LinkTarget::Poster { module }),
            None => ReferenceResolution::NotOnPoster,
        }
    }

    /// Returns the target of a dotted path.
    ///
    /// A path with several parts resolves in the namespace only for labels. In a code
    /// span, such as `np.linalg.solve`, the first part is usually an alias of an external
    /// module, so only absolute and relative paths resolve.
    fn resolve_path(&self, path: &str, allow_namespace_paths: bool) -> NameTarget<'i> {
        if let Some(relative) = path.strip_prefix('.') {
            return self.resolve_relative_path(relative);
        }
        let package = self.index.layout.package.as_str();
        let (first, rest) = path
            .split_once('.')
            .map_or((path, None), |(first, rest)| (first, Some(rest)));
        if first == package {
            return self.index.resolve_absolute_path(path);
        }
        if rest.is_some() && !allow_namespace_paths {
            return NameTarget::Unresolved;
        }
        let mut target = self.resolve_name(first);
        for part in rest.into_iter().flat_map(|rest| rest.split('.')) {
            target = self.index.resolve_member(target, part);
        }
        target
    }

    /// Returns the target of a path relative to the package that contains the poster module.
    ///
    /// `relative` is the path without its first dot. Each further dot moves to the parent
    /// package, as in a relative import.
    fn resolve_relative_path(&self, relative: &str) -> NameTarget<'i> {
        let mut package = self.index.containing_package(self.poster_module);
        let rest = relative.trim_start_matches('.');
        for _ in 0..relative.len() - rest.len() {
            match package.rsplit_once('.') {
                Some((parent, _)) => package = parent,
                None => return NameTarget::Unresolved,
            }
        }
        if rest.is_empty() {
            return self.index.resolve_absolute_path(package);
        }
        self.index
            .resolve_absolute_path(&format!("{package}.{rest}"))
    }

    /// Returns the target of a single name in the namespace.
    fn resolve_name(&self, name: &str) -> NameTarget<'i> {
        match self.namespace {
            ReferenceNamespace::SourceModule { module } => {
                self.index.resolve_attribute(module, name, 0)
            }
            ReferenceNamespace::TestFile { test_file } => {
                let summary = &self.index.test_summaries[test_file];
                if let Some(anchor) = summary.tests.iter().find(|test| *test == name) {
                    return NameTarget::Test {
                        module: self.poster_module,
                        anchor,
                    };
                }
                self.index
                    .resolve_import_binding(&summary.imports, name, 0)
                    .unwrap_or(NameTarget::Unresolved)
            }
        }
    }

    /// Converts a name target into a resolution, with the link to the entry on the
    /// poster module when the module re-exports the name.
    fn convert_target(&self, target: NameTarget<'i>) -> ReferenceResolution<'i> {
        match target {
            NameTarget::Module(module) => {
                ReferenceResolution::Linked(LinkTarget::Poster { module })
            }
            NameTarget::Definition { module, name } => {
                if self.index.module(module).summary.all_names.contains(name) {
                    if module != self.poster_module
                        && let Some(local) = self.find_local_entry(target)
                    {
                        return ReferenceResolution::Linked(local);
                    }
                    ReferenceResolution::Linked(LinkTarget::Entry { module, name })
                } else {
                    self.find_local_entry(target).map_or(
                        ReferenceResolution::NotOnPoster,
                        ReferenceResolution::Linked,
                    )
                }
            }
            NameTarget::Test { module, anchor } => {
                ReferenceResolution::Linked(LinkTarget::Demonstration { module, anchor })
            }
            NameTarget::External => ReferenceResolution::NotOnPoster,
            NameTarget::Unresolved => ReferenceResolution::Unresolved,
        }
    }

    /// Returns the entry on the poster module that re-exports a definition, if one does.
    fn find_local_entry(&self, target: NameTarget<'i>) -> Option<LinkTarget<'i>> {
        let module = self.poster_module;
        self.index
            .module(module)
            .summary
            .all_names
            .names()
            .iter()
            .find_map(|entry| {
                (self.index.resolve_attribute(module, &entry.name, 0) == target).then_some(
                    LinkTarget::Entry {
                        module,
                        name: entry.name.as_str(),
                    },
                )
            })
    }

    /// Writes the link destination for a target, which is relative to the poster.
    pub fn write_destination<W: fmt::Write>(
        &self,
        output: &mut W,
        target: LinkTarget<'_>,
    ) -> fmt::Result {
        let (module, anchor) = match target {
            LinkTarget::Poster { module } => (module, None),
            LinkTarget::Entry { module, name } => (module, Some(name)),
            LinkTarget::Demonstration { module, anchor } => (module, Some(anchor)),
        };
        if module != self.poster_module || anchor.is_none() {
            write!(output, "{}.md", self.index.module_path(module))?;
        }
        if let Some(anchor) = anchor {
            write!(output, "#{anchor}")?;
        }
        Ok(())
    }
}

/// Returns whether `text` is a Python identifier with ASCII characters.
pub fn is_identifier(text: &str) -> bool {
    let mut characters = text.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Returns whether `text` is a dotted path of identifiers, with optional leading dots.
pub fn is_dotted_path(text: &str) -> bool {
    let rest = text.trim_start_matches('.');
    !rest.is_empty() && rest.split('.').all(is_identifier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::testing::{DEMO_FILES, load_memory_project};

    fn resolver<'i>(
        index: &'i ProjectIndex,
        module: &str,
        namespace: Option<usize>,
    ) -> ReferenceResolver<'i> {
        let poster_module = index.find_module(module).unwrap();
        ReferenceResolver {
            index,
            poster_module,
            namespace: match namespace {
                Some(test_file) => ReferenceNamespace::TestFile { test_file },
                None => ReferenceNamespace::SourceModule {
                    module: poster_module,
                },
            },
        }
    }

    /// Returns the destination for a linked resolution, or the debug form of another
    /// resolution.
    fn destination(
        resolver: &ReferenceResolver<'_>,
        resolution: ReferenceResolution<'_>,
    ) -> String {
        match resolution {
            ReferenceResolution::Linked(target) => {
                let mut output = String::new();
                resolver.write_destination(&mut output, target).unwrap();
                output
            }
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn labels_resolve_to_posters_entries_and_tests() {
        let project = load_memory_project(DEMO_FILES);
        let index = &project.index;
        let tokens = resolver(index, "demo.tokens", None);
        let parse = resolver(index, "demo.parse", None);
        assert_eq!(
            destination(&parse, parse.resolve_label("demo.tokens")),
            "demo.tokens.md"
        );
        assert_eq!(
            destination(&parse, parse.resolve_label(".tokens.tokenize")),
            "demo.tokens.md#tokenize"
        );
        // In `demo`, the name `parse` is the imported function. A dotted path that names
        // a module still resolves to the module.
        assert_eq!(
            destination(&parse, parse.resolve_label("demo.parse")),
            "demo.parse.md"
        );
        assert_eq!(
            destination(&tokens, tokens.resolve_label("demo.parse.parse")),
            "demo.parse.md#parse"
        );
        assert_eq!(
            destination(&tokens, tokens.resolve_label("tokenize")),
            "#tokenize"
        );
        assert_eq!(
            destination(&tokens, tokens.resolve_label("demo.tokenize")),
            "#tokenize"
        );
        assert_eq!(destination(&tokens, tokens.resolve_label(".")), "demo.md");
        assert_eq!(
            destination(&tokens, tokens.resolve_label("demo.tokens.test_words")),
            "#test_words"
        );
        assert_eq!(
            tokens.resolve_label("demo.missing"),
            ReferenceResolution::Unresolved
        );
        assert_eq!(
            tokens.resolve_label("re.compile"),
            ReferenceResolution::Unresolved
        );
        assert_eq!(
            destination(&tokens, tokens.resolve_label("..up")),
            "Unresolved"
        );
        assert_eq!(
            tokens.resolve_label("not a path"),
            ReferenceResolution::Unresolved
        );
    }

    #[test]
    fn code_spans_resolve_in_the_namespace() {
        let project = load_memory_project(DEMO_FILES);
        let index = &project.index;
        let parse = resolver(index, "demo.parse", None);
        assert_eq!(
            destination(&parse, parse.resolve_code_span("tokenize()")),
            "demo.tokens.md#tokenize"
        );
        assert_eq!(
            destination(&parse, parse.resolve_code_span("tokens.py")),
            "demo.tokens.md"
        );
        assert_eq!(
            destination(&parse, parse.resolve_code_span("__init__.py")),
            "demo.md"
        );
        assert_eq!(
            parse.resolve_code_span("other.py"),
            ReferenceResolution::NotOnPoster
        );
        assert_eq!(
            parse.resolve_code_span("a-b.py"),
            ReferenceResolution::NotReference
        );
        assert_eq!(
            parse.resolve_code_span("re"),
            ReferenceResolution::NotOnPoster
        );
        assert_eq!(
            parse.resolve_code_span("_helper"),
            ReferenceResolution::NotOnPoster
        );
        assert_eq!(
            parse.resolve_code_span("re.compile"),
            ReferenceResolution::Unresolved
        );
        assert_eq!(
            parse.resolve_code_span("x + 1"),
            ReferenceResolution::NotReference
        );
        assert_eq!(
            parse.resolve_code_span("missing"),
            ReferenceResolution::Unresolved
        );
        assert!(parse.is_project_path("demo.missing"));
        assert!(parse.is_project_path(".missing()"));
        assert!(parse.is_project_path("demo"));
        assert!(!parse.is_project_path("demonstration"));
        assert!(!parse.is_project_path("missing"));
        let package = resolver(index, "demo", None);
        assert_eq!(
            destination(&package, package.resolve_code_span("tokenize")),
            "#tokenize"
        );
        assert_eq!(
            destination(&package, package.resolve_code_span("parse")),
            "#parse"
        );
    }

    #[test]
    fn test_file_docstrings_resolve_imports_and_tests() {
        let project = load_memory_project(DEMO_FILES);
        let index = &project.index;
        let tokens = resolver(index, "demo.tokens", Some(0));
        assert_eq!(
            destination(&tokens, tokens.resolve_code_span("tokenize")),
            "#tokenize"
        );
        assert_eq!(
            destination(&tokens, tokens.resolve_code_span("test_words")),
            "#test_words"
        );
        assert_eq!(
            tokens.resolve_code_span("pytest"),
            ReferenceResolution::NotOnPoster
        );
        assert_eq!(
            tokens.resolve_code_span("unknown"),
            ReferenceResolution::Unresolved
        );
    }

    #[test]
    fn each_further_dot_moves_to_the_parent_package() {
        let mut files = DEMO_FILES.to_vec();
        files.push(("src/demo/sub/__init__.py", "\"\"\"A subpackage.\"\"\"\n"));
        files.push(("src/demo/sub/inner.py", "\"\"\"An inner module.\"\"\"\n"));
        let project = load_memory_project(&files);
        let inner = resolver(&project.index, "demo.sub.inner", None);
        assert_eq!(
            destination(&inner, inner.resolve_label("..tokens.tokenize")),
            "demo.tokens.md#tokenize"
        );
    }
}
