//! Contains `resolve_specifier`, which maps the specifier of an import to a module path,
//! and `collect_typescript_imports`, which lists the imports of a file.
//!
//! The summary of a file must not depend on the other files of the project, so that the
//! cache can keep it. The resolution is therefore lexical. A relative specifier is resolved
//! against the path of the importing file. Any other specifier stays as written, so a path
//! alias from `tsconfig.json` does not resolve.

use crate::imports::{ImportBinding, ImportLocation, ImportSummary, ModuleFile};
use crate::js_syntax::{JsExportSource, JsFile, JsImportBinding};
use crate::language::{normalize_script_name, strip_script_extension};
use crate::layout::{split_path, strip_directory};
use crate::summaries::SpecifierScope;

/// Returns the module path of the file that `specifier` names, or `None` if the specifier
/// is not relative or points outside the package.
pub fn resolve_specifier(
    specifier: &str,
    source_path: &str,
    scope: &SpecifierScope<'_>,
) -> Option<String> {
    if !(specifier == "."
        || specifier == ".."
        || specifier.starts_with("./")
        || specifier.starts_with("../"))
    {
        return None;
    }
    let mut components: Vec<&str> = split_path(source_path)
        .0
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in specifier.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            other => components.push(other),
        }
    }
    let path = components.join("/");
    let relative = if path == scope.package_root {
        ""
    } else {
        strip_directory(&path, scope.package_root)?
    };
    let relative = strip_script_extension(relative).unwrap_or(relative);
    let mut parts: Vec<String> = relative
        .split('/')
        .filter(|part| !part.is_empty())
        .map(normalize_script_name)
        .collect();
    if parts.last().is_some_and(|last| last == "index") {
        parts.pop();
    }
    parts.insert(0, scope.package.to_owned());
    Some(parts.join("."))
}

/// Returns the imports and the re-exports of a file.
///
/// A specifier that does not resolve keeps its text as the module, so the index treats it
/// as external. An `import type` statement is an import for type checking, and an
/// `import()` expression is an import in a function.
pub fn collect_typescript_imports(
    file: &JsFile,
    source_path: &str,
    scope: &SpecifierScope<'_>,
) -> Vec<ImportSummary> {
    let resolve = |specifier: &str| {
        resolve_specifier(specifier, source_path, scope).unwrap_or_else(|| specifier.to_owned())
    };
    let create = |binding, location, line| ImportSummary {
        binding,
        location,
        used_by_interface: false,
        cimport: false,
        file: ModuleFile::Primary,
        line,
    };
    let mut imports = Vec::new();
    for import in &file.imports {
        let module = resolve(&import.specifier);
        let binding = match &import.binding {
            JsImportBinding::Default { local } => ImportBinding::Name {
                module,
                name: "default".to_owned(),
                bound_name: local.clone(),
            },
            JsImportBinding::Name { imported, local } => ImportBinding::Name {
                module,
                name: imported.clone(),
                bound_name: local.clone(),
            },
            JsImportBinding::Namespace { local } => ImportBinding::Module {
                module: module.clone(),
                bound_name: local.clone(),
                bound_module: module,
            },
            // The name of a module is not a name that code can use, so this binding adds no
            // name to the file.
            JsImportBinding::SideEffect => ImportBinding::Module {
                module: module.clone(),
                bound_name: String::new(),
                bound_module: module,
            },
        };
        let location = if import.type_only {
            ImportLocation::TypeChecking
        } else if import.is_dynamic {
            ImportLocation::Function
        } else {
            ImportLocation::ModuleLevel
        };
        imports.push(create(binding, location, import.line));
    }
    for export in &file.exports {
        let binding = match &export.source {
            JsExportSource::Local { .. } => continue,
            JsExportSource::From { module, name } => ImportBinding::Name {
                module: resolve(module),
                name: name.clone(),
                bound_name: export.name.clone(),
            },
            JsExportSource::Namespace { module } => {
                let module = resolve(module);
                ImportBinding::Module {
                    module: module.clone(),
                    bound_name: export.name.clone(),
                    bound_module: module,
                }
            }
            JsExportSource::Star { module } => ImportBinding::Star {
                module: resolve(module),
            },
        };
        let location = if export.type_only {
            ImportLocation::TypeChecking
        } else {
            ImportLocation::ModuleLevel
        };
        imports.push(create(binding, location, export.line));
    }
    imports
}

#[cfg(test)]
mod tests {
    //! Tests for the resolution of specifiers and the imports of JavaScript and TypeScript files.

    use super::{collect_typescript_imports, resolve_specifier};
    use crate::imports::{ImportBinding, ImportLocation};
    use crate::js_syntax::parse_js;
    use crate::summaries::SpecifierScope;

