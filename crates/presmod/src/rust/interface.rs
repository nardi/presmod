//! Contains `collect_rust_items`, which finds the items that a Rust module defines,
//! `summarize_rust_file`, which creates the summary of a file, and
//! `create_rust_interface_section`, which applies the interface rules to a module.
//!
//! The interface of a Rust module is its set of items with a `pub` visibility, including
//! `pub(crate)`, `pub(super)` and `pub(in path)`, and the names that `pub use` and
//! `pub mod` bind. The `tests` module with `#[cfg(test)]` is not in the interface, whatever
//! its visibility is. The summary lists the interface in declaration order.

use std::collections::HashSet;

use proc_macro2::{LineColumn, Span};
use ruff_text_size::TextRange;
use syn::spanned::Spanned;
use syn::{Attribute, Expr, ExprLit, Item, ItemMod, Lit, TraitItem, Visibility};

use crate::docstrings::{Docstring, StringKind, create_summary};
use crate::imports::ImportSummary;
use crate::index::{ModuleId, NameTarget, ProjectIndex};
use crate::poster_model::{
    CoverageState, Definition, DefinitionKind, EntryOrigin, InterfaceEntry, InterfaceSection,
};
use crate::proptest_blocks::read_proptest_block;
use crate::rules::Rule;
use crate::rust::imports::{
    UseScope, collect_chapter_imports, collect_rust_imports, find_child_modules,
};
use crate::rust_syntax::{find_item_bounds, find_start_line, is_inner_attribute};
use crate::sources::SourceFile;
use crate::summaries::{AllItem, AllItems, CInterface};
use crate::summaries::{DefinitionKindName, DefinitionSummary, FileRole, FileSummary, TestModule};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// An item that a Rust module defines and that has a name.
pub struct RustItem<'a> {
    /// The item name.
    pub name: String,
    /// The keyword that introduces the item, such as `fn` or `struct`.
    pub label: &'static str,
    /// The syntax node.
    pub item: &'a Item,
    /// Whether the item is part of the interface of the module. This is the case when the
    /// visibility is not private and the item is not the `tests` module with `#[cfg(test)]`.
    pub is_interface: bool,
    /// The position of the first token after the attributes.
    pub header_start: LineColumn,
}

/// Returns the outer attributes of an item.
pub fn read_item_attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Fn(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Const(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        _ => &[],
    }
}

/// Returns whether a visibility is anything other than private.
fn is_public(visibility: &Visibility) -> bool {
    !matches!(visibility, Visibility::Inherited)
}

/// Returns the span of the visibility, or `fallback` for a private item.
fn start_span(visibility: &Visibility, fallback: Span) -> Span {
    if is_public(visibility) {
        visibility.span()
    } else {
        fallback
    }
}

/// Describes an item that has a name, or returns `None` for another item.
fn describe_item(item: &Item) -> Option<RustItem<'_>> {
    let (name, label, visibility, fallback): (String, &'static str, &Visibility, Span) = match item
    {
        Item::Fn(function) => (
            function.sig.ident.to_string(),
            "fn",
            &function.vis,
            function.sig.span(),
        ),
        Item::Struct(item) => (
            item.ident.to_string(),
            "struct",
            &item.vis,
            item.struct_token.span,
        ),
        Item::Enum(item) => (
            item.ident.to_string(),
            "enum",
            &item.vis,
            item.enum_token.span,
        ),
        Item::Union(item) => (
            item.ident.to_string(),
            "union",
            &item.vis,
            item.union_token.span,
        ),
        Item::Trait(item) => (
            item.ident.to_string(),
            "trait",
            &item.vis,
            item.unsafety
                .map_or(item.trait_token.span, |token| token.span),
        ),
        Item::Type(item) => (
            item.ident.to_string(),
            "type",
            &item.vis,
            item.type_token.span,
        ),
        Item::Const(item) if item.ident != "_" => (
            item.ident.to_string(),
            "const",
            &item.vis,
            item.const_token.span,
        ),
        Item::Static(item) => (
            item.ident.to_string(),
            "static",
            &item.vis,
            item.static_token.span,
        ),
        Item::Mod(item) => (
            item.ident.to_string(),
            "mod",
            &item.vis,
            item.unsafety
                .map_or(item.mod_token.span, |token| token.span),
        ),
        _ => return None,
    };
    Some(RustItem {
        name,
        label,
        item,
        is_interface: is_public(visibility) && read_test_module(item).is_none(),
        header_start: start_span(visibility, fallback).start(),
    })
}

/// Returns the items with a name in a list of items, in declaration order.
pub fn collect_rust_items(items: &[Item]) -> Vec<RustItem<'_>> {
    items.iter().filter_map(describe_item).collect()
}

