//! Contains `collect_rust_imports`, which reads the `use` declarations of a Rust file
//! into the import bindings that the project index resolves.
//!
//! A binding names a module path with `.` as the separator, which the project index uses
//! for all languages. The paths `crate`, `self` and `super` are replaced with module paths here,
//! because the summary of a file cannot refer to its position in the module tree. A path
//! that starts with another name refers to a child module of the file if the file
//! declares the module, and to a dependency otherwise.

use std::collections::HashSet;

use syn::{Item, UseTree};

use crate::imports::{ImportBinding, ImportLocation, ImportSummary};
use crate::rust_syntax::find_start_line;

/// The module in which a `use` declaration is, with the names that it can start a path with.
pub struct UseScope<'a> {
    /// The module path of the scope, with `.` as the separator.
    pub module_path: String,
    /// The names of the child modules that the file declares in the scope.
    pub child_modules: &'a HashSet<String>,
}

impl UseScope<'_> {
    /// Returns the module path that the first segments of a `use` path refer to, and the
    /// number of segments that it consumes.
    fn resolve_prefix(&self, segments: &[String]) -> (Vec<String>, usize) {
        let crate_name = self.module_path.split('.').next().unwrap_or_default();
        let mut current: Vec<String> = self.module_path.split('.').map(str::to_owned).collect();
        match segments.first().map(String::as_str) {
            Some("crate") => (vec![crate_name.to_owned()], 1),
            Some("self") => (current, 1),
            Some("super") => {
                let mut consumed = 0;
                while segments.get(consumed).map(String::as_str) == Some("super") {
                    current.pop();
                    consumed += 1;
                }
                (current, consumed)
            }
            Some(first) if self.child_modules.contains(first) => (current, 0),
            _ => (Vec::new(), 0),
        }
    }
}

/// A name or a glob at the end of a `use` tree.
enum UseLeaf {
    /// A name, with its path and the name that it binds.
    Name { path: Vec<String>, bound: String },
    /// A glob, with the path of the module.
    Glob { path: Vec<String> },
}

/// Adds the leaves of a `use` tree to `leaves`, with `prefix` as the path before the tree.
fn flatten_use_tree(tree: &UseTree, prefix: &[String], leaves: &mut Vec<UseLeaf>) {
    match tree {
        UseTree::Path(path) => {
            let mut next = prefix.to_vec();
            next.push(path.ident.to_string());
            flatten_use_tree(&path.tree, &next, leaves);
        }
        UseTree::Name(name) => {
            let identifier = name.ident.to_string();
            let mut path = prefix.to_vec();
            // `use a::b::{self}` binds the name `b`.
            if identifier != "self" || path.is_empty() {
                path.push(identifier);
            }
            let bound = path.last().cloned().unwrap_or_default();
            leaves.push(UseLeaf::Name { path, bound });
        }
        UseTree::Rename(rename) => {
            let identifier = rename.ident.to_string();
            let mut path = prefix.to_vec();
            if identifier != "self" || path.is_empty() {
                path.push(identifier);
            }
            leaves.push(UseLeaf::Name {
                path,
                bound: rename.rename.to_string(),
            });
        }
        UseTree::Glob(_) => leaves.push(UseLeaf::Glob {
            path: prefix.to_vec(),
        }),
        UseTree::Group(group) => {
            for item in &group.items {
                flatten_use_tree(item, prefix, leaves);
            }
        }
    }
}

/// Creates the import bindings for one `use` tree.
pub fn create_use_bindings(tree: &UseTree, scope: &UseScope<'_>) -> Vec<ImportBinding> {
    let mut leaves = Vec::new();
    flatten_use_tree(tree, &[], &mut leaves);
    leaves
        .into_iter()
        .map(|leaf| {
            let (path, bound) = match leaf {
                UseLeaf::Name { path, bound } => (path, Some(bound)),
                UseLeaf::Glob { path } => (path, None),
            };
            let (mut resolved, consumed) = scope.resolve_prefix(&path);
            resolved.extend(path[consumed..].iter().cloned());
            match bound {
                None => ImportBinding::Star {
                    module: resolved.join("."),
                },
                Some(bound_name) if resolved.len() <= 1 => ImportBinding::Module {
                    module: resolved.join("."),
                    bound_name,
                    bound_module: resolved.join("."),
                },
                Some(bound_name) => {
                    let name = resolved.pop().unwrap_or_default();
                    ImportBinding::Name {
                        module: resolved.join("."),
                        name,
                        bound_name,
                    }
                }
            }
        })
        .collect()
}

/// Returns the names of the modules that `items` declare.
pub fn find_child_modules(items: &[Item]) -> HashSet<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Mod(module) => Some(module.ident.to_string()),
            _ => None,
        })
        .collect()
}

/// Returns the bindings of the `use` declarations in `items`, with the place of each.
///
/// The declarations in function bodies are not read. A nested module is read with its
/// own scope, in which `super` refers to the module that contains it.
pub fn collect_rust_imports(items: &[Item], scope: &UseScope<'_>) -> Vec<ImportSummary> {
    let mut imports = Vec::new();
    for item in items {
        if let Item::Use(declaration) = item {
            let line = find_start_line(syn::spanned::Spanned::span(declaration));
            for binding in create_use_bindings(&declaration.tree, scope) {
                imports.push(ImportSummary {
                    binding,
                    location: ImportLocation::ModuleLevel,
                    used_by_interface: false,
                    cimport: false,
                    file: crate::imports::ModuleFile::Primary,
                    line,
                });
            }
        }
    }
    imports
}

