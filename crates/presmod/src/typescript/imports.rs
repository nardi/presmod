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