/// Returns the first outer documentation of an item as a docstring.
pub fn read_item_docstring<'a>(source: &'a SourceFile, item: &Item) -> Option<Docstring<'a>> {
    read_attribute_docstring(source, read_item_attributes(item))
}

/// Returns the first outer documentation in a list of attributes as a docstring.
pub fn read_attribute_docstring<'a>(
    source: &'a SourceFile,
    attributes: &[Attribute],
) -> Option<Docstring<'a>> {
    let line = attributes
        .iter()
        .filter(|attribute| !is_inner_attribute(attribute))
        .map(|attribute| find_start_line(attribute.span()))
        .find(|line| find_rust_document(source, *line).is_some())?;
    find_rust_document(source, line)
}

/// Returns the documentation that starts at `line` in a Rust file.
///
/// The text has no comment markers and no common indentation. The docstring has
/// indentation 0, because the text is already cleaned.
pub fn find_rust_document(source: &SourceFile, line: u32) -> Option<Docstring<'_>> {
    let document = source.rust()?.find_document(line)?;
    Some(Docstring {
        text: &document.text,
        indentation: 0,
        line,
        kind: StringKind::Raw,
    })
}

/// Returns the documentation of the file, which the inner documentation comments contain.
pub fn read_rust_module_docstring(source: &SourceFile) -> Option<Docstring<'_>> {
    let syntax = source.rust()?;
    let line = syntax
        .file
        .attrs
        .iter()
        .filter(|attribute| is_inner_attribute(attribute))
        .map(|attribute| find_start_line(attribute.span()))
        .find(|line| find_rust_document(source, *line).is_some())?;
    find_rust_document(source, line)
}

/// Returns whether an attribute is `#[cfg(test)]`.
pub fn is_test_configuration(attribute: &Attribute) -> bool {
    attribute.path().is_ident("cfg")
        && attribute
            .parse_args::<syn::Ident>()
            .is_ok_and(|ident| ident == "test")
}

/// Returns the module item if `item` is the module `tests` with `#[cfg(test)]`, with or
/// without a body.
fn read_test_module(item: &Item) -> Option<&ItemMod> {
    match item {
        Item::Mod(module)
            if module.ident == "tests" && module.attrs.iter().any(is_test_configuration) =>
        {
            Some(module)
        }
        _ => None,
    }
}

/// Returns the module `tests` with `#[cfg(test)]` and a body in a list of items.
pub fn find_test_module(items: &[Item]) -> Option<&ItemMod> {
    items
        .iter()
        .filter_map(read_test_module)
        .find(|module| module.content.is_some())
}

/// Returns where the body of the `tests` module in a list of items is.
fn describe_test_module(items: &[Item]) -> TestModule {
    if find_test_module(items).is_some() {
        return TestModule::Inline;
    }
    match items.iter().find_map(read_test_module) {
        Some(module) => TestModule::External {
            path: read_path_attribute(module),
        },
        None => TestModule::Absent,
    }
}

/// Returns the value of the `#[path]` attribute of a module.
fn read_path_attribute(module: &ItemMod) -> Option<String> {
    let attribute = module
        .attrs
        .iter()
        .find(|attribute| attribute.path().is_ident("path"))?;
    match &attribute.meta.require_name_value().ok()?.value {
        Expr::Lit(ExprLit {
            lit: Lit::Str(path),
            ..
        }) => Some(path.value()),
        _ => None,
    }
}

/// The names of the attributes that mark a function as a test in each Rust project.
const TEST_ATTRIBUTES: [&str; 4] = ["test", "rstest", "test_case", "wasm_bindgen_test"];

/// Returns whether one of the attributes marks a function as a test.
///
/// The name is the last segment of the attribute path. `additional_names` contains the
/// names from the `test-attributes` setting.
pub fn has_test_attribute(attributes: &[Attribute], additional_names: &[String]) -> bool {
    attributes
        .iter()
        .filter_map(|attribute| attribute.path().segments.last())
        .any(|segment| {
            TEST_ATTRIBUTES.iter().any(|name| segment.ident == name)
                || additional_names.iter().any(|name| segment.ident == name)
        })
}

/// Returns the source range from `start` to the end of the item.
pub fn find_item_range(source: &SourceFile, item: &Item) -> TextRange {
    let (start, end) = find_item_bounds(item);
    TextRange::new(
        source.offset_at(start.line, start.column),
        source.offset_at(end.line, end.column),
    )
}

