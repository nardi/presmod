//! Contains `report_placement_violations`, which checks where the items of a Rust file
//! stand and which imports its `tests` module contains.
//!
//! The checks apply only to Rust, because they need the module system of the language.
//! They read the syntax tree of one file and the names that the index resolves, so they
//! do not depend on the poster.

use std::borrow::Cow;

use syn::{Item, ItemImpl, ItemMod, Type, UseTree};

use crate::index::{ModuleId, NameTarget, ProjectIndex};
use crate::rules::Rule;
use crate::rust::interface::is_test_configuration;
use crate::rust_syntax::find_item_bounds;
use crate::sources::SourceFile;
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Returns whether a use tree contains a glob.
fn has_glob(tree: &UseTree) -> bool {
    match tree {
        UseTree::Glob(_) => true,
        UseTree::Path(path) => has_glob(&path.tree),
        UseTree::Group(group) => group.items.iter().any(has_glob),
        UseTree::Name(_) | UseTree::Rename(_) => false,
    }
}

/// Returns the name that a type path ends with, if the type is a plain path or a
/// reference to a plain path with one segment.
fn find_type_name(type_: &Type) -> Option<String> {
    match type_ {
        Type::Path(path) if path.qself.is_none() && path.path.segments.len() == 1 => {
            path.path.get_ident().map(ToString::to_string)
        }
        Type::Reference(reference) => find_type_name(&reference.elem),
        Type::Paren(paren) => find_type_name(&paren.elem),
        _ => None,
    }
}

/// Returns the module that defines a name in the project, if the name resolves to a
/// definition.
fn find_defining_module(index: &ProjectIndex, module: ModuleId, name: &str) -> Option<ModuleId> {
    match index.resolve_attribute(module, name, 0) {
        NameTarget::Definition {
            module: defining_module,
            ..
        } => Some(defining_module),
        _ => None,
    }
}

/// Returns whether `module` is the module `target`, or the file of the package that
/// contains `target`.
fn is_module_or_package_of(index: &ProjectIndex, module: ModuleId, target: ModuleId) -> bool {
    module == target || index.module_path(module) == index.containing_package(target)
}

/// Reports `PMS004` to `PMT007` for the items of a Rust file.
pub fn report_placement_violations<'a>(
    index: &ProjectIndex,
    module: ModuleId,
    source: &SourceFile,
    sink: &mut ViolationSink<'a>,
) {
    let Some(syntax) = source.rust() else {
        return;
    };
    let file = ViolationFile::SourceModule { module };
    let items = &syntax.file.items;
    for (position, item) in items.iter().enumerate() {
        let line = ViolationLocation::Line(
            u32::try_from(find_item_bounds(item).0.line).unwrap_or(u32::MAX),
        );
        match item {
            Item::Mod(item_module) => {
                report_module_violations(item_module, position + 1 == items.len(), file, line, sink)
            }
            Item::Use(item_use) => {
                if !matches!(item_use.vis, syn::Visibility::Inherited) && has_glob(&item_use.tree) {
                    sink.report(Rule::GlobReexport, file, line, None);
                }
            }
            Item::Impl(item_impl) => {
                report_implementation_violations(index, module, item_impl, file, line, sink);
            }
            _ => {}
        }
    }
}

/// Reports `PMS004` and `PMT002` for a module item.
fn report_module_violations<'a>(
    item: &ItemMod,
    is_last: bool,
    file: ViolationFile,
    line: ViolationLocation,
    sink: &mut ViolationSink<'a>,
) {
    let name = item.ident.to_string();
    if name == "tests" {
        let is_valid =
            item.content.is_some() && item.attrs.iter().any(is_test_configuration) && is_last;
        if !is_valid {
            sink.report(Rule::MisplacedTestModule, file, line, None);
        }
        if let Some((_, content)) = &item.content {
            report_glob_imports(content, file, sink);
        }
        return;
    }
    let has_path_attribute = item
        .attrs
        .iter()
        .any(|attribute| attribute.path().is_ident("path"));
    if item.content.is_some() || has_path_attribute {
        sink.report(Rule::InlineModule, file, line, Some(Cow::Owned(name)));
    }
}

/// Reports `PMT007` for each private `use` item with a glob in `items`, and in the modules
/// that `items` declare with a body.
fn report_glob_imports<'a>(items: &[Item], file: ViolationFile, sink: &mut ViolationSink<'a>) {
    for item in items {
        match item {
            Item::Use(item_use) if has_glob(&item_use.tree) => {
                let line = ViolationLocation::Line(
                    u32::try_from(find_item_bounds(item).0.line).unwrap_or(u32::MAX),
                );
                sink.report(Rule::GlobTestImport, file, line, None);
            }
            Item::Mod(item_module) => {
                if let Some((_, content)) = &item_module.content {
                    report_glob_imports(content, file, sink);
                }
            }
            _ => {}
        }
    }
}

