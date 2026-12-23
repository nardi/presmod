//! Contains `collect_imports`, which reads the import statements in a Python file.
//!
//! The relative imports depend on the package of the file, so the caller passes the base
//! for them. The result uses the types in `imports.rs`, which do not depend on the language.

use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::Ranged;

use crate::imports::{ImportBinding, ImportLocation, ImportSummary};
use crate::sources::SourceFile;

/// The base for relative imports in a file.
#[derive(Clone, Copy)]
pub enum RelativeImportBase<'p> {
    /// The file is a source module in the package with this dotted path.
    Package(&'p str),
    /// The file is a test file. Its relative imports refer to files outside the package.
    TestFile,
}

/// Returns the absolute module path for an import with `level` leading dots.
pub(crate) fn resolve_relative_module(
    base: RelativeImportBase<'_>,
    level: u32,
    module: Option<&str>,
) -> String {
    if level == 0 {
        return module.unwrap_or_default().to_owned();
    }
    let RelativeImportBase::Package(package) = base else {
        // A relative import in a test file keeps its dots, so it resolves to no module.
        let mut path = ".".repeat(level as usize);
        path.push_str(module.unwrap_or_default());
        return path;
    };
    let mut parts: Vec<&str> = package.split('.').collect();
    parts.truncate(parts.len().saturating_sub(level as usize - 1));
    let mut path = parts.join(".");
    if let Some(module) = module {
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(module);
    }
    path
}

/// Returns the module that an import statement names in Cython pure Python mode, and
/// whether the statement is a `cython.cimports` import.
///
/// In this mode, `from cython.cimports.pkg.mod import name` is a `cimport` from
/// `pkg.mod`. Any other module path is returned unchanged with `false`.
fn resolve_cython_cimports(module: String) -> (String, bool) {
    match module.strip_prefix("cython.cimports.") {
        Some(imported) => (imported.to_owned(), true),
        None => (module, false),
    }
}

/// Returns whether an `if` test is `TYPE_CHECKING` or an attribute named `TYPE_CHECKING`.
fn is_type_checking_test(test: &Expr) -> bool {
    match test {
        Expr::Name(name) => name.id.as_str() == "TYPE_CHECKING",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "TYPE_CHECKING",
        _ => false,
    }
}

/// Returns the import bindings in a file, in source order.
pub fn collect_imports(source: &SourceFile, base: RelativeImportBase<'_>) -> Vec<ImportSummary> {
    let mut imports = Vec::new();
    collect_body_imports(
        source,
        base,
        source.statements(),
        ImportLocation::ModuleLevel,
        &mut imports,
    );
    imports
}