    /// The scope of a project with the package `demo` in the directory `src`.
    const SCOPE: SpecifierScope<'static> = SpecifierScope {
        package: "demo",
        package_root: "src",
    };

    /// Returns the binding, the location and the line of each import in `text`, which is the
    /// content of `src/a.ts`.
    fn list_imports(text: &str) -> Vec<(ImportBinding, ImportLocation, u32)> {
        let file = parse_js("src/a.ts", text);
        collect_typescript_imports(&file, "src/a.ts", &SCOPE)
            .into_iter()
            .map(|import| (import.binding, import.location, import.line))
            .collect()
    }

    /// A relative specifier resolves to the dotted module path of the file it names.
    #[test]
    fn relative_specifiers_resolve_to_dotted_module_paths() {
        assert_eq!(
            resolve_specifier("./b", "src/a.ts", &SCOPE).as_deref(),
            Some("demo.b")
        );
        assert_eq!(
            resolve_specifier("./util/index.js", "src/a.ts", &SCOPE).as_deref(),
            Some("demo.util")
        );
        assert_eq!(
            resolve_specifier("../x", "src/sub/a.ts", &SCOPE).as_deref(),
            Some("demo.x")
        );
        assert_eq!(
            resolve_specifier("./a.utils.js", "src/a.ts", &SCOPE).as_deref(),
            Some("demo.a_utils")
        );
        assert_eq!(
            resolve_specifier(".", "src/index.ts", &SCOPE).as_deref(),
            Some("demo")
        );
    }

    /// A specifier that is not relative, such as a package name, does not resolve.
    #[test]
    fn package_specifiers_do_not_resolve() {
        assert_eq!(resolve_specifier("react", "src/a.ts", &SCOPE), None);
        assert_eq!(resolve_specifier("@acme/tool", "src/a.ts", &SCOPE), None);
    }

    /// A relative specifier that leaves the project root or the package root does not resolve.
    #[test]
    fn specifiers_outside_the_package_do_not_resolve() {
        assert_eq!(resolve_specifier("../x", "a.ts", &SCOPE), None);
        assert_eq!(resolve_specifier("../../x", "src/a.ts", &SCOPE), None);
        assert_eq!(resolve_specifier("../lib/x", "src/a.ts", &SCOPE), None);
    }

    /// A package without a package root resolves the paths from the project root.
    #[test]
    fn a_package_at_the_project_root_resolves_from_the_root() {
        let scope = SpecifierScope {
            package: "demo",
            package_root: "",
        };
        assert_eq!(
            resolve_specifier("./lib/b.js", "a.ts", &scope).as_deref(),
            Some("demo.lib.b")
        );
    }

    /// Default, named and namespace imports bind their names, and a side-effect import binds none.
    #[test]
    fn default_named_and_namespace_imports_bind_names() {
        let imports = list_imports(
            "import def from \"./def\";\nimport { one as uno } from \"./named\";\nimport * as all from \"./all\";\nimport \"./effect\";\n",
        );
        assert_eq!(
            imports,
            [
                (
                    ImportBinding::Name {
                        module: "demo.def".to_owned(),
                        name: "default".to_owned(),
                        bound_name: "def".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    1,
                ),
                (
                    ImportBinding::Name {
                        module: "demo.named".to_owned(),
                        name: "one".to_owned(),
                        bound_name: "uno".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    2,
                ),
                (
                    ImportBinding::Module {
                        module: "demo.all".to_owned(),
                        bound_name: "all".to_owned(),
                        bound_module: "demo.all".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    3,
                ),
                (
                    ImportBinding::Module {
                        module: "demo.effect".to_owned(),
                        bound_name: String::new(),
                        bound_module: "demo.effect".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    4,
                ),
            ]
        );
    }

    /// A type-only import is in the type checking location, and an `import()` call is in a function.
    #[test]
    fn type_only_and_dynamic_imports_have_their_locations() {
        let imports = list_imports(
            "import type { Shape } from \"./types\";\nexport function load() {\n    return import(\"./lazy\");\n}\n",
        );
        let locations: Vec<ImportLocation> = imports.iter().map(|import| import.1).collect();
        assert_eq!(
            locations,
            [ImportLocation::TypeChecking, ImportLocation::Function]
        );
        assert_eq!(
            imports[1].0,
            ImportBinding::Module {
                module: "demo.lazy".to_owned(),
                bound_name: String::new(),
                bound_module: "demo.lazy".to_owned(),
            }
        );
    }

    /// A re-export is an import, and a re-export of a local name is not.
    #[test]
    fn re_exports_are_imports_and_local_exports_are_not() {
        let imports = list_imports(
            "export { local };\nexport { a as b } from \"./re\";\nexport * from \"./star\";\nexport * as ns from \"./space\";\nexport type { U } from \"./types\";\nconst local = 1;\n",
        );
        assert_eq!(
            imports,
            [
                (
                    ImportBinding::Name {
                        module: "demo.re".to_owned(),
                        name: "a".to_owned(),
                        bound_name: "b".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    2,
                ),
                (
                    ImportBinding::Star {
                        module: "demo.star".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    3,
                ),
                (
                    ImportBinding::Module {
                        module: "demo.space".to_owned(),
                        bound_name: "ns".to_owned(),
                        bound_module: "demo.space".to_owned(),
                    },
                    ImportLocation::ModuleLevel,
                    4,
                ),
                (
                    ImportBinding::Name {
                        module: "demo.types".to_owned(),
                        name: "U".to_owned(),
                        bound_name: "U".to_owned(),
                    },
                    ImportLocation::TypeChecking,
                    5,
                ),
            ]
        );
    }

    /// A specifier that does not resolve keeps its text as the module of the import.
    #[test]
    fn an_unresolved_specifier_keeps_its_text() {
        let imports =
            list_imports("import React from \"react\";\nexport { x } from \"../../outside\";\n");
        assert_eq!(
            imports[0].0,
            ImportBinding::Name {
                module: "react".to_owned(),
                name: "default".to_owned(),
                bound_name: "React".to_owned(),
            }
        );
        assert_eq!(
            imports[1].0,
            ImportBinding::Name {
                module: "../../outside".to_owned(),
                name: "x".to_owned(),
                bound_name: "x".to_owned(),
            }
        );
    }
}