/// Returns the declaration of an item as a slice of the source.
///
/// For a function, the declaration ends before the body. For the other items, it is the
/// whole item without the attributes.
pub fn read_declaration_text<'a>(source: &'a SourceFile, rust_item: &RustItem<'_>) -> &'a str {
    let start = source.offset_at(rust_item.header_start.line, rust_item.header_start.column);
    let end = match rust_item.item {
        Item::Fn(function) => {
            let open = function.block.brace_token.span.open().start();
            source.offset_at(open.line, open.column)
        }
        item => find_item_range(source, item).end(),
    };
    source.text[start.to_usize()..end.to_usize()].trim_end()
}

/// Returns the names of the methods of a trait, or an empty list for another item.
fn collect_method_names(item: &Item) -> Vec<String> {
    let Item::Trait(definition) = item else {
        return Vec::new();
    };
    definition
        .items
        .iter()
        .filter_map(|trait_item| match trait_item {
            TraitItem::Fn(method) => Some(method.sig.ident.to_string()),
            _ => None,
        })
        .collect()
}

/// Returns the identifiers in a text.
fn collect_identifiers(text: &str, names: &mut HashSet<String>) {
    names.extend(
        text.split(|character: char| !(character.is_alphanumeric() || character == '_'))
            .filter(|word| !word.is_empty())
            .map(str::to_owned),
    );
}

/// Returns the names that the `pub use` declarations bind, with the line of each.
fn collect_reexported_items(items: &[Item], scope: &UseScope<'_>) -> Vec<(u32, String)> {
    let mut names = Vec::new();
    for item in items {
        let Item::Use(declaration) = item else {
            continue;
        };
        if !is_public(&declaration.vis) {
            continue;
        }
        let line = find_start_line(declaration.span());
        for binding in crate::rust::imports::create_use_bindings(&declaration.tree, scope) {
            if let Some(name) = binding.bound_name() {
                names.push((line, name.to_owned()));
            }
        }
    }
    names
}

/// Creates the summary for a Rust file.
///
/// For a source module, the summary describes the items in the module. For a test file,
/// the summary describes the tests module in the same file.
pub fn summarize_rust_file(source: &SourceFile, role: FileRole<'_>) -> FileSummary {
    let items: &[Item] = source
        .rust()
        .map_or(&[], |syntax| syntax.file.items.as_slice());
    let docstring_summary =
        read_rust_module_docstring(source).map(|docstring| create_summary(&docstring));
    match role {
        FileRole::RustTests { module_path } => {
            summarize_tests(items, module_path, &source.test_attributes)
        }
        FileRole::RustModule { module_path } => {
            summarize_module(source, items, module_path, docstring_summary)
        }
        FileRole::SourceModule { .. }
        | FileRole::TestFile
        | FileRole::CppModule { .. }
        | FileRole::CppCompanion { .. }
        | FileRole::CppTests { .. } => FileSummary {
            docstring_summary,
            all_items: AllItems::Undeclared,
            definitions: Vec::new(),
            imports: Vec::new(),
            extern_items: Vec::new(),
            c_interface: CInterface::Empty,
            tests: Vec::new(),
            extern_headers: Vec::new(),
            has_macro_items: false,
            test_module: TestModule::Absent,
        },
    }
}

/// Creates the summary for the items of a Rust source module.
fn summarize_module(
    source: &SourceFile,
    items: &[Item],
    module_path: &str,
    docstring_summary: Option<String>,
) -> FileSummary {
    let child_modules = find_child_modules(items);
    let scope = UseScope {
        module_path: module_path.to_owned(),
        child_modules: &child_modules,
    };
    let rust_items = collect_rust_items(items);
    let definitions = rust_items
        .iter()
        .map(|rust_item| DefinitionSummary {
            name: rust_item.name.clone(),
            kind: match rust_item.label {
                "struct" | "enum" | "union" | "trait" | "type" => DefinitionKindName::Class,
                "fn" => DefinitionKindName::Function,
                _ => DefinitionKindName::Attribute,
            },
            summary: read_item_docstring(source, rust_item.item)
                .map(|docstring| create_summary(&docstring)),
            line: u32::try_from(rust_item.header_start.line).unwrap_or(u32::MAX),
            method_names: collect_method_names(rust_item.item),
        })
        .collect();
    // The interface names are in declaration order, with the re-exports in their place.
    let mut interface_items: Vec<(u32, String)> = rust_items
        .iter()
        .filter(|rust_item| rust_item.is_interface)
        .map(|rust_item| (rust_item.header_start.line as u32, rust_item.name.clone()))
        .collect();
    interface_items.extend(collect_reexported_items(items, &scope));
    interface_items.sort_by_key(|(line, _)| *line);
    let all_items = AllItems::Declared(
        interface_items
            .iter()
            .map(|(line, name)| AllItem {
                name: name.clone(),
                line: *line,
            })
            .collect(),
    );
    let mut imports = collect_rust_imports(items, &scope);
    let mut declaration_names = HashSet::new();
    for rust_item in rust_items.iter().filter(|rust_item| rust_item.is_interface) {
        collect_identifiers(
            read_declaration_text(source, rust_item),
            &mut declaration_names,
        );
    }
    let names: HashSet<&str> = interface_items
        .iter()
        .map(|(_, name)| name.as_str())
        .collect();
    crate::imports::mark_interface_imports(&mut imports, &names, &declaration_names);
    FileSummary {
        docstring_summary,
        all_items,
        definitions,
        imports,
        extern_items: Vec::new(),
        c_interface: CInterface::Empty,
        tests: Vec::new(),
        extern_headers: Vec::new(),
        has_macro_items: items.iter().any(|item| matches!(item, Item::Macro(_))),
        test_module: describe_test_module(items),
    }
}