/// Adds the imports in one body, and in the bodies nested in it, to `imports`.
fn collect_body_imports(
    source: &SourceFile,
    base: RelativeImportBase<'_>,
    body: &[Stmt],
    location: ImportLocation,
    imports: &mut Vec<ImportSummary>,
) {
    let nested_location = |inner: ImportLocation| match location {
        ImportLocation::ModuleLevel => inner,
        _ => location,
    };
    for statement in body {
        // The recovered Python parse reads `cdef extern from *:` as `from *`, which is
        // not a Python import.
        if source.is_in_cython_extern(statement.range().start()) {
            continue;
        }
        let line = source.line_number(statement.range().start());
        let mut push = |binding, cimport| {
            imports.push(ImportSummary {
                binding,
                location,
                used_by_interface: false,
                cimport,
                file: crate::imports::ModuleFile::Primary,
                line,
            });
        };
        match statement {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let written = alias.name.as_str();
                    let (module, cimport) = resolve_cython_cimports(written.to_owned());
                    let (bound_name, bound_module) = match &alias.asname {
                        Some(asname) => (asname.as_str().to_owned(), module.clone()),
                        None => {
                            let first = written.split('.').next().unwrap_or_default().to_owned();
                            (first.clone(), first)
                        }
                    };
                    push(
                        ImportBinding::Module {
                            module,
                            bound_name,
                            bound_module,
                        },
                        cimport,
                    );
                }
            }
            Stmt::ImportFrom(import) => {
                let (module, cimport) = resolve_cython_cimports(resolve_relative_module(
                    base,
                    import.level,
                    import.module.as_ref().map(|module| module.as_str()),
                ));
                for alias in &import.names {
                    let name = alias.name.as_str();
                    if name == "*" {
                        push(
                            ImportBinding::Star {
                                module: module.clone(),
                            },
                            cimport,
                        );
                        continue;
                    }
                    let bound_name = alias.asname.as_ref().map_or(name, |asname| asname.as_str());
                    push(
                        ImportBinding::Name {
                            module: module.clone(),
                            name: name.to_owned(),
                            bound_name: bound_name.to_owned(),
                        },
                        cimport,
                    );
                }
            }
            Stmt::FunctionDef(function) => {
                collect_body_imports(
                    source,
                    base,
                    &function.body,
                    ImportLocation::Function,
                    imports,
                );
            }
            Stmt::ClassDef(class) => {
                collect_body_imports(source, base, &class.body, location, imports)
            }
            Stmt::If(if_statement) => {
                let body_location = if is_type_checking_test(&if_statement.test) {
                    nested_location(ImportLocation::TypeChecking)
                } else {
                    location
                };
                collect_body_imports(source, base, &if_statement.body, body_location, imports);
                for clause in &if_statement.elif_else_clauses {
                    collect_body_imports(source, base, &clause.body, location, imports);
                }
            }
            Stmt::Try(try_statement) => {
                collect_body_imports(source, base, &try_statement.body, location, imports);
                for handler in &try_statement.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                    collect_body_imports(source, base, &handler.body, location, imports);
                }
                collect_body_imports(source, base, &try_statement.orelse, location, imports);
                collect_body_imports(source, base, &try_statement.finalbody, location, imports);
            }
            Stmt::With(with_statement) => {
                collect_body_imports(source, base, &with_statement.body, location, imports)
            }
            Stmt::For(for_statement) => {
                collect_body_imports(source, base, &for_statement.body, location, imports);
                collect_body_imports(source, base, &for_statement.orelse, location, imports);
            }
            Stmt::While(while_statement) => {
                collect_body_imports(source, base, &while_statement.body, location, imports);
                collect_body_imports(source, base, &while_statement.orelse, location, imports);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows how import statements bind names and how their places are recorded.
    use super::{RelativeImportBase, collect_imports, resolve_relative_module};
    use crate::imports::ImportBinding;
    use crate::imports::ImportLocation;
    use crate::imports::ImportSummary;
    use crate::language::Language;
    use crate::sources::SourceFile;

    fn imports(source: &str, base: RelativeImportBase<'_>) -> Vec<ImportSummary> {
        let file = SourceFile::parse(Language::Python, "a.py".to_owned(), source.to_owned());
        collect_imports(&file, base)
    }

    /// Each import statement binds the names that it adds to the module namespace.
    #[test]
    fn import_statements_bind_names() {
        let found = imports(
            "import a.b\nimport a.b as c\nfrom . import d\nfrom ..e import f as g\nfrom h import *\n",
            RelativeImportBase::Package("demo.sub"),
        );
        let bindings: Vec<ImportBinding> = found.into_iter().map(|import| import.binding).collect();
        assert_eq!(
            bindings,
            [
                ImportBinding::Module {
                    module: "a.b".to_owned(),
                    bound_name: "a".to_owned(),
                    bound_module: "a".to_owned()
                },
                ImportBinding::Module {
                    module: "a.b".to_owned(),
                    bound_name: "c".to_owned(),
                    bound_module: "a.b".to_owned()
                },
                ImportBinding::Name {
                    module: "demo.sub".to_owned(),
                    name: "d".to_owned(),
                    bound_name: "d".to_owned()
                },
                ImportBinding::Name {
                    module: "demo.e".to_owned(),
                    name: "f".to_owned(),
                    bound_name: "g".to_owned()
                },
                ImportBinding::Star {
                    module: "h".to_owned()
                },
            ]
        );
        assert_eq!(bindings[4].bound_name(), None);
        assert_eq!(
            resolve_relative_module(RelativeImportBase::Package("demo"), 3, Some("x")),
            "x"
        );
        assert_eq!(
            resolve_relative_module(RelativeImportBase::Package("demo"), 2, None),
            ""
        );
    }

    /// A `cython.cimports` import in pure Python mode names the module that it imports and
    /// marks the import as a `cimport`.
    #[test]
    fn cython_cimports_name_the_imported_module() {
        let found = imports(
            "from cython.cimports.pkg.mod import f\nfrom cython.cimports.pkg.mod import *\nimport cython.cimports.pkg.mod as m\nimport cython.cimports.pkg.mod\nimport cython\nfrom cython import int\n",
            RelativeImportBase::TestFile,
        );
        let cimport_flags: Vec<bool> = found.iter().map(|import| import.cimport).collect();
        assert_eq!(cimport_flags, [true, true, true, true, false, false]);
        let bindings: Vec<ImportBinding> = found.into_iter().map(|import| import.binding).collect();
        assert_eq!(
            bindings,
            [
                ImportBinding::Name {
                    module: "pkg.mod".to_owned(),
                    name: "f".to_owned(),
                    bound_name: "f".to_owned()
                },
                ImportBinding::Star {
                    module: "pkg.mod".to_owned(),
                },
                ImportBinding::Module {
                    module: "pkg.mod".to_owned(),
                    bound_name: "m".to_owned(),
                    bound_module: "pkg.mod".to_owned()
                },
                ImportBinding::Module {
                    module: "pkg.mod".to_owned(),
                    bound_name: "cython".to_owned(),
                    bound_module: "cython".to_owned()
                },
                ImportBinding::Module {
                    module: "cython".to_owned(),
                    bound_name: "cython".to_owned(),
                    bound_module: "cython".to_owned()
                },
                ImportBinding::Name {
                    module: "cython".to_owned(),
                    name: "int".to_owned(),
                    bound_name: "int".to_owned()
                },
            ]
        );
    }

    /// A relative import in a test file keeps its leading dots in the module name.
    #[test]
    fn relative_imports_in_test_files_keep_their_dots() {
        let found = imports("from ...conftest import X\n", RelativeImportBase::TestFile);
        assert_eq!(
            found[0].binding,
            ImportBinding::Name {
                module: "...conftest".to_owned(),
                name: "X".to_owned(),
                bound_name: "X".to_owned()
            }
        );
    }

    /// Each import gets a location that depends on the block that contains it.
    #[test]
    fn import_locations_follow_the_blocks() {
        let found = imports(
            "\
import typing
if typing.TYPE_CHECKING:
    import a
    def f():
        import f_inner
elif x:
    import b
else:
    import c
try:
    import d
except ImportError:
    import e
else:
    import f
finally:
    import g
with x:
    import h
for i in x:
    import i
else:
    import j
while x:
    import k
else:
    import l
class C:
    import m
    def method(self):
        import n
if TYPE_CHECKING:
    if x:
        import o
def g():
    if TYPE_CHECKING:
        import p
x = 1
",
            RelativeImportBase::Package("demo"),
        );
        let locations: Vec<(&str, ImportLocation)> = found
            .iter()
            .map(|import| (import.binding.bound_name().unwrap(), import.location))
            .collect();
        use super::ImportLocation::*;
        assert_eq!(
            locations,
            [
                ("typing", ModuleLevel),
                ("a", TypeChecking),
                ("f_inner", Function),
                ("b", ModuleLevel),
                ("c", ModuleLevel),
                ("d", ModuleLevel),
                ("e", ModuleLevel),
                ("f", ModuleLevel),
                ("g", ModuleLevel),
                ("h", ModuleLevel),
                ("i", ModuleLevel),
                ("j", ModuleLevel),
                ("k", ModuleLevel),
                ("l", ModuleLevel),
                ("m", ModuleLevel),
                ("n", Function),
                ("o", TypeChecking),
                ("p", Function),
            ]
        );
        assert_eq!(found[1].line, 3);
    }
}
