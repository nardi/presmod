//! Contains `collect_cpp_includes`, which reads the `#include` directives of a C/C++ file
//! into the import bindings that the project index resolves.
//!
//! The summary of a file must not depend on the other files of the project, so that the
//! cache can keep it. The resolution of an `#include` directive is therefore lexical.
//! A name between quotes without a `/` is relative to the directory of the including
//! file. Any other name is relative to the project, and the resolution removes a leading
//! `include` or `src` directory and a directory with the name of the package. A header
//! that is found through another include path of the compiler is not found, and the
//! index ignores the directive, as it ignores a dependency outside the project.

use crate::cpp::layout::normalize_cpp_directory;
use crate::cpp_syntax::CppInclude;
use crate::imports::{ImportBinding, ImportLocation, ImportSummary, ModuleFile};

/// The extensions that the resolution removes from the name of an included file.
const MODULE_EXTENSIONS: [&str; 8] = ["h", "hh", "hpp", "hxx", "c", "cc", "cpp", "cxx"];

/// The file that contains the directives, as far as the resolution needs it.
pub struct IncludeScope<'a> {
    /// The name of the top-level package.
    pub package: &'a str,
    /// The module path of the including file, or `None` for a test file.
    pub module_path: Option<&'a str>,
}

impl IncludeScope<'_> {
    /// Returns the directory of the including file, as the components of a module path
    /// below the package. The result is `None` for a test file.
    fn find_directory(&self) -> Option<Vec<&str>> {
        let mut components: Vec<&str> = self.module_path?.split('.').collect();
        // The last component is the name of the module, and the first is the package.
        components.pop();
        Some(components.into_iter().skip(1).collect())
    }
}

/// Returns the module path of the file that `include` names, or `None` if the name cannot
/// refer to a module of the project.
///
/// The name of a standard header, such as `vector`, has no extension and no directory, and
/// the result for it is `None`.
pub fn resolve_include(include: &CppInclude, scope: &IncludeScope<'_>) -> Option<String> {
    let target = include.target.as_str();
    let (directory, name) = target.rsplit_once('/').unwrap_or(("", target));
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    if !MODULE_EXTENSIONS.contains(&extension) {
        return None;
    }
    let is_relative = !include.angle
        && (!target.contains('/') || directory.starts_with('.'))
        && scope.module_path.is_some();
    let mut components: Vec<String> = if is_relative {
        let mut base: Vec<String> = scope
            .find_directory()?
            .into_iter()
            .map(str::to_owned)
            .collect();
        for part in directory.split('/').filter(|part| !part.is_empty()) {
            match part {
                "." => {}
                ".." => {
                    base.pop()?;
                }
                other => base.push(other.replace('.', "_")),
            }
        }
        base
    } else {
        normalize_cpp_directory(directory, scope.package)
            .split('/')
            .filter(|part| !part.is_empty())
            .map(|part| part.replace('.', "_"))
            .collect()
    };
    components.insert(0, scope.package.to_owned());
    components.push(stem.replace('.', "_"));
    Some(components.join("."))
}

/// Returns the bindings of the `#include` directives in a file, with the place of each.
///
/// A directive that names the including file itself is skipped. The directives in a
/// header are used by the interface of the module, because a declaration in the header can
/// use any of the included names. The directives in an implementation file are not.
pub fn collect_cpp_includes(
    includes: &[CppInclude],
    scope: &IncludeScope<'_>,
    is_header: bool,
) -> Vec<ImportSummary> {
    includes
        .iter()
        .filter_map(|include| {
            let module = resolve_include(include, scope)?;
            if scope.module_path == Some(module.as_str()) {
                return None;
            }
            let bound_name = module.rsplit('.').next().unwrap_or_default().to_owned();
            Some(ImportSummary {
                binding: ImportBinding::Module {
                    module: module.clone(),
                    bound_name,
                    bound_module: module,
                },
                location: ImportLocation::ModuleLevel,
                used_by_interface: is_header,
                cimport: false,
                file: ModuleFile::Primary,
                line: include.line,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Tests for the resolution of `#include` directives.

    use super::{IncludeScope, collect_cpp_includes, resolve_include};
    use crate::cpp_syntax::CppInclude;
    use crate::imports::ImportBinding;

    /// Creates an include directive.
    fn create_include(target: &str, angle: bool) -> CppInclude {
        CppInclude {
            target: target.to_owned(),
            angle,
            line: 3,
        }
    }

    /// Resolves a quoted directive in the module `demo.io.reader`.
    fn resolve_quoted(target: &str) -> Option<String> {
        let scope = IncludeScope {
            package: "demo",
            module_path: Some("demo.io.reader"),
        };
        resolve_include(&create_include(target, false), &scope)
    }

    /// A name without a directory is relative to the directory of the including file.
    #[test]
    fn a_bare_quoted_name_is_relative_to_the_includer() {
        assert_eq!(
            resolve_quoted("writer.h").as_deref(),
            Some("demo.io.writer")
        );
        assert_eq!(
            resolve_quoted("./sub/writer.h").as_deref(),
            Some("demo.io.sub.writer")
        );
        assert_eq!(
            resolve_quoted("../parser.hpp").as_deref(),
            Some("demo.parser")
        );
        assert_eq!(resolve_quoted("../../x.h"), None);
    }

    /// A name with a directory is relative to the project, without the source root and the
    /// package directory.
    #[test]
    fn a_name_with_a_directory_is_relative_to_the_project() {
        assert_eq!(
            resolve_quoted("demo/io/writer.h").as_deref(),
            Some("demo.io.writer")
        );
        assert_eq!(
            resolve_quoted("net/tcp.v2.h").as_deref(),
            Some("demo.net.tcp_v2")
        );
        let scope = IncludeScope {
            package: "demo",
            module_path: Some("demo.io.reader"),
        };
        let angle = create_include("demo/parser.h", true);
        assert_eq!(
            resolve_include(&angle, &scope).as_deref(),
            Some("demo.parser")
        );
        let bare_angle = create_include("parser.h", true);
        assert_eq!(
            resolve_include(&bare_angle, &scope).as_deref(),
            Some("demo.parser")
        );
    }

    /// A name without a module extension is ignored, and a test file resolves each name from
    /// the project root.
    #[test]
    fn names_that_are_not_modules_are_ignored() {
        assert_eq!(resolve_quoted("vector"), None);
        assert_eq!(resolve_quoted("data.inc"), None);
        let scope = IncludeScope {
            package: "demo",
            module_path: None,
        };
        let include = create_include("parser.h", false);
        assert_eq!(
            resolve_include(&include, &scope).as_deref(),
            Some("demo.parser")
        );
    }

    /// The function `collect_cpp_includes` creates a module binding for each directive and
    /// skips a directive that names the including file.
    #[test]
    fn includes_become_module_bindings() {
        let scope = IncludeScope {
            package: "demo",
            module_path: Some("demo.io.reader"),
        };
        let includes = [
            create_include("reader.h", false),
            create_include("writer.h", false),
            create_include("vector", true),
        ];
        let summaries = collect_cpp_includes(&includes, &scope, true);
        assert_eq!(summaries.len(), 1);
        assert!(summaries[0].used_by_interface);
        assert_eq!(summaries[0].line, 3);
        assert_eq!(
            summaries[0].binding,
            ImportBinding::Module {
                module: "demo.io.writer".to_owned(),
                bound_name: "writer".to_owned(),
                bound_module: "demo.io.writer".to_owned(),
            }
        );
        let implementation = collect_cpp_includes(&includes, &scope, false);
        assert!(!implementation[0].used_by_interface);
    }
}