/// Returns the names of the test functions in an item, which is a test function itself or
/// a `proptest!` call that contains test functions.
fn collect_test_names(item: &Item, test_attributes: &[String]) -> Vec<String> {
    match item {
        Item::Fn(function) if has_test_attribute(&function.attrs, test_attributes) => {
            vec![function.sig.ident.to_string()]
        }
        Item::Macro(item_macro) => read_proptest_block(&item_macro.mac)
            .map_or(Vec::new(), |block| block.functions)
            .iter()
            .filter(|function| has_test_attribute(&function.attributes, test_attributes))
            .map(|function| function.name.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// Creates the summary for the tests module of a Rust file.
fn summarize_tests(items: &[Item], module_path: &str, test_attributes: &[String]) -> FileSummary {
    let mut tests = Vec::new();
    let mut imports: Vec<ImportSummary> = Vec::new();
    let collect_names = |item| collect_test_names(item, test_attributes);
    if let Some(module) = find_test_module(items) {
        let body = module
            .content
            .as_ref()
            .map_or(&[][..], |content| &content.1[..]);
        let child_modules = find_child_modules(body);
        let scope = UseScope {
            module_path: format!("{module_path}.tests"),
            child_modules: &child_modules,
        };
        imports = collect_rust_imports(body, &scope);
        imports.extend(collect_chapter_imports(body, &scope.module_path));
        for item in body {
            match item {
                Item::Mod(chapter) => {
                    if let Some((_, chapter_items)) = &chapter.content {
                        tests.push(chapter.ident.to_string());
                        for name in chapter_items.iter().flat_map(collect_names) {
                            tests.push(format!("{}.{name}", chapter.ident));
                        }
                    }
                }
                _ => tests.extend(collect_names(item)),
            }
        }
    }
    FileSummary {
        docstring_summary: None,
        all_items: AllItems::Undeclared,
        definitions: Vec::new(),
        imports,
        extern_items: Vec::new(),
        c_interface: CInterface::Empty,
        tests,
        extern_headers: Vec::new(),
        has_macro_items: false,
        test_module: TestModule::Absent,
    }
}

/// Creates the interface section for a Rust module and reports `PMD002` and `PMS004`.
///
/// The entries for defined items have no demonstrations and no coverage yet, because
/// these depend on the demonstrations section.
pub fn create_rust_interface_section<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    sink: &mut ViolationSink<'a>,
) -> InterfaceSection<'a> {
    let file = ViolationFile::SourceModule { module };
    let summary = &index.module(module).summary;
    let items: &[Item] = source
        .rust()
        .map_or(&[], |syntax| syntax.file.items.as_slice());
    let rust_items = collect_rust_items(items);
    let names = summary.all_items.items();
    let entries = names
        .iter()
        .map(|entry| {
            let name = entry.name.as_str();
            let origin = match rust_items
                .iter()
                .find(|rust_item| rust_item.name == name && rust_item.label != "mod")
            {
                Some(rust_item) => {
                    if read_item_docstring(source, rust_item.item).is_none() {
                        sink.report(
                            Rule::MissingItemDocs,
                            file,
                            ViolationLocation::Line(rust_item.header_start.line as u32),
                            Some(name.into()),
                        );
                    }
                    EntryOrigin::Definition(create_rust_definition(
                        index, module, source, rust_item,
                    ))
                }
                None => resolve_entry_origin(index, module, name),
            };
            if origin == EntryOrigin::Unresolved {
                sink.report(
                    Rule::UnresolvedInterfaceItem,
                    file,
                    ViolationLocation::Line(entry.line),
                    Some(name.into()),
                );
            }
            InterfaceEntry {
                name,
                line: entry.line,
                origin,
            }
        })
        .collect();
    InterfaceSection::Declared(entries)
}

/// Returns where an item that the module does not define comes from.
fn resolve_entry_origin<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    name: &'a str,
) -> EntryOrigin<'a> {
    // A `mod` item is a definition in the summary, but the entry shows the module.
    if let Some(submodule) = index.find_module(&format!("{}.{name}", index.module_path(module))) {
        return EntryOrigin::ModuleReexport { module: submodule };
    }
    match index.resolve_attribute(module, name, 0) {
        NameTarget::Definition {
            module: defining_module,
            name: definition_name,
        } if defining_module != module => EntryOrigin::Reexport {
            module: defining_module,
            definition_name,
        },
        NameTarget::Module(submodule) => EntryOrigin::ModuleReexport { module: submodule },
        _ => crate::poster_model::find_external_import(&index.module(module).summary.imports, name)
            .unwrap_or(EntryOrigin::Unresolved),
    }
}