/// Reports `PMS005` or `PMS006` for an `impl` block.
fn report_implementation_violations<'a>(
    index: &ProjectIndex,
    module: ModuleId,
    item: &ItemImpl,
    file: ViolationFile,
    line: ViolationLocation,
    sink: &mut ViolationSink<'a>,
) {
    let type_module = find_type_name(&item.self_ty)
        .and_then(|name| find_defining_module(index, module, &name).map(|found| (name, found)));
    match &item.trait_ {
        None => {
            if let Some((name, type_module)) = type_module
                && type_module != module
            {
                sink.report(
                    Rule::DisplacedInherentImpl,
                    file,
                    line,
                    Some(Cow::Owned(name)),
                );
            }
        }
        Some((path, _)) => {
            let trait_module = path
                .get_ident()
                .map(|ident| ident.to_string())
                .and_then(|name| {
                    find_defining_module(index, module, &name).map(|found| (name, found))
                });
            let candidates: Vec<ModuleId> = [&type_module, &trait_module]
                .into_iter()
                .flatten()
                .map(|(_, found)| *found)
                .collect();
            // The check applies only when the project defines the trait or the type.
            if !candidates.is_empty()
                && !candidates
                    .iter()
                    .any(|target| is_module_or_package_of(index, module, *target))
            {
                let trait_name = path
                    .segments
                    .last()
                    .map(|segment| segment.ident.to_string())
                    .unwrap_or_default();
                let type_name = find_type_name(&item.self_ty).unwrap_or_default();
                sink.report(
                    Rule::DisplacedTraitImpl,
                    file,
                    line,
                    Some(Cow::Owned(format!("{trait_name} for {type_name}"))),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows which items in a Rust file violate the placement rules.

    use super::report_placement_violations;
    use crate::checks::{CheckSelection, check_project, find_violation_path};
    use crate::project_testing::load_memory_project;
    use crate::rules::{Rule, RuleLevel, Severity};
    use crate::settings::RuleLevels;
    use crate::violations::ViolationSink;

    /// Returns the placement violations of a Rust project, with the rule, the path and
    /// the subject for each.
    fn find_violations(files: &[(&str, &str)]) -> Vec<(Rule, String, String)> {
        let mut all_files = vec![("Cargo.toml", "[package]\nname = \"demo\"\n")];
        all_files.extend_from_slice(files);
        let project = load_memory_project(&all_files);
        let modules: Vec<_> = project.index.module_ids().collect();
        let violations = check_project(&project, &modules, &CheckSelection::All, None).unwrap();
        violations
            .iter()
            .filter(|violation| {
                matches!(
                    violation.rule,
                    Rule::InlineModule
                        | Rule::MisplacedTestModule
                        | Rule::GlobReexport
                        | Rule::DisplacedInherentImpl
                        | Rule::DisplacedTraitImpl
                        | Rule::GlobTestImport
                )
            })
            .map(|violation| {
                (
                    violation.rule,
                    find_violation_path(&project.index, violation.file).to_owned(),
                    violation.subject.as_deref().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// Returns the files of a crate with a type in `shapes` and the extra files.
    fn crate_files<'a>(lib: &'a str, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut files = vec![
            ("src/lib.rs", lib),
            (
                "src/shapes.rs",
                "//! Shapes.\n\npub struct Circle;\n\npub trait Area {}\n",
            ),
        ];
        files.extend_from_slice(extra);
        files
    }

    /// A file with only a `tests` module, a private glob import and file modules is valid.
    #[test]
    fn a_conforming_file_has_no_violation() {
        let files = crate_files(
            "//! Demo.\n\nmod shapes;\n\nuse shapes::*;\n\n#[cfg(test)]\nmod tests {\n    //! Tests.\n}\n",
            &[],
        );
        assert_eq!(find_violations(&files), []);
    }

    /// An inline module and a module with a `#[path]` attribute violate `PMS004`.
    #[test]
    fn inline_and_path_modules_are_reported() {
        let files = crate_files(
            "//! Demo.\n\nmod shapes;\n\nmod inline {\n}\n\n#[path = \"x.rs\"]\nmod other;\n",
            &[],
        );
        assert_eq!(
            find_violations(&files),
            [
                (Rule::InlineModule, "src/lib.rs".into(), "inline".into()),
                (Rule::InlineModule, "src/lib.rs".into(), "other".into()),
            ]
        );
    }

    /// A `tests` module that is not last, has no body or has no `cfg(test)` violates `PMT002`.
    #[test]
    fn a_misplaced_tests_module_is_reported() {
        let not_last = crate_files(
            "//! Demo.\n\n#[cfg(test)]\nmod tests {\n}\n\npub fn run() {}\n",
            &[],
        );
        assert_eq!(
            find_violations(&not_last),
            [(
                Rule::MisplacedTestModule,
                "src/lib.rs".into(),
                String::new()
            )]
        );
        let no_attribute = crate_files("//! Demo.\n\nmod tests {\n}\n", &[]);
        assert_eq!(find_violations(&no_attribute).len(), 1);
    }

    /// A public glob re-export violates `PMI004`, and a named re-export does not.
    #[test]
    fn a_public_glob_reexport_is_reported() {
        let files = crate_files(
            "//! Demo.\n\npub mod shapes;\n\npub use shapes::*;\npub use shapes::{Area as Other};\n",
            &[],
        );
        assert_eq!(
            find_violations(&files),
            [(Rule::GlobReexport, "src/lib.rs".into(), String::new())]
        );
    }

    /// A glob import in the tests violates `PMT007`.
    ///
    /// A glob import outside the tests and an import with names do not violate the rule.
    #[test]
    fn a_glob_import_in_the_tests_is_reported() {
        let files = crate_files(
            "//! Demo.\n\nuse std::fmt::*;\n\npub fn run() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    use std::fmt::{self, Write as _};\n\n    mod chapter {\n        use super::{self as outer, *};\n        use crate::run;\n    }\n}\n",
            &[],
        );
        assert_eq!(
            find_violations(&files),
            [
                (Rule::GlobTestImport, "src/lib.rs".into(), String::new()),
                (Rule::GlobTestImport, "src/lib.rs".into(), String::new()),
            ]
        );
    }

    /// An inherent `impl` block outside the module of its type violates `PMS005`.
    #[test]
    fn an_inherent_impl_stands_with_its_type() {
        let files = crate_files(
            "//! Demo.\n\nmod shapes;\n\nuse shapes::Circle;\n\nimpl Circle {\n    pub fn radius(&self) {}\n}\n",
            &[],
        );
        assert_eq!(
            find_violations(&files),
            [(
                Rule::DisplacedInherentImpl,
                "src/lib.rs".into(),
                "Circle".into()
            )]
        );
    }

    /// A trait `impl` block is valid in the package module of the type and not elsewhere.
    #[test]
    fn a_trait_impl_stands_in_the_package_of_its_trait_or_type() {
        let in_package = crate_files(
            "//! Demo.\n\nmod shapes;\n\nuse shapes::Circle;\n\nimpl Default for Circle {\n    fn default() -> Self {\n        Circle\n    }\n}\n",
            &[],
        );
        assert_eq!(find_violations(&in_package), []);
        let elsewhere = crate_files(
            "//! Demo.\n\nmod shapes;\nmod other;\n",
            &[(
                "src/other.rs",
                "//! Other.\n\nuse crate::shapes::Circle;\n\nimpl Default for Circle {\n    fn default() -> Self {\n        Circle\n    }\n}\n",
            )],
        );
        assert_eq!(
            find_violations(&elsewhere),
            [(
                Rule::DisplacedTraitImpl,
                "src/other.rs".into(),
                "Default for Circle".into()
            )]
        );
    }

    /// A trait `impl` block for a parenthesized reference names the type that it refers to.
    #[test]
    fn a_trait_impl_for_a_reference_names_the_referred_type() {
        let files = crate_files(
            "//! Demo.\n\nmod shapes;\nmod other;\n",
            &[(
                "src/other.rs",
                "//! Other.\n\nuse crate::shapes::Circle;\n\nimpl Default for &(Circle) {\n    fn default() -> Self {\n        &Circle\n    }\n}\n",
            )],
        );
        assert_eq!(
            find_violations(&files),
            [(
                Rule::DisplacedTraitImpl,
                "src/other.rs".into(),
                "Default for Circle".into()
            )]
        );
    }

    /// A trait `impl` block for an array type violates no rule, because the array has no name.
    #[test]
    fn a_trait_impl_for_an_array_is_not_reported() {
        let files = crate_files(
            "//! Demo.\n\nmod shapes;\nmod other;\n",
            &[(
                "src/other.rs",
                "//! Other.\n\nimpl Default for [u8; 2] {\n    fn default() -> Self {\n        [0, 0]\n    }\n}\n",
            )],
        );
        assert_eq!(find_violations(&files), []);
    }

    /// The placement report lists an inline module and a public glob re-export in source order.
    #[test]
    fn the_placement_report_lists_the_violations_of_one_file() {
        let project = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Demo.\n\nmod inline {\n}\n\npub use inline::*;\n",
            ),
        ]);
        let module = project.index.find_module("demo").unwrap();
        let source = project.module_source(module).unwrap();
        let levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        report_placement_violations(&project.index, module, source, &mut sink);
        let reported: Vec<_> = sink
            .violations
            .iter()
            .map(|violation| (violation.rule, violation.subject.as_deref()))
            .collect();
        assert_eq!(
            reported,
            [
                (Rule::InlineModule, Some("inline")),
                (Rule::GlobReexport, None)
            ]
        );
    }
}
