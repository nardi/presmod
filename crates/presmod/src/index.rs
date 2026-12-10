//! Contains `FileSummary`, the facts about one file that other posters need,
//! `ProjectIndex`, which contains the summaries for all files in the project, and
//! `ModuleId`, the index of a module in it.
//!
//! The index answers the questions that involve more than one file: where a name is
//! defined, which packages re-export it and where each module is in the storyline. The
//! summaries are small and can be cached, so a command needs to parse only the files
//! whose poster it creates.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::docstrings::{create_summary, read_body_docstring};
use crate::imports::{
    ImportBinding, ImportGraph, ImportSummary, OrderedUnit, RelativeImportBase, UnitImport,
    collect_imports, mark_interface_imports, order_by_dependencies,
};
use crate::interface::{
    AllNames, DefinitionStatement, collect_declaration_names, collect_definitions, read_all_names,
};
use crate::layout::{ProjectLayout, TestFileLookup};
use crate::sources::SourceFile;

/// An index into the modules in a `ProjectIndex`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ModuleId(pub u32);

impl ModuleId {
    /// Returns the index as a `usize`.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The kind of a module-level definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefinitionKindName {
    Class,
    Function,
    Attribute,
}

/// A module-level definition, as other posters need it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinitionSummary {
    /// The defined name.
    pub name: String,
    /// The kind of definition.
    pub kind: DefinitionKindName,
    /// The first docstring paragraph, with collapsed whitespace.
    pub summary: Option<String>,
}

/// The facts about one file that the index and the other posters need.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSummary {
    /// The first paragraph of the module docstring, with collapsed whitespace.
    pub docstring_summary: Option<String>,
    /// The `__all__` assignment.
    pub all_names: AllNames,
    /// The module-level definitions.
    pub definitions: Vec<DefinitionSummary>,
    /// The names that the imports bind.
    pub imports: Vec<ImportSummary>,
    /// For a test file, the anchors for the test classes and test functions.
    pub tests: Vec<String>,
}

/// The role of a file in the project, which sets the base for relative imports.
#[derive(Clone, Copy)]
pub enum FileRole<'p> {
    /// A source module, with the dotted path of the package that contains it.
    SourceModule { package: &'p str },
    /// A test file.
    TestFile,
}

/// Returns whether a function name is a test function name for pytest.
pub fn is_test_function_name(name: &str) -> bool {
    name.starts_with("test")
}

/// Returns whether a class name is a test class name for pytest.
pub fn is_test_class_name(name: &str) -> bool {
    name.starts_with("Test")
}