/// Creates the entry content for an item that the module defines.
fn create_rust_definition<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    rust_item: &RustItem<'a>,
) -> Definition<'a> {
    Definition {
        kind: DefinitionKind::Source {
            label: rust_item.label,
            text: read_declaration_text(source, rust_item),
        },
        line: rust_item.header_start.line as u32,
        docstring: read_item_docstring(source, rust_item.item),
        reexporting_packages: index.find_reexporting_packages(module, &rust_item.name),
        demonstrations: Vec::new(),
        coverage: CoverageState::NotMeasured,
        full_range: find_item_range(source, rust_item.item),
    }
}

#[cfg(test)]
mod tests {
    //! Shows how the interface of a Rust module appears on its poster.

    use super::{
        RustItem, collect_rust_items, create_rust_interface_section, find_item_range,
        find_rust_document, find_test_module, has_test_attribute, is_test_configuration,
        read_attribute_docstring, read_declaration_text, read_item_attributes, read_item_docstring,
        read_rust_module_docstring, summarize_rust_file,
    };
    use crate::language::Language;
    use crate::poster_model::InterfaceSection;
    use crate::project_testing::{load_memory_project, render_markdown_poster};
    use crate::rules::{Rule, RuleLevel, Severity};
    use crate::settings::RuleLevels;
    use crate::sources::SourceFile;
    use crate::summaries::{AllItems, FileRole, TestModule};
    use crate::violations::ViolationSink;

    /// A small crate with one documented item, one undocumented item and a private item.
    const FILES: &[(&str, &str)] = &[
        ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        ("src/lib.rs", "//! Counts words.\n\npub mod words;\n"),
        (
            "src/words.rs",
            "//! Counts words in text.\n\n/// Counts the words in `text`.\npub fn count(text: &str) -> usize {\n    helper(text)\n}\n\npub struct Counter;\n\nfn helper(text: &str) -> usize {\n    text.split_whitespace().count()\n}\n\n#[cfg(test)]\nmod tests {\n    //! Shows how words are counted.\n\n    use super::*;\n\n    /// Words are separated by whitespace.\n    #[test]\n    fn words_are_separated_by_whitespace() {\n        assert_eq!(count(\"a b\"), 2);\n    }\n}\n",
        ),
    ];

    /// The poster shows each public item as Rust source, and the private item is not shown.
    #[test]
    fn the_poster_shows_the_public_items_as_source() {
        let (markdown, _) = render_markdown_poster(FILES, "demo.words");
        assert!(
            markdown.contains("```rust\npub fn count(text: &str) -> usize\n```"),
            "{markdown}"
        );
        assert!(markdown.contains("pub struct Counter;"), "{markdown}");
        assert!(!markdown.contains("fn helper"), "{markdown}");
    }

    /// An item without a doc comment violates `PMD002`, and a documented item does not.
    #[test]
    fn an_undocumented_item_is_reported() {
        let (_, violations) = render_markdown_poster(FILES, "demo.words");
        let missing: Vec<_> = violations
            .iter()
            .filter(|(rule, _)| *rule == Rule::MissingItemDocs)
            .collect();
        assert_eq!(
            missing,
            [&(Rule::MissingItemDocs, Some("Counter".to_owned()))]
        );
    }

    /// A `pub mod` item in a crate root is an entry that links to the module.
    #[test]
    fn a_public_module_is_an_entry_for_the_module() {
        let (markdown, violations) = render_markdown_poster(FILES, "demo");
        assert!(markdown.contains("words"), "{markdown}");
        assert!(
            violations
                .iter()
                .all(|(rule, _)| *rule != Rule::UnresolvedInterfaceItem),
            "{violations:?}"
        );
    }