/// Returns the bindings of the `use` declarations in the chapters of a `tests` module,
/// which are the modules that `items` declare with a body.
///
/// `module_path` is the module path of the module that contains `items`. A module inside a
/// chapter is read as well.
pub fn collect_chapter_imports(items: &[Item], module_path: &str) -> Vec<ImportSummary> {
    let mut imports = Vec::new();
    for item in items {
        let Item::Mod(chapter) = item else {
            continue;
        };
        let Some((_, content)) = &chapter.content else {
            continue;
        };
        let child_modules = find_child_modules(content);
        let scope = UseScope {
            module_path: format!("{module_path}.{}", chapter.ident),
            child_modules: &child_modules,
        };
        imports.extend(
            collect_rust_imports(content, &scope)
                .into_iter()
                .map(|import| ImportSummary {
                    location: ImportLocation::Chapter,
                    ..import
                }),
        );
        imports.extend(collect_chapter_imports(content, &scope.module_path));
    }
    imports
}

#[cfg(test)]
mod tests {
    //! Tests for the resolution of the paths in `use` declarations.

    use super::{
        UseScope, collect_chapter_imports, collect_rust_imports, create_use_bindings,
        find_child_modules,
    };
    use crate::imports::ImportBinding;
    use crate::imports::ImportLocation;
    use std::collections::HashSet;
    use syn::Item;

    /// Returns the bindings for the `use` declaration `text` in the module `demo.a.b`.
    fn bind(text: &str, children: &[&str]) -> Vec<ImportBinding> {
        let file = syn::parse_file(text).unwrap();
        let Item::Use(declaration) = &file.items[0] else {
            panic!("The text is not a `use` declaration.");
        };
        let child_modules = children.iter().map(|name| (*name).to_owned()).collect();
        let scope = UseScope {
            module_path: "demo.a.b".to_owned(),
            child_modules: &child_modules,
        };
        create_use_bindings(&declaration.tree, &scope)
    }

    /// A name from the crate, from the parent and from a dependency resolve to paths.
    #[test]
    fn crate_super_and_dependency_paths_resolve() {
        let name = |module: &str, name: &str, bound: &str| ImportBinding::Name {
            module: module.to_owned(),
            name: name.to_owned(),
            bound_name: bound.to_owned(),
        };
        assert_eq!(
            bind("use crate::x::Thing;", &[]),
            [name("demo.x", "Thing", "Thing")]
        );
        assert_eq!(
            bind("use super::Other as Renamed;", &[]),
            [name("demo.a", "Other", "Renamed")]
        );
        assert_eq!(
            bind("use std::fs::{self, File};", &[]),
            [name("std", "fs", "fs"), name("std.fs", "File", "File")]
        );
        assert_eq!(
            bind("use inner::Item;", &["inner"]),
            [name("demo.a.b.inner", "Item", "Item")]
        );
    }

    /// A glob binds no name.
    #[test]
    fn a_glob_is_a_star_import() {
        assert_eq!(
            bind("use super::*;", &[]),
            [ImportBinding::Star {
                module: "demo.a".to_owned()
            }]
        );
    }

    /// A renamed import of a path with one segment binds the new name to the module.
    #[test]
    fn a_renamed_top_level_path_binds_a_module() {
        assert_eq!(
            bind("use serde as json;", &[]),
            [ImportBinding::Module {
                module: "serde".to_owned(),
                bound_name: "json".to_owned(),
                bound_module: "serde".to_owned(),
            }]
        );
    }

    /// A file with a child module has bindings for its module-level `use` declarations only.
    #[test]
    fn child_modules_and_module_level_imports_are_collected() {
        let file = syn::parse_file(
            "mod inner;\n\nuse inner::Item;\nuse super::*;\n\nfn run() {\n    use std::fs::File;\n}\n",
        )
        .unwrap();
        let child_modules = find_child_modules(&file.items);
        assert_eq!(child_modules, HashSet::from(["inner".to_owned()]));
        let scope = UseScope {
            module_path: "demo.a.b".to_owned(),
            child_modules: &child_modules,
        };
        let imports = collect_rust_imports(&file.items, &scope);
        let expected = [
            (
                ImportBinding::Name {
                    module: "demo.a.b.inner".to_owned(),
                    name: "Item".to_owned(),
                    bound_name: "Item".to_owned(),
                },
                3,
            ),
            (
                ImportBinding::Star {
                    module: "demo.a".to_owned(),
                },
                4,
            ),
        ];
        assert_eq!(imports.len(), expected.len());
        for (import, (binding, line)) in imports.iter().zip(expected) {
            assert_eq!(import.binding, binding);
            assert_eq!(import.line, line);
            assert_eq!(import.location, ImportLocation::ModuleLevel);
        }
    }

    /// Chapter imports have the scope of their chapter, and a module without a body has none.
    #[test]
    fn chapter_imports_resolve_from_the_chapter() {
        let file = syn::parse_file(
            "use super::top;\n\nmod chapter {\n    use super::super::shared;\n}\n\nmod external;\n",
        )
        .unwrap();
        let imports = collect_chapter_imports(&file.items, "demo.a.tests");
        assert_eq!(imports.len(), 1);
        assert_eq!(
            imports[0].binding,
            ImportBinding::Name {
                module: "demo.a".to_owned(),
                name: "shared".to_owned(),
                bound_name: "shared".to_owned(),
            }
        );
        assert_eq!(imports[0].location, ImportLocation::Chapter);
    }

    /// Text that is not a `use` declaration makes the helper panic.
    #[test]
    #[should_panic(expected = "The text is not a `use` declaration.")]
    fn a_non_use_item_is_rejected_by_the_helper() {
        bind("fn f() {}", &[]);
    }
}