/// Creates the summary for a parsed file.
pub fn summarize_file(source: &SourceFile, role: FileRole<'_>) -> FileSummary {
    let statements = source.statements();
    let docstring_summary =
        read_body_docstring(source, statements).map(|docstring| create_summary(&docstring));
    let all_names = read_all_names(source);
    let definition_nodes = collect_definitions(statements);
    let definitions = definition_nodes
        .iter()
        .map(|definition| DefinitionSummary {
            name: definition.name.to_owned(),
            kind: match definition.statement {
                DefinitionStatement::Class(_) => DefinitionKindName::Class,
                DefinitionStatement::Function(_) => DefinitionKindName::Function,
                DefinitionStatement::Attribute { .. } => DefinitionKindName::Attribute,
            },
            summary: definition
                .docstring(source)
                .map(|docstring| create_summary(&docstring)),
        })
        .collect();
    let base = match role {
        FileRole::SourceModule { package } => RelativeImportBase::Package(package),
        FileRole::TestFile => RelativeImportBase::TestFile,
    };
    let mut imports = collect_imports(source, base);
    let mut tests = Vec::new();
    match role {
        FileRole::SourceModule { .. } => {
            let declaration_names =
                collect_declaration_names(source, &definition_nodes, &all_names);
            let names: HashSet<&str> = all_names
                .names()
                .iter()
                .map(|entry| entry.name.as_str())
                .collect();
            mark_interface_imports(&mut imports, &names, &declaration_names);
        }
        FileRole::TestFile => {
            for definition in &definition_nodes {
                match definition.statement {
                    DefinitionStatement::Function(_) if is_test_function_name(definition.name) => {
                        tests.push(definition.name.to_owned());
                    }
                    DefinitionStatement::Class(class) if is_test_class_name(definition.name) => {
                        tests.push(definition.name.to_owned());
                        for member in collect_definitions(&class.body) {
                            if matches!(member.statement, DefinitionStatement::Function(_))
                                && is_test_function_name(member.name)
                            {
                                tests.push(format!("{}.{}", definition.name, member.name));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    FileSummary {
        docstring_summary,
        all_names,
        definitions,
        imports,
        tests,
    }
}

/// The object that a name or dotted path refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameTarget<'i> {
    /// A source module in the project.
    Module(ModuleId),
    /// A module-level definition in a source module.
    Definition { module: ModuleId, name: &'i str },
    /// A test class or test function in the test file for a source module.
    Test { module: ModuleId, anchor: &'i str },
    /// An object outside the project.
    External,
    /// The name is not defined or imported.
    Unresolved,
}

/// The test file for a source module, as the index records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestFileState {
    /// No test file exists. The path is the path where the layout expects it.
    Missing { expected_path: String },
    /// The test file exists, and only this module maps to it.
    Found { test_file: usize },
    /// The test file name is the same for this module and the other modules.
    Shared { others: Vec<ModuleId> },
}

/// A source module in the index.
pub struct ModuleRecord {
    /// The summary for the source module.
    pub summary: FileSummary,
    /// The package that contains the module, or `None` for the top-level package.
    pub parent: Option<ModuleId>,
    /// The test file.
    pub test_file: TestFileState,
}

/// The position of a module in the storyline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorylinePosition {
    /// The module has its own position.
    Ordered,
    /// The module is in an import cycle that remains after the removal steps.
    ImportCycle { group: u16 },
}

/// An item in the table of contents for a package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentsEntry {
    /// The module, or the `__init__.py` module of a subpackage.
    pub module: ModuleId,
    /// The position in the storyline.
    pub position: StorylinePosition,
}

/// The summaries for all files in the project, with the layout and the storyline.
pub struct ProjectIndex {
    /// The source modules and test files.
    pub layout: ProjectLayout,
    /// The source modules, in the order of `layout.source_modules`.
    pub modules: Vec<ModuleRecord>,
    /// The summaries for the test files, in the order of `layout.test_files`.
    pub test_summaries: Vec<FileSummary>,
    /// The table of contents for each module. It is empty for a module that is not a package.
    contents: Vec<Vec<ContentsEntry>>,
    /// The re-exports for each definition module and name, as positions in the
    /// `__all__` names of each package. It is created on the first call to
    /// `find_reexporting_packages`.
    reexports: OnceLock<ReexportMap>,
}

/// The packages that re-export each definition, by the module and the name of the
/// definition. Each value contains the package and the position in its `__all__` names.
type ReexportMap = HashMap<ModuleId, HashMap<String, Vec<(ModuleId, usize)>>>;

/// The largest number of re-exports that the resolution follows for one name.
const MAXIMUM_RESOLUTION_DEPTH: usize = 32;

impl ProjectIndex {
    /// Creates the index from the layout and the summaries.
    pub fn new(
        layout: ProjectLayout,
        module_summaries: Vec<FileSummary>,
        test_summaries: Vec<FileSummary>,
    ) -> ProjectIndex {
        let mut modules = Vec::with_capacity(module_summaries.len());
        for (index, summary) in module_summaries.into_iter().enumerate() {
            let source = &layout.source_modules[index];
            let parent_path = source
                .module_path
                .rsplit_once('.')
                .map(|(parent, _)| parent);
            let parent = parent_path
                .and_then(|path| layout.find_module(path))
                .map(to_module_id);
            let shared = layout.find_modules_with_test_name(index);
            let test_file = if shared.len() > 1 {
                TestFileState::Shared {
                    others: shared
                        .iter()
                        .filter(|other| **other != index)
                        .map(|other| to_module_id(*other))
                        .collect(),
                }
            } else {
                match layout.find_test_file(index) {
                    TestFileLookup::Found(test_file) => TestFileState::Found { test_file },
                    TestFileLookup::Missing { expected_path } => {
                        TestFileState::Missing { expected_path }
                    }
                }
            };
            modules.push(ModuleRecord {
                summary,
                parent,
                test_file,
            });
        }
        let mut index = ProjectIndex {
            layout,
            modules,
            test_summaries,
            contents: Vec::new(),
            reexports: OnceLock::new(),
        };
        index.contents = (0..index.modules.len())
            .map(|module| index.create_contents(to_module_id(module)))
            .collect();
        index
    }

    /// Returns the number of source modules.
    pub fn module_count(&self) -> usize {
        self.modules.len()
    }

    /// Returns all module IDs.
    pub fn module_ids(&self) -> impl Iterator<Item = ModuleId> + use<> {
        (0..self.modules.len()).map(to_module_id)
    }

    /// Returns the record for a module.
    pub fn module(&self, module: ModuleId) -> &ModuleRecord {
        &self.modules[module.index()]
    }

    /// Returns the dotted path for a module.
    pub fn module_path(&self, module: ModuleId) -> &str {
        &self.layout.source_modules[module.index()].module_path
    }

    /// Returns the file path for a module, relative to the project root.
    pub fn module_file(&self, module: ModuleId) -> &str {
        &self.layout.source_modules[module.index()].file.path
    }

    /// Returns whether the module is an `__init__.py` file.
    pub fn is_package(&self, module: ModuleId) -> bool {
        self.layout.source_modules[module.index()].is_package
    }

    /// Returns the module name without the package path.
    pub fn module_name(&self, module: ModuleId) -> &str {
        let path = self.module_path(module);
        path.rsplit_once('.').map_or(path, |(_, name)| name)
    }

    /// Returns the dotted path for the package that contains the module, which is the
    /// module itself for an `__init__.py` file.
    pub fn containing_package(&self, module: ModuleId) -> &str {
        let path = self.module_path(module);
        if self.is_package(module) {
            path
        } else {
            path.rsplit_once('.').map_or(path, |(package, _)| package)
        }
    }

    /// Returns the module with the dotted path `path`.
    pub fn find_module(&self, path: &str) -> Option<ModuleId> {
        self.layout.find_module(path).map(to_module_id)
    }

    /// Returns the top-level package module.
    pub fn top_package(&self) -> ModuleId {
        self.find_module(&self.layout.package)
            .expect("The layout contains the `__init__.py` file for the top-level package.")
    }

    /// Returns the table of contents for a package, along the storyline.
    pub fn contents(&self, module: ModuleId) -> &[ContentsEntry] {
        &self.contents[module.index()]
    }

    /// Returns the source modules for the test file at index `test_file`.
    pub fn test_file_modules(&self, test_file: usize) -> impl Iterator<Item = ModuleId> + '_ {
        self.layout
            .find_source_module(test_file)
            .iter()
            .map(|module| to_module_id(*module))
    }

    /// Returns the test file index for a module, if it has a test file of its own.
    pub fn test_file(&self, module: ModuleId) -> Option<usize> {
        match self.module(module).test_file {
            TestFileState::Found { test_file } => Some(test_file),
            _ => None,
        }
    }

    /// Returns the module that an import binding refers to, if the binding refers to a
    /// module in the project.
    ///
    /// For `from m import n`, the result is the module that defines `n`, so that a
    /// dependency on a package that re-exports a name is a dependency on its definition.
    pub fn find_import_dependency(&self, binding: &ImportBinding) -> Option<ModuleId> {
        match binding {
            ImportBinding::Module { module, .. } | ImportBinding::Star { module } => {
                self.find_module(module)
            }
            ImportBinding::Name { module, name, .. } => {
                let parent = self.find_module(module)?;
                match self.resolve_attribute(parent, name, 0) {
                    NameTarget::Module(target) | NameTarget::Definition { module: target, .. } => {
                        Some(target)
                    }
                    _ => Some(parent),
                }
            }
        }
    }

    /// Returns the target of `name` in the namespace for `module`.
    ///
    /// The namespace contains the definitions and the imports in the module. A name that
    /// neither defines is a submodule if one with that name exists.
    pub fn resolve_attribute(&self, module: ModuleId, name: &str, depth: usize) -> NameTarget<'_> {
        if depth > MAXIMUM_RESOLUTION_DEPTH {
            return NameTarget::Unresolved;
        }
        let summary = &self.module(module).summary;
        if let Some(definition) = summary
            .definitions
            .iter()
            .find(|definition| definition.name == name)
        {
            return NameTarget::Definition {
                module,
                name: &definition.name,
            };
        }
        if let Some(target) = self.resolve_import_binding(&summary.imports, name, depth) {
            return target;
        }
        let submodule = format!("{}.{name}", self.module_path(module));
        match self.find_module(&submodule) {
            Some(submodule) => NameTarget::Module(submodule),
            None => NameTarget::Unresolved,
        }
    }

    /// Returns the target of `name` from the import bindings, if an import binds it.
    pub fn resolve_import_binding(
        &self,
        imports: &[ImportSummary],
        name: &str,
        depth: usize,
    ) -> Option<NameTarget<'_>> {
        // A later import replaces an earlier one, so the search starts at the end.
        for import in imports.iter().rev() {
            match &import.binding {
                ImportBinding::Module {
                    bound_name,
                    bound_module,
                    ..
                } if bound_name == name => {
                    return Some(
                        self.find_module(bound_module)
                            .map_or(NameTarget::External, NameTarget::Module),
                    );
                }
                ImportBinding::Name {
                    module,
                    name: imported,
                    bound_name,
                } if bound_name == name => {
                    // A submodule with the imported name takes precedence. This also covers
                    // `from . import name` in a package `__init__.py`, which binds the
                    // submodule and would otherwise resolve to the import itself.
                    if let Some(submodule) = self.find_module(&format!("{module}.{imported}")) {
                        return Some(NameTarget::Module(submodule));
                    }
                    return Some(match self.find_module(module) {
                        Some(parent) => self.resolve_attribute(parent, imported, depth + 1),
                        None => NameTarget::External,
                    });
                }
                _ => {}
            }
        }
        for import in imports {
            let ImportBinding::Star { module } = &import.binding else {
                continue;
            };
            match self.find_module(module) {
                Some(parent) if self.module(parent).summary.all_names.contains(name) => {
                    return Some(self.resolve_attribute(parent, name, depth + 1));
                }
                Some(_) => {}
                // An external star import can bind any name.
                None => return Some(NameTarget::External),
            }
        }
        None
    }

    /// Returns the target of the attribute `name` on an object.
    pub fn resolve_member<'s>(&'s self, target: NameTarget<'s>, name: &str) -> NameTarget<'s> {
        match target {
            NameTarget::Module(module) => {
                let resolved = self.resolve_attribute(module, name, 0);
                if resolved != NameTarget::Unresolved {
                    return resolved;
                }
                // A test in the test file for the module is also a member.
                self.find_test(module, name)
            }
            NameTarget::Test { module, anchor } => {
                self.find_test(module, &format!("{anchor}.{name}"))
            }
            NameTarget::External => NameTarget::External,
            NameTarget::Definition { .. } | NameTarget::Unresolved => NameTarget::Unresolved,
        }
    }

    /// Returns the test with the anchor `anchor` in the test file for `module`.
    fn find_test(&self, module: ModuleId, anchor: &str) -> NameTarget<'_> {
        let Some(test_file) = self.test_file(module) else {
            return NameTarget::Unresolved;
        };
        match self.test_summaries[test_file]
            .tests
            .iter()
            .find(|test| *test == anchor)
        {
            Some(anchor) => NameTarget::Test { module, anchor },
            None => NameTarget::Unresolved,
        }
    }

    /// Returns the target of an absolute dotted path.
    ///
    /// The longest prefix that is a module path names a module, and the rest of the path
    /// names its members. A package attribute with the name of a submodule, such as a
    /// function that `demo/__init__.py` imports from `demo/parse.py` as `parse`,
    /// therefore does not hide the submodule.
    pub fn resolve_absolute_path(&self, path: &str) -> NameTarget<'_> {
        let mut prefix_end = path.len();
        loop {
            if let Some(module) = self.find_module(&path[..prefix_end]) {
                let mut target = NameTarget::Module(module);
                if let Some(members) = path[prefix_end..].strip_prefix('.') {
                    for member in members.split('.') {
                        target = self.resolve_member(target, member);
                    }
                }
                return target;
            }
            match path[..prefix_end].rfind('.') {
                Some(position) => prefix_end = position,
                None => return NameTarget::Unresolved,
            }
        }
    }

    /// Returns the packages whose `__all__` re-exports a definition, with the name that
    /// each package uses for it.
    pub fn find_reexporting_packages(&self, module: ModuleId, name: &str) -> Vec<(ModuleId, &str)> {
        let reexports = self.reexports.get_or_init(|| self.collect_reexports());
        let Some(packages) = reexports.get(&module).and_then(|names| names.get(name)) else {
            return Vec::new();
        };
        packages
            .iter()
            .map(|&(package, position)| {
                let entry = &self.module(package).summary.all_names.names()[position];
                (package, entry.name.as_str())
            })
            .collect()
    }

    /// Resolves each `__all__` name in each package and collects the names that resolve
    /// to a definition in another module.
    ///
    /// One pass over all packages is faster than a pass for each definition, because a
    /// check creates the interface section for every module.
    fn collect_reexports(&self) -> ReexportMap {
        let mut reexports = ReexportMap::new();
        for package in self
            .module_ids()
            .filter(|package| self.is_package(*package))
        {
            let names = self.module(package).summary.all_names.names();
            for (position, entry) in names.iter().enumerate() {
                match self.resolve_attribute(package, &entry.name, 0) {
                    NameTarget::Definition { module, name } if module != package => {
                        reexports
                            .entry(module)
                            .or_default()
                            .entry(name.to_string())
                            .or_default()
                            .push((package, position));
                    }
                    _ => {}
                }
            }
        }
        reexports
    }

    /// Returns the summary for the definition of `name` in `module`.
    pub fn find_definition(&self, module: ModuleId, name: &str) -> Option<&DefinitionSummary> {
        self.module(module)
            .summary
            .definitions
            .iter()
            .find(|definition| definition.name == name)
    }

    /// Returns the unit in `package` that contains `module`, which is the child module or
    /// the `__init__.py` module of the child package.
    fn find_unit(&self, package: ModuleId, module: ModuleId) -> Option<ModuleId> {
        let mut current = module;
        loop {
            let parent = self.module(current).parent?;
            if parent == package {
                return Some(current);
            }
            current = parent;
        }
    }

    /// Returns the modules that are children of `package`, in path order.
    pub fn children(&self, package: ModuleId) -> Vec<ModuleId> {
        self.module_ids()
            .filter(|module| self.module(*module).parent == Some(package))
            .collect()
    }

    /// Creates the table of contents for a module along the storyline.
    fn create_contents(&self, package: ModuleId) -> Vec<ContentsEntry> {
        if !self.is_package(package) {
            return Vec::new();
        }
        let units = self.children(package);
        let names: Vec<&str> = units.iter().map(|unit| self.module_name(*unit)).collect();
        let mut imports = Vec::new();
        for module in self.module_ids() {
            let Some(dependent) = self.find_unit(package, module) else {
                continue;
            };
            let dependent = units.binary_search(&dependent).unwrap_or_default();
            for import in &self.module(module).summary.imports {
                let Some(target) = self.find_import_dependency(&import.binding) else {
                    continue;
                };
                let Some(dependency) = self.find_unit(package, target) else {
                    continue;
                };
                imports.push(UnitImport {
                    dependent,
                    dependency: units.binary_search(&dependency).unwrap_or_default(),
                    location: import.location,
                    used_by_interface: import.used_by_interface,
                });
            }
        }
        let graph = ImportGraph::new(units.len(), imports);
        let mut contents = Vec::with_capacity(units.len());
        let mut group = 0u16;
        for unit in order_by_dependencies(graph, &names) {
            match unit {
                OrderedUnit::Single(unit) => contents.push(ContentsEntry {
                    module: units[unit],
                    position: StorylinePosition::Ordered,
                }),
                OrderedUnit::Cycle(cycle) => {
                    group += 1;
                    contents.extend(cycle.into_iter().map(|unit| ContentsEntry {
                        module: units[unit],
                        position: StorylinePosition::ImportCycle { group },
                    }));
                }
            }
        }
        contents
    }

    /// Returns the import cycles in all packages, each as its modules in name order.
    pub fn find_import_cycles(&self) -> Vec<Vec<ModuleId>> {
        let mut cycles = Vec::new();
        for package in self.module_ids() {
            let mut current: Option<(u16, Vec<ModuleId>)> = None;
            for entry in self.contents(package) {
                let StorylinePosition::ImportCycle { group } = entry.position else {
                    continue;
                };
                match &mut current {
                    Some((current_group, modules)) if *current_group == group => {
                        modules.push(entry.module)
                    }
                    _ => {
                        if let Some((_, modules)) = current.take() {
                            cycles.push(modules);
                        }
                        current = Some((group, vec![entry.module]));
                    }
                }
            }
            if let Some((_, modules)) = current {
                cycles.push(modules);
            }
        }
        cycles
    }
}