    /// A crate with a documented enum, union, trait, type alias, constant and static.
    const SHAPE_FILES: &[(&str, &str)] = &[
        ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        ("src/lib.rs", "//! Describes shapes.\n\npub mod shapes;\n"),
        (
            "src/shapes.rs",
            "//! Describes shapes.\n\n/// A kind of shape.\npub enum Shape {\n    Circle,\n    Square,\n}\n\n/// The bits of a packed value.\npub union Bits {\n    whole: u32,\n    parts: [u8; 4],\n}\n\n/// Something with an area.\npub trait Area {\n    fn area(&self) -> f64;\n}\n\n/// A length in metres.\npub type Metres = f64;\n\n/// The largest number of sides.\npub const MAXIMUM_SIDES: usize = 4;\n\n/// The name of the library.\npub static NAME: &str = \"shapes\";\n",
        ),
    ];

    /// Each documented enum, union, trait, type alias, constant and static is an entry on the poster.
    #[test]
    fn the_poster_shows_the_enums_unions_traits_aliases_constants_and_statics() {
        let (markdown, violations) = render_markdown_poster(SHAPE_FILES, "demo.shapes");
        for declaration in [
            "pub enum Shape",
            "pub union Bits",
            "pub trait Area",
            "pub type Metres",
            "pub const MAXIMUM_SIDES",
            "pub static NAME",
        ] {
            assert!(markdown.contains(declaration), "{markdown}");
        }
        assert!(
            violations
                .iter()
                .all(|(rule, _)| *rule != Rule::MissingItemDocs),
            "{violations:?}"
        );
    }

    /// A Rust file with the role of a Python source module or test file has no interface.
    #[test]
    fn a_source_or_test_file_role_summarizes_only_the_documentation() {
        let source = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "//! Counts words.\n\npub fn count() {}\n".to_owned(),
        );
        for role in [
            FileRole::SourceModule { package: "demo" },
            FileRole::TestFile,
        ] {
            let summary = summarize_rust_file(&source, role);
            assert_eq!(summary.docstring_summary.as_deref(), Some("Counts words."));
            assert!(summary.definitions.is_empty());
            assert!(matches!(summary.all_items, AllItems::Undeclared));
        }
    }

    /// A `pub use` of a child module under another name is an entry that links to the module.
    #[test]
    fn a_renamed_public_module_is_an_entry_for_the_module() {
        let files: &[(&str, &str)] = &[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Re-exports words.\n\npub mod words;\n\npub use words as renamed;\n",
            ),
            ("src/words.rs", "//! Counts words.\n"),
        ];
        let (markdown, violations) = render_markdown_poster(files, "demo");
        assert!(markdown.contains("renamed"), "{markdown}");
        assert!(
            violations
                .iter()
                .all(|(rule, _)| *rule != Rule::UnresolvedInterfaceItem),
            "{violations:?}"
        );
    }

    /// An inline `pub mod` has no file, so its entry is unresolved and `PMI003` is reported.
    #[test]
    fn an_inline_public_module_is_an_unresolved_entry() {
        let files: &[(&str, &str)] = &[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Contains an inline module.\n\npub mod inner {}\n",
            ),
        ];
        let (_, violations) = render_markdown_poster(files, "demo");
        assert!(
            violations
                .iter()
                .any(|(rule, _)| *rule == Rule::UnresolvedInterfaceItem),
            "{violations:?}"
        );
    }

    /// An item that cannot have a docstring has outer attributes only for `use`, `impl` and macros.
    #[test]
    fn the_attributes_of_other_items_are_read() {
        let file: syn::File = syn::parse_str(
            "#[cfg(test)] use a::b;\n#[cfg(test)] impl A {}\n#[cfg(test)] m!{}\nextern crate c;\n",
        )
        .unwrap();
        let counts: Vec<usize> = file
            .items
            .iter()
            .map(|item| super::read_item_attributes(item).len())
            .collect();
        assert_eq!(counts, [1, 1, 1, 0]);
    }

    /// A `pub use` of an item from outside the crate is an entry without a definition.
    #[test]
    fn an_external_public_import_is_an_entry_without_a_violation() {
        let files: &[(&str, &str)] = &[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Re-exports a formatting trait.\n\npub use std::fmt::Display;\n",
            ),
        ];
        let (markdown, violations) = render_markdown_poster(files, "demo");
        assert!(markdown.contains("Display"), "{markdown}");
        assert!(
            violations
                .iter()
                .all(|(rule, _)| *rule != Rule::UnresolvedInterfaceItem),
            "{violations:?}"
        );
    }

    /// A `mod` declaration without a body in the tests module adds no test name.
    #[test]
    fn a_test_module_declaration_without_a_body_adds_no_test() {
        let source = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "#[cfg(test)]\nmod tests {\n    mod external;\n\n    #[test]\n    fn counts() {}\n}\n"
                .to_owned(),
        );
        let summary = summarize_rust_file(
            &source,
            FileRole::RustTests {
                module_path: "demo.words",
            },
        );
        assert_eq!(summary.tests, ["counts"]);
    }

    /// A module with a documented item, a public item and a private item has three named items.
    #[test]
    fn the_items_of_a_module_are_collected_with_their_documentation() {
        let source = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "//! Counts words.\n\n/// Counts the words in `text`.\n#[must_use]\npub fn count(text: &str) -> usize {\n    helper(text)\n}\n\npub struct Counter;\n\nfn helper(text: &str) -> usize {\n    text.len()\n}\n"
                .to_owned(),
        );
        let items = &source.rust().unwrap().file.items;
        let rust_items: Vec<RustItem<'_>> = collect_rust_items(items);
        let names: Vec<&str> = rust_items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["count", "Counter", "helper"]);
        let labels: Vec<&str> = rust_items.iter().map(|item| item.label).collect();
        assert_eq!(labels, ["fn", "struct", "fn"]);
        let interface_flags: Vec<bool> = rust_items.iter().map(|item| item.is_interface).collect();
        assert_eq!(interface_flags, [true, true, false]);
        let docstring = read_item_docstring(&source, rust_items[0].item).unwrap();
        assert_eq!(docstring.text, "Counts the words in `text`.");
        assert_eq!(
            read_attribute_docstring(&source, read_item_attributes(rust_items[0].item))
                .unwrap()
                .text,
            "Counts the words in `text`."
        );
        assert!(read_item_docstring(&source, rust_items[1].item).is_none());
        assert_eq!(find_rust_document(&source, 3).unwrap().line, 3);
        assert!(find_rust_document(&source, 4).is_none());
        assert_eq!(
            read_declaration_text(&source, &rust_items[0]),
            "pub fn count(text: &str) -> usize"
        );
        assert_eq!(
            read_declaration_text(&source, &rust_items[1]),
            "pub struct Counter;"
        );
        assert_eq!(
            source.slice(find_item_range(&source, rust_items[1].item)),
            "pub struct Counter;"
        );
    }

    /// The documentation of a file is the text of its inner documentation comments.
    #[test]
    fn the_module_documentation_is_the_inner_documentation() {
        let documented = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "//! Counts words.\n//!\n//! Splits at whitespace.\n\nfn helper() {}\n".to_owned(),
        );
        assert_eq!(
            read_rust_module_docstring(&documented).unwrap().text,
            "Counts words.\n\nSplits at whitespace."
        );
        let undocumented = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "/// Helps.\nfn helper() {}\n".to_owned(),
        );
        assert!(read_rust_module_docstring(&undocumented).is_none());
    }

    /// The summary lists the test functions in `proptest!` calls with the names of ordinary tests.
    #[test]
    fn tests_in_proptest_calls_are_listed() {
        let source = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "#[cfg(test)]\nmod tests {\n    proptest! {\n        #[test]\n        fn counts(n in 0..9) {}\n\n        fn helper(n in 0..9) {}\n    }\n\n    mod chapter {\n        proptest::proptest! {\n            #[test]\n            fn splits(n in 0..9) {}\n        }\n    }\n\n    proptest!(|(n in 0..9)| {});\n}\n"
                .to_owned(),
        );
        let summary = summarize_rust_file(
            &source,
            FileRole::RustTests {
                module_path: "demo.words",
            },
        );
        assert_eq!(summary.tests, ["counts", "chapter", "chapter.splits"]);
    }

    /// The attributes in common test crates mark a test, and a setting adds other names.
    ///
    /// Only the last segment of the attribute path counts.
    #[test]
    fn test_attributes_are_compared_by_name() {
        let is_test = |attribute: &str, additional_names: &[&str]| {
            let function: syn::ItemFn =
                syn::parse_str(&format!("/// Counts.\n{attribute}\nfn counts() {{}}")).unwrap();
            let names: Vec<String> = additional_names.iter().map(|name| (*name).into()).collect();
            has_test_attribute(&function.attrs, &names)
        };
        for attribute in [
            "#[test]",
            "#[tokio::test]",
            "#[wasm_bindgen_test]",
            "#[wasm_bindgen_test::wasm_bindgen_test(async)]",
            "#[rstest]",
            "#[test_case(1, 2)]",
        ] {
            assert!(is_test(attribute, &[]), "{attribute}");
        }
        assert!(!is_test("#[my_crate::my_test]", &[]));
        assert!(is_test("#[my_crate::my_test]", &["my_test"]));
        assert!(!is_test("#[inline]", &["my_test"]));
    }

    /// Only a module `tests` with `#[cfg(test)]` and a body is the test module.
    #[test]
    fn the_test_module_has_the_test_configuration_and_test_functions() {
        let source = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "#[cfg(feature = \"extra\")]\nmod extra {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn counts() {}\n\n    fn helper() {}\n}\n"
                .to_owned(),
        );
        let items = &source.rust().unwrap().file.items;
        let module = find_test_module(items).unwrap();
        assert!(module.attrs.iter().all(is_test_configuration));
        assert!(
            !read_item_attributes(&items[0])
                .iter()
                .any(is_test_configuration)
        );
        let body = &module.content.as_ref().unwrap().1;
        let test_flags: Vec<bool> = body
            .iter()
            .map(|item| has_test_attribute(read_item_attributes(item), &[]))
            .collect();
        assert_eq!(test_flags, [true, false]);
        assert!(!has_test_attribute(&module.attrs, &[]));
        let without_attribute = SourceFile::parse(
            Language::Rust,
            "src/words.rs".to_owned(),
            "mod tests {\n    #[test]\n    fn counts() {}\n}\n".to_owned(),
        );
        assert!(find_test_module(&without_attribute.rust().unwrap().file.items).is_none());
    }

    /// The crate `demo` with a shared `tests` module that has the visibility `pub(crate)`.
    const SHARED_TESTS_FILES: &[(&str, &str)] = &[
        ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        (
            "src/lib.rs",
            "//! Contains `double`, which doubles a number.\n\n/// Returns `number` times two.\npub fn double(number: u32) -> u32 {\n    number * 2\n}\n\n#[cfg(test)]\npub(crate) mod tests {\n    //! Demonstrations for `double`.\n    use crate::double;\n\n    /// Doubles a small number.\n    #[test]\n    fn small_number() {\n        assert_eq!(double(2), 4);\n    }\n}\n",
        ),
    ];

    /// A `pub(crate)` module `tests` with `#[cfg(test)]` violates no rule, and the interface
    /// section on the poster does not contain it.
    #[test]
    fn a_visible_test_module_is_not_an_interface_item() {
        let (markdown, violations) = render_markdown_poster(SHARED_TESTS_FILES, "demo");
        assert_eq!(violations, []);
        assert!(!markdown.contains("`tests`"), "{markdown}");
        assert!(!markdown.contains("mod tests"), "{markdown}");
        assert!(
            markdown.contains("### 1. Doubles a small number"),
            "{markdown}"
        );
    }

    /// The summary leaves out only the `tests` module with `#[cfg(test)]`, and records where
    /// its body is.
    #[test]
    fn only_the_test_module_is_left_out_of_the_interface() {
        let summarize = |text: &str| {
            let source =
                SourceFile::parse(Language::Rust, "src/lib.rs".to_owned(), text.to_owned());
            let summary = summarize_rust_file(
                &source,
                FileRole::RustModule {
                    module_path: "demo",
                },
            );
            (summary.all_items.contains("tests"), summary.test_module)
        };
        assert_eq!(
            summarize("#[cfg(test)]\npub mod tests {}\n"),
            (false, TestModule::Inline)
        );
        assert_eq!(
            summarize("#[cfg(test)]\npub mod tests;\n"),
            (false, TestModule::External { path: None })
        );
        assert_eq!(
            summarize("#[cfg(test)]\n#[path = \"words_tests.rs\"]\nmod tests;\n"),
            (
                false,
                TestModule::External {
                    path: Some("words_tests.rs".to_owned())
                }
            )
        );
        // The compiler rejects a path that is not a string literal.
        assert_eq!(
            summarize("#[cfg(test)]\n#[path = 1]\nmod tests;\n"),
            (false, TestModule::External { path: None })
        );
        assert_eq!(summarize("pub mod tests {}\n"), (true, TestModule::Absent));
        assert_eq!(
            summarize("#[cfg(feature = \"extra\")]\npub mod tests;\n"),
            (true, TestModule::Absent)
        );
    }

    /// The interface section of a module has an entry for each public item and reports `PMD002`.
    #[test]
    fn the_interface_section_has_an_entry_for_each_public_item() {
        let project = load_memory_project(FILES);
        let module = project.index.find_module("demo.words").unwrap();
        let source = project.module_source(module).unwrap();
        let levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_rust_interface_section(&project.index, module, source, &mut sink);
        assert!(matches!(
            &section,
            InterfaceSection::Declared(entries)
                if entries.iter().map(|entry| entry.name).collect::<Vec<_>>()
                    == ["count", "Counter"]
        ));
        let reported: Vec<_> = sink
            .violations
            .iter()
            .map(|violation| (violation.rule, violation.subject.as_deref()))
            .collect();
        assert_eq!(reported, [(Rule::MissingItemDocs, Some("Counter"))]);
    }
}