/// Converts an index into a `ModuleId`.
pub fn to_module_id(index: usize) -> ModuleId {
    ModuleId(u32::try_from(index).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::testing::{DEMO_FILES, load_memory_project};

    /// Returns the demo files, with `extra` added or replacing the files with its paths.
    fn demo_files_with<'a>(extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| extra.iter().all(|(extra_path, _)| extra_path != path));
        files.extend_from_slice(extra);
        files
    }

    #[test]
    fn absolute_paths_resolve_to_modules_definitions_and_tests() {
        let files = demo_files_with(&[(
            "tests/test_tokens.py",
            "\"\"\"Doc.\"\"\"\n\n\nclass TestWords:\n    def test_a(self):\n        pass\n",
        )]);
        let project = load_memory_project(&files);
        let index = &project.index;
        let tokens = index.find_module("demo.tokens").unwrap();
        assert_eq!(
            index.resolve_absolute_path("demo.tokens.TestWords.test_a"),
            NameTarget::Test {
                module: tokens,
                anchor: "TestWords.test_a"
            }
        );
        assert_eq!(
            index.resolve_absolute_path("demo.tokens.missing"),
            NameTarget::Unresolved
        );
        assert_eq!(
            index.resolve_absolute_path("demo.tokens.tokenize.attribute"),
            NameTarget::Unresolved
        );
        assert_eq!(
            index.resolve_absolute_path("missing"),
            NameTarget::Unresolved
        );
        // A submodule is an attribute of its package without an import.
        let demo = index.find_module("demo").unwrap();
        assert_eq!(
            index.resolve_attribute(demo, "tokens", 0),
            NameTarget::Module(tokens)
        );
    }

    #[test]
    fn star_imports_bind_the_names_in_all() {
        let project = load_memory_project(&demo_files_with(&[(
            "src/demo/star.py",
            "from .tokens import *\nfrom .parse import *\n",
        )]));
        let index = &project.index;
        let star = index.find_module("demo.star").unwrap();
        let tokens = index.find_module("demo.tokens").unwrap();
        assert_eq!(
            index.resolve_attribute(star, "tokenize", 0),
            NameTarget::Definition {
                module: tokens,
                name: "tokenize"
            }
        );
        assert_eq!(
            index.resolve_attribute(star, "missing", 0),
            NameTarget::Unresolved
        );
    }

    #[test]
    fn circular_imports_do_not_resolve() {
        let project = load_memory_project(&demo_files_with(&[
            ("src/demo/first.py", "from .second import name\n"),
            ("src/demo/second.py", "from .first import name\n"),
        ]));
        let index = &project.index;
        let first = index.find_module("demo.first").unwrap();
        assert_eq!(
            index.resolve_attribute(first, "name", 0),
            NameTarget::Unresolved
        );
    }

    #[test]
    fn each_import_cycle_is_a_group() {
        let project = load_memory_project(&demo_files_with(&[
            ("src/demo/sub/__init__.py", ""),
            (
                "src/demo/sub/a.py",
                "from demo.tokens import tokenize\nfrom .b import B\n__all__ = [\"A\"]\nclass A(B): ...\n",
            ),
            (
                "src/demo/sub/b.py",
                "from .a import A\n__all__ = [\"B\"]\nclass B(A): ...\n",
            ),
            (
                "src/demo/sub/c.py",
                "from .d import D\n__all__ = [\"C\"]\nclass C(D): ...\n",
            ),
            (
                "src/demo/sub/d.py",
                "from .c import C\n__all__ = [\"D\"]\nclass D(C): ...\n",
            ),
        ]));
        let index = &project.index;
        let paths: Vec<Vec<&str>> = index
            .find_import_cycles()
            .into_iter()
            .map(|cycle| {
                cycle
                    .into_iter()
                    .map(|module| index.module_path(module))
                    .collect()
            })
            .collect();
        assert_eq!(
            paths,
            [["demo.sub.a", "demo.sub.b"], ["demo.sub.c", "demo.sub.d"]]
        );
    }
}
