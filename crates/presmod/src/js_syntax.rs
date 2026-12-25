//! Contains `parse_js`, which reads the declarations, imports, exports, documentation
//! comments and test calls of a JavaScript or TypeScript file, `lex_js`, which splits code
//! into tokens for highlighting, and the types that they return.
//!
//! The `oxc` parser reads the code, and this module copies the facts that the rest of the
//! crate needs into owned types. No other module depends on the `oxc` syntax tree for this
//! reason. Only one file is read at a time, so an import specifier stays as written and is
//! not resolved to a file. CommonJS `require` calls and `module.exports` assignments are
//! not read as imports and exports.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, BindingPattern, CallExpression, Class, ClassElement, Declaration,
    ExportDefaultDeclaration, ExportDefaultDeclarationKind, Expression, Function, FunctionBody,
    IdentifierName, IdentifierReference, ImportDeclaration, ImportDeclarationSpecifier,
    ImportExpression, JSXIdentifier, Program, PropertyKey, Statement, StringLiteral,
    TSAccessibility, TSImportEqualsDeclaration, TSImportType, TSModuleReference,
    VariableDeclaration, VariableDeclarator,
};
use oxc_ast::ast::{BindingIdentifier, LabelIdentifier};
use oxc_ast_visit::{Visit, walk};
use oxc_jsdoc::JSDoc;
use oxc_parser::{Kind, ParseOptions, Parser, Token, config::TokensParserConfig};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};
use oxc_syntax::keyword::is_reserved_keyword;

use crate::summaries::DefinitionKindName;

/// The maximum length in bytes of a literal initializer that a signature contains.
const MAXIMUM_LITERAL_LENGTH: usize = 40;

/// The tags that mark a comment as the documentation of the whole file.
const MODULE_TAGS: &[&str] = &["module", "packageDocumentation", "fileoverview", "file"];

/// The tags that mark a comment as a license header or as an instruction for a tool.
const HEADER_TAGS: &[&str] = &[
    "license",
    "copyright",
    "flow",
    "format",
    "jsx",
    "jsxFrag",
    "jsxRuntime",
    "jsxImportSource",
    "jest-environment",
    "vitest-environment",
];

/// The starts of `//` comments that contain an instruction for a tool.
const TOOL_COMMENT_STARTS: &[&str] = &[
    "eslint-",
    "@ts-",
    "prettier-",
    "biome-",
    "oxlint-",
    "deno-",
    "istanbul ",
    "c8 ",
    "v8 ",
    "/",
];

/// The properties of a test function that still register a test or a group of tests, as in
/// `test.only` and `describe.each`. A call through another property, such as
/// `test.beforeEach`, is not a test call.
const TEST_MODIFIERS: &[&str] = &[
    "only",
    "skip",
    "skipIf",
    "runIf",
    "if",
    "ignore",
    "todo",
    "todoIf",
    "each",
    "for",
    "concurrent",
    "sequential",
    "serial",
    "parallel",
    "shuffle",
    "fails",
    "failing",
    "fail",
    "fixme",
];

/// The text of a `/** */` comment, or of adjacent `//` comments, without the comment
/// markers and the `*` at the start of each line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsDocs {
    /// The description and the tags. A tag stays as written, as in `@param x The value.`,
    /// except that the tags for a whole file, such as `@module`, are removed.
    pub text: String,
    /// The first line of the comment, counted from 1.
    pub line: u32,
    /// The last line of the comment, counted from 1.
    pub end_line: u32,
}

/// The kind of a top-level declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsKind {
    /// A function, or a variable whose initializer is a function.
    Function,
    /// A class.
    Class,
    /// An interface.
    Interface,
    /// A `type` alias.
    TypeAlias,
    /// An enum.
    Enum,
    /// A `namespace`, `module` or `global` block.
    Namespace,
    /// A variable whose initializer is not a function.
    Variable,
}

impl JsKind {
    /// Returns the kind of definition in the project summaries.
    pub const fn definition_kind(self) -> DefinitionKindName {
        match self {
            JsKind::Function => DefinitionKindName::Function,
            JsKind::Class | JsKind::Interface | JsKind::Enum | JsKind::Namespace => {
                DefinitionKindName::Class
            }
            JsKind::TypeAlias | JsKind::Variable => DefinitionKindName::Attribute,
        }
    }
}

/// A top-level declaration. Each overload signature of a function is a separate
/// declaration, and so is each name that a `const` statement declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsDeclaration {
    /// The declared name, or `default` for a default export without a name.
    pub name: String,
    /// The kind of the declaration.
    pub kind: JsKind,
    /// The code of the declaration without `export`, `declare`, decorators, function bodies
    /// and the `;` at the end. A class has its public members, and an interface, a type
    /// alias and an enum are complete. The initializer of a variable is present only when it
    /// is a short literal.
    pub signature: String,
    /// The documentation comment directly above the declaration.
    pub docs: Option<JsDocs>,
    /// The first line, counted from 1.
    pub line: u32,
    /// The last line, counted from 1.
    pub end_line: u32,
    /// The byte offset at which the declaration starts, including decorators and `export`
    /// but not the documentation comment.
    pub start: u32,
    /// The byte offset after the end of the declaration.
    pub end: u32,
}

/// The object to which an export refers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsExportSource {
    /// A name in the same file, which can also be the name of an import.
    Local {
        /// The name in this file.
        name: String,
    },
    /// An export of another module, as in `export { name } from "module"`.
    From {
        /// The module specifier.
        module: String,
        /// The name of the export in that module.
        name: String,
    },
    /// All exports of another module as one object, as in `export * as name from "module"`.
    Namespace {
        /// The module specifier.
        module: String,
    },
    /// Each export of another module, as in `export * from "module"`.
    Star {
        /// The module specifier.
        module: String,
    },
}

/// A name that the file exports, or an `export *` statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsExport {
    /// The exported name. A default export has the name of the local object, or `default`
    /// without one. The name of `export *` is an empty string.
    pub name: String,
    /// The object to which the export refers.
    pub source: JsExportSource,
    /// Whether the export has the `type` modifier, as in `export type { Options }`. It is
    /// false for an exported interface or type alias declaration.
    pub type_only: bool,
    /// The line of the export, counted from 1.
    pub line: u32,
}

/// The name that an import adds to the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsImportBinding {
    /// The default export, as in `import local from "module"` and
    /// `import local = require("module")`.
    Default {
        /// The name in this file.
        local: String,
    },
    /// One named export, as in `import { imported as local } from "module"`.
    Name {
        /// The name in the other module.
        imported: String,
        /// The name in this file.
        local: String,
    },
    /// All exports as one object, as in `import * as local from "module"`.
    Namespace {
        /// The name in this file.
        local: String,
    },
    /// No name, as in `import "module"` and `import("module")`.
    SideEffect,
}

/// One name that an import statement adds, or an import without a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsImport {
    /// The module specifier as written, such as `./parser.js`.
    pub specifier: String,
    /// The name that the import adds.
    pub binding: JsImportBinding,
    /// Whether the import has the `type` modifier or is in a type.
    pub type_only: bool,
    /// Whether the import is an `import("module")` expression or type.
    pub is_dynamic: bool,
    /// The line of the import, counted from 1.
    pub line: u32,
}

/// The kind of a test call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsTestKind {
    /// A group of tests, such as a `describe` call.
    Chapter,
    /// One test, such as an `it` or `test` call.
    Test,
}

/// A call that registers a test or a group of tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsTestCall {
    /// The kind of the call.
    pub kind: JsTestKind,
    /// The value of the first argument when it is a string, or a template without
    /// expressions.
    pub title: Option<String>,
    /// The title, or the code of the first argument on one line when there is no title.
    pub name: String,
    /// The `/** */` comment or the `//` comments directly above the call.
    pub docs: Option<JsDocs>,
    /// The first line of the statement, counted from 1.
    pub line: u32,
    /// The last line of the statement, counted from 1.
    pub end_line: u32,
    /// The byte offset at which the statement starts.
    pub start: u32,
    /// The byte offset after the end of the statement, including its `;`.
    pub end: u32,
    /// The byte range between the braces of the callback. A callback without braces, such
    /// as `() => check()`, has no body.
    pub body: Option<(u32, u32)>,
    /// The test calls directly in the callback of a chapter, in source order. The list is
    /// empty for a test.
    pub children: Vec<JsTestCall>,
}

/// The result of `parse_js` for one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JsFile {
    /// The documentation comment for the whole file.
    pub module_docs: Option<JsDocs>,
    /// The last line of the module docs and of the import statements before the first other
    /// statement, counted from 1, or 0 when the file has neither.
    pub preamble_end_line: u32,
    /// The top-level declarations in source order, exported or not.
    pub declarations: Vec<JsDeclaration>,
    /// The exports in source order, with one entry for the overloads of a function.
    pub exports: Vec<JsExport>,
    /// The local name of the default export, or `default` for a default export without a
    /// name. A default export from another module has no local name.
    pub default_export: Option<String>,
    /// The imports in source order. An export from another module is not in this list.
    pub imports: Vec<JsImport>,
    /// The test calls at the top level, in source order.
    pub tests: Vec<JsTestCall>,
    /// The byte ranges of the identifiers that refer to a value or a type, in source order.
    /// The name of a JSX component is included, and the name of an HTML element is not.
    pub identifiers: Vec<(u32, u32)>,
    /// Whether the parser found an error. The other fields are empty when the parser cannot
    /// recover from the error.
    pub has_errors: bool,
}

/// Reads the JavaScript or TypeScript file at `path`, which contains `text`. The path
/// extension selects the syntax, and an unknown extension selects TSX.
pub fn parse_js(path: &str, text: &str) -> JsFile {
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    // Many projects use JSX in `.js` files as well.
    let source_type = source_type.with_jsx(source_type.is_jsx() || source_type.is_javascript());
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, source_type).parse();
    if parsed.fatal_error {
        return JsFile {
            has_errors: true,
            ..JsFile::default()
        };
    }
    let mut reader = JsReader::new(text, &parsed.program);
    reader.file.has_errors = !parsed.diagnostics.is_empty();
    reader.read_program(&parsed.program);
    reader.file
}

/// A comment in the source text.
#[derive(Clone, Copy)]
struct SourceComment<'s> {
    /// The byte range, including the comment markers.
    span: Span,
    /// The text between the comment markers.
    content: &'s str,
    /// Whether the comment starts with `//`.
    is_line: bool,
}

impl SourceComment<'_> {
    /// Returns whether the comment is a `/** */` comment that documents code. A license
    /// header, an instruction for a tool and a banner of `*` characters do not.
    fn is_documentation(&self) -> bool {
        !self.is_line
            && self.content.starts_with('*')
            && !self.content.starts_with("**")
            && (contains_tag(self.content, MODULE_TAGS)
                || !(contains_tag(self.content, HEADER_TAGS)
                    || remove_gutters(self.content).starts_with("Copyright")))
    }
}

/// Copies the facts from a syntax tree into a `JsFile`.
struct JsReader<'s> {
    /// The source text.
    text: &'s str,
    /// The byte offset of each newline.
    newlines: Vec<usize>,
    /// The comments in source order.
    comments: Vec<SourceComment<'s>>,
    /// The byte offset of the module docs.
    module_docs_start: Option<u32>,
    /// The imports that are found, each with its byte offset.
    imports: Vec<(u32, JsImport)>,
    /// The result.
    file: JsFile,
}

impl<'s> JsReader<'s> {
    /// Creates a reader for the program that the parser returned for `text`.
    fn new(text: &'s str, program: &Program<'_>) -> Self {
        let comments = program
            .comments
            .iter()
            .map(|comment| SourceComment {
                span: comment.span,
                content: slice_span(text, comment.content_span()),
                is_line: comment.is_line(),
            })
            .collect();
        JsReader {
            text,
            newlines: text.match_indices('\n').map(|(offset, _)| offset).collect(),
            comments,
            module_docs_start: None,
            imports: Vec::new(),
            file: JsFile::default(),
        }
    }

    /// Reads each part of the program into the result.
    fn read_program(&mut self, program: &Program<'_>) {
        self.read_module_docs(program);
        let import_end = program
            .body
            .iter()
            .take_while(|statement| is_import(statement))
            .last()
            .map_or(0, |statement| self.find_line(statement.span().end));
        let docs_end = self
            .file
            .module_docs
            .as_ref()
            .map_or(0, |docs| docs.end_line);
        self.file.preamble_end_line = import_end.max(docs_end);

        for statement in &program.body {
            self.read_statement(statement);
        }
        self.file.tests = self.read_test_calls(&program.body);

        let mut references = ReferenceCollector::default();
        references.visit_program(program);
        references.identifiers.sort_unstable();
        references.identifiers.dedup();
        self.file.identifiers = references.identifiers;
        for (span, specifier, type_only) in references.dynamic_imports {
            let binding = JsImportBinding::SideEffect;
            self.push_import(span.start, specifier, binding, type_only, true);
        }
        self.imports.sort_by_key(|(start, _)| *start);
        self.file.imports = self.imports.drain(..).map(|(_, import)| import).collect();
    }

    /// Reads the first documentation comment when it documents the whole file and not the
    /// first declaration.
    fn read_module_docs(&mut self, program: &Program<'_>) {
        let first = program.body.first();
        let first_start = first.map_or(self.text.len() as u32, |statement| statement.span().start);
        let mut candidates = self
            .comments
            .iter()
            .filter(|comment| comment.span.end <= first_start && comment.is_documentation());
        let Some(comment) = candidates.next().copied() else {
            return;
        };
        let after = &self.text[comment.span.end as usize..];
        let precedes_blank_line = after.split_once('\n').is_some_and(|(_, rest)| {
            rest.lines()
                .next()
                .is_some_and(|line| line.trim().is_empty())
        });
        let documents_module = candidates.next().is_some()
            || contains_tag(comment.content, MODULE_TAGS)
            || precedes_blank_line
            || first.is_none_or(is_import_or_reexport)
            || program
                .directives
                .iter()
                .any(|directive| directive.span.start >= comment.span.end);
        if documents_module {
            self.module_docs_start = Some(comment.span.start);
            let text = remove_module_tags(&remove_gutters(comment.content));
            self.file.module_docs = self.build_docs(text, comment.span);
        }
    }

    /// Reads the declarations, the exports and the static imports of a top-level statement.
    fn read_statement(&mut self, statement: &Statement<'_>) {
        let line = self.find_line(statement.span().start);
        match statement {
            Statement::ImportDeclaration(import) => self.read_import(import),
            Statement::ExportAllDeclaration(export) => {
                let module = read_string(&export.source);
                let (name, source) = match &export.exported {
                    Some(name) => (
                        name.name().to_string(),
                        JsExportSource::Namespace { module },
                    ),
                    None => (String::new(), JsExportSource::Star { module }),
                };
                self.push_export(name, source, export.export_kind.is_type(), line);
            }
            Statement::ExportFromDeclaration(export) => {
                for specifier in &export.specifiers {
                    let source = JsExportSource::From {
                        module: read_string(&export.source),
                        name: specifier.local.name().to_string(),
                    };
                    let type_only = export.export_kind.is_type() || specifier.export_kind.is_type();
                    let line = self.find_line(specifier.span.start);
                    self.push_export(
                        specifier.exported.name().to_string(),
                        source,
                        type_only,
                        line,
                    );
                }
            }
            Statement::ExportNamedDeclaration(export) => {
                for specifier in &export.specifiers {
                    let local = specifier.local.name().to_string();
                    let mut name = specifier.exported.name().to_string();
                    if name == "default" {
                        name.clone_from(&local);
                        self.file.default_export = Some(local.clone());
                    }
                    let type_only = export.export_kind.is_type() || specifier.export_kind.is_type();
                    let line = self.find_line(specifier.span.start);
                    self.push_export(name, JsExportSource::Local { name: local }, type_only, line);
                }
            }
            Statement::ExportDeclaration(export) => {
                let first = self.file.declarations.len();
                self.read_declaration(&export.declaration, export.span);
                let names: Vec<String> = self.file.declarations[first..]
                    .iter()
                    .map(|declaration| declaration.name.clone())
                    .collect();
                for name in names {
                    self.push_export(name.clone(), JsExportSource::Local { name }, false, line);
                }
            }
            Statement::ExportDefaultDeclaration(export) => {
                let name = self.read_default_export(export);
                self.push_default_export(name, line);
            }
            Statement::TSExportAssignment(export) => {
                let name = self.read_default_expression(&export.expression, export.span);
                self.push_default_export(name, line);
            }
            _ => {
                if let Some(declaration) = statement.as_declaration() {
                    self.read_declaration(declaration, statement.span());
                }
            }
        }
    }

    /// Adds an export, unless the list already contains the same name and source, as is the
    /// case for the second overload signature of a function.
    fn push_export(&mut self, name: String, source: JsExportSource, type_only: bool, line: u32) {
        let is_known = self
            .file
            .exports
            .iter()
            .any(|export| export.name == name && export.source == source);
        if !is_known {
            self.file.exports.push(JsExport {
                name,
                source,
                type_only,
                line,
            });
        }
    }

    /// Adds the default export of the local object `name`.
    fn push_default_export(&mut self, name: String, line: u32) {
        self.file.default_export = Some(name.clone());
        self.push_export(name.clone(), JsExportSource::Local { name }, false, line);
    }

    /// Adds an import that starts at the byte offset `start`.
    fn push_import(
        &mut self,
        start: u32,
        specifier: String,
        binding: JsImportBinding,
        type_only: bool,
        is_dynamic: bool,
    ) {
        let import = JsImport {
            specifier,
            binding,
            type_only,
            is_dynamic,
            line: self.find_line(start),
        };
        self.imports.push((start, import));
    }

    /// Adds an import for each name of an `import` statement.
    fn read_import(&mut self, import: &ImportDeclaration<'_>) {
        let specifier = read_string(&import.source);
        let names = import
            .specifiers
            .as_ref()
            .map_or(&[][..], |specifiers| specifiers.as_slice());
        let is_type = import.import_kind.is_type();
        if names.is_empty() {
            let binding = JsImportBinding::SideEffect;
            self.push_import(
                import.span.start,
                specifier.clone(),
                binding,
                is_type,
                false,
            );
        }
        for name in names {
            let local = name.local().name.to_string();
            let (binding, type_only) = match name {
                ImportDeclarationSpecifier::ImportSpecifier(name) => {
                    let imported = name.imported.name().to_string();
                    (
                        JsImportBinding::Name { imported, local },
                        is_type || name.import_kind.is_type(),
                    )
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    (JsImportBinding::Default { local }, is_type)
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                    (JsImportBinding::Namespace { local }, is_type)
                }
            };
            self.push_import(
                name.span().start,
                specifier.clone(),
                binding,
                type_only,
                false,
            );
        }
    }

    /// Reads the object of an `export default` statement and returns its name.
    fn read_default_export(&mut self, export: &ExportDefaultDeclaration<'_>) -> String {
        match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                self.read_function(function, export.span)
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                self.read_class(class, export.span)
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                let name = interface.id.name.to_string();
                let signature = self.read_code(interface.span);
                self.push_declaration(&name, JsKind::Interface, signature, export.span);
                name
            }
            expression => self.read_default_expression(expression.to_expression(), export.span),
        }
    }

    /// Returns the name that a default export expression refers to. Another expression
    /// becomes a declaration with the name `default`.
    fn read_default_expression(&mut self, expression: &Expression<'_>, outer: Span) -> String {
        let inner = expression.get_inner_expression();
        if let Expression::Identifier(identifier) = inner {
            return identifier.name.to_string();
        }
        let start = expression.span().start;
        let (kind, signature) = match find_function_signature_end(inner, self.text) {
            Some(end) => (JsKind::Function, self.read_code(Span::new(start, end))),
            None if self.is_short_literal(expression) => (
                JsKind::Variable,
                format!("default = {}", self.read_code(expression.span())),
            ),
            None => (JsKind::Variable, "default".to_string()),
        };
        self.push_declaration("default", kind, signature, outer);
        "default".to_string()
    }

    /// Reads a declaration. The span `outer` also contains the `export` keyword.
    fn read_declaration(&mut self, declaration: &Declaration<'_>, outer: Span) {
        let (name, kind, signature) = match declaration {
            Declaration::VariableDeclaration(variables) => {
                return self.read_variables(variables, outer);
            }
            Declaration::FunctionDeclaration(function) => {
                self.read_function(function, outer);
                return;
            }
            Declaration::ClassDeclaration(class) => {
                self.read_class(class, outer);
                return;
            }
            Declaration::TSImportEqualsDeclaration(import) => {
                return self.read_import_assignment(import);
            }
            Declaration::TSInterfaceDeclaration(interface) => (
                interface.id.name.to_string(),
                JsKind::Interface,
                self.read_code(interface.span),
            ),
            Declaration::TSTypeAliasDeclaration(alias) => (
                alias.id.name.to_string(),
                JsKind::TypeAlias,
                self.read_code(alias.span),
            ),
            Declaration::TSEnumDeclaration(enumeration) => (
                enumeration.id.name.to_string(),
                JsKind::Enum,
                self.read_code(enumeration.span),
            ),
            Declaration::TSNamespaceDeclaration(namespace) => (
                namespace.id.name.to_string(),
                JsKind::Namespace,
                self.read_block_header(namespace.span),
            ),
            Declaration::TSExternalModuleDeclaration(module) => (
                read_string(&module.id),
                JsKind::Namespace,
                self.read_block_header(module.span),
            ),
            Declaration::TSGlobalDeclaration(global) => (
                "global".to_string(),
                JsKind::Namespace,
                self.read_block_header(global.span),
            ),
        };
        self.push_declaration(&name, kind, signature, outer);
    }

    /// Adds a declaration with the documentation comment above `outer`.
    fn push_declaration(&mut self, name: &str, kind: JsKind, signature: String, outer: Span) {
        self.file.declarations.push(JsDeclaration {
            name: name.to_string(),
            kind,
            signature,
            docs: self.find_docs_above(outer.start, false),
            line: self.find_line(outer.start),
            end_line: self.find_line(outer.end),
            start: outer.start,
            end: outer.end,
        });
    }

    /// Adds the import of an `import local = require("module")` statement. The statement
    /// `import local = Namespace.name` adds nothing.
    fn read_import_assignment(&mut self, import: &TSImportEqualsDeclaration<'_>) {
        if let TSModuleReference::ExternalModuleReference(module) = &import.module_reference {
            let local = import.id.name.to_string();
            self.push_import(
                import.span.start,
                read_string(&module.expression),
                JsImportBinding::Default { local },
                import.import_kind.is_type(),
                false,
            );
        }
    }

    /// Adds the declaration of a function and returns its name.
    fn read_function(&mut self, function: &Function<'_>, outer: Span) -> String {
        let name = read_declared_name(function.id.as_ref());
        let end = function
            .body
            .as_ref()
            .map_or(function.span.end, |body| body.span.start);
        let signature = self.read_code(Span::new(function.span.start, end));
        self.push_declaration(&name, JsKind::Function, signature, outer);
        name
    }

    /// Adds the declaration of a class with its public members and returns its name.
    fn read_class(&mut self, class: &Class<'_>, outer: Span) -> String {
        let name = read_declared_name(class.id.as_ref());
        let decorators = class.decorators.iter().map(GetSpan::span);
        let start = skip_decorators(class.span.start, decorators.clone());
        let mut signature = self.read_code(Span::new(start, class.body.span.start));
        let members: Vec<String> = class
            .body
            .body
            .iter()
            .filter_map(|member| self.read_class_member(member))
            .collect();
        if !members.is_empty() {
            signature.push_str(" {\n");
            for member in members {
                for line in format!("{member};").lines() {
                    signature.push_str(format!("  {line}").trim_end());
                    signature.push('\n');
                }
            }
            signature.push('}');
        }
        // A decorator can be before the `export` keyword.
        let outer_start = decorators
            .map(|span| span.start)
            .fold(outer.start, u32::min);
        self.push_declaration(
            &name,
            JsKind::Class,
            signature,
            Span::new(outer_start, outer.end),
        );
        name
    }

    /// Returns the code of a public class member without its body. A private or protected
    /// member, a member with the `@internal` tag and a `static` block return `None`.
    fn read_class_member(&self, member: &ClassElement<'_>) -> Option<String> {
        let span = member.span();
        let (decorators, accessibility, initializer) = match member {
            ClassElement::StaticBlock(_) => return None,
            ClassElement::TSIndexSignature(_) => (None, None, None),
            ClassElement::MethodDefinition(method) => {
                (Some(&method.decorators), method.accessibility, None)
            }
            ClassElement::PropertyDefinition(property) => (
                Some(&property.decorators),
                property.accessibility,
                property.value.as_ref(),
            ),
            ClassElement::AccessorProperty(property) => (
                Some(&property.decorators),
                property.accessibility,
                property.value.as_ref(),
            ),
        };
        let is_hidden = matches!(
            accessibility,
            Some(TSAccessibility::Private | TSAccessibility::Protected)
        ) || member
            .property_key()
            .is_some_and(PropertyKey::is_private_identifier)
            || self
                .find_docs_above(span.start, false)
                .is_some_and(|docs| contains_tag(&docs.text, &["internal"]));
        if is_hidden {
            return None;
        }
        let decorator_spans = decorators.into_iter().flatten().map(GetSpan::span);
        let start = skip_decorators(span.start, decorator_spans);
        if let ClassElement::MethodDefinition(method) = member {
            let body = method.value.body.as_ref();
            let end = body.map_or(span.end, |body| body.span.start);
            return Some(self.read_code(Span::new(start, end)));
        }
        Some(
            self.read_initialized_code(Span::new(start, span.end), initializer)
                .0,
        )
    }

    /// Adds a declaration for each name that a `const`, `let`, `var` or `using` statement
    /// declares.
    fn read_variables(&mut self, variables: &VariableDeclaration<'_>, outer: Span) {
        let keyword = variables.kind.as_str();
        for (position, declarator) in variables.declarations.iter().enumerate() {
            // A statement with one declarator has the range of the statement.
            let start = if position == 0 {
                outer.start
            } else {
                declarator.span.start
            };
            let is_last = position + 1 == variables.declarations.len();
            let end = if is_last {
                outer.end
            } else {
                declarator.span.end
            };
            self.read_variable(declarator, keyword, Span::new(start, end));
        }
    }

    /// Adds a declaration for each name in one declarator of a variable statement.
    fn read_variable(&mut self, declarator: &VariableDeclarator<'_>, keyword: &str, outer: Span) {
        if let BindingPattern::BindingIdentifier(identifier) = &declarator.id {
            let (code, is_function) =
                self.read_initialized_code(declarator.span, declarator.init.as_ref());
            let kind = if is_function {
                JsKind::Function
            } else {
                JsKind::Variable
            };
            self.push_declaration(&identifier.name, kind, format!("{keyword} {code}"), outer);
            return;
        }
        for identifier in declarator.id.get_binding_identifiers() {
            let signature = format!("{keyword} {}", identifier.name);
            self.push_declaration(&identifier.name, JsKind::Variable, signature, outer);
        }
    }

    /// Returns the code of a variable or property, and whether the initializer is a
    /// function. A function has no body, and another initializer is present only when it is a
    /// short literal.
    fn read_initialized_code(
        &self,
        span: Span,
        initializer: Option<&Expression<'_>>,
    ) -> (String, bool) {
        let Some(initializer) = initializer else {
            return (self.read_code(span), false);
        };
        let inner = initializer.get_inner_expression();
        if let Some(end) = find_function_signature_end(inner, self.text) {
            return (self.read_code(Span::new(span.start, end)), true);
        }
        if self.is_short_literal(initializer) {
            let end = initializer.span().end;
            return (self.read_code(Span::new(span.start, end)), false);
        }
        let code = self.read_code(Span::new(span.start, initializer.span().start));
        (code.trim_end_matches('=').trim_end().to_string(), false)
    }

    /// Returns whether an expression is a literal on one line that is short enough for a
    /// signature.
    fn is_short_literal(&self, expression: &Expression<'_>) -> bool {
        let mut inner = expression.get_inner_expression();
        if let Expression::UnaryExpression(unary) = inner {
            inner = &unary.argument;
        }
        let is_literal = match inner {
            Expression::TemplateLiteral(template) => template.expressions.is_empty(),
            _ => inner.is_literal(),
        };
        let code = slice_span(self.text, expression.span());
        is_literal && code.len() <= MAXIMUM_LITERAL_LENGTH && !code.contains('\n')
    }

    /// Returns the code in `span` without a leading `declare` and a trailing `;`. Each line
    /// after the first loses the indentation of the line on which the code starts.
    fn read_code(&self, span: Span) -> String {
        let code = slice_span(self.text, span);
        let code = code
            .strip_prefix("declare")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map_or(code, str::trim_start);
        let indentation = self
            .find_line_prefix(span.start)
            .chars()
            .take_while(|character| character.is_whitespace())
            .count();
        let code = code.trim_end().trim_end_matches(';').trim_end();
        let lines: Vec<&str> = code
            .lines()
            .enumerate()
            .map(|(position, line)| {
                let indented = line
                    .chars()
                    .take_while(|character| character.is_whitespace());
                let removed = if position == 0 { 0 } else { indentation };
                let length = indented.take(removed).map(char::len_utf8).sum::<usize>();
                line[length..].trim_end()
            })
            .collect();
        lines.join("\n")
    }

    /// Returns the code in `span` up to the first `{`.
    fn read_block_header(&self, span: Span) -> String {
        let code = self.read_code(span);
        let end = code.find('{').unwrap_or(code.len());
        code[..end].trim_end().to_string()
    }

    /// Returns the test calls among `statements`.
    fn read_test_calls(&self, statements: &[Statement<'_>]) -> Vec<JsTestCall> {
        statements
            .iter()
            .filter_map(|statement| self.read_test_call(statement))
            .collect()
    }

    /// Returns the test call of a statement, or `None` when the statement is something else.
    fn read_test_call(&self, statement: &Statement<'_>) -> Option<JsTestCall> {
        let Statement::ExpressionStatement(statement) = statement else {
            return None;
        };
        let mut expression = statement.expression.get_inner_expression();
        if let Expression::AwaitExpression(awaited) = expression {
            expression = awaited.argument.get_inner_expression();
        }
        let Expression::CallExpression(call) = expression else {
            return None;
        };
        let kind = read_test_kind(&call.callee)?;
        let first = call.arguments.first()?;
        let title = read_title(first);
        let callback = find_callback(call);
        // A call such as `test.skip(condition)` has no title and no callback.
        if title.is_none() && callback.is_none() {
            return None;
        }
        let name = title.clone().unwrap_or_else(|| {
            let words = slice_span(self.text, first.span()).split_whitespace();
            words.collect::<Vec<&str>>().join(" ")
        });
        let body = callback.and_then(find_function_body);
        let children = match (kind, body) {
            (JsTestKind::Chapter, Some(body)) => self.read_test_calls(&body.statements),
            _ => Vec::new(),
        };
        Some(JsTestCall {
            kind,
            title,
            name,
            docs: self.find_docs_above(statement.span.start, true),
            line: self.find_line(statement.span.start),
            end_line: self.find_line(statement.span.end),
            start: statement.span.start,
            end: statement.span.end,
            body: body.map(|body| (body.span.start + 1, body.span.end - 1)),
            children,
        })
    }

    /// Returns the documentation comment directly above the byte offset `start`, with no
    /// blank line or code between them. Other comments between them are allowed. With
    /// `accept_line_comments`, adjacent `//` comments count when there is no `/** */` comment.
    fn find_docs_above(&self, start: u32, accept_line_comments: bool) -> Option<JsDocs> {
        let mut next_start = start;
        let mut line_comments: Vec<SourceComment<'_>> = Vec::new();
        let count = self
            .comments
            .partition_point(|comment| comment.span.end <= start);
        for comment in self.comments[..count].iter().rev() {
            let gap = slice_span(self.text, Span::new(comment.span.end, next_start));
            // A comment after code on an earlier line belongs to that code.
            let is_trailing =
                gap.contains('\n') && !self.find_line_prefix(comment.span.start).trim().is_empty();
            if !gap.trim().is_empty()
                || gap.matches('\n').count() > 1
                || is_trailing
                || self.module_docs_start == Some(comment.span.start)
            {
                break;
            }
            if comment.is_documentation() {
                return self.build_docs(remove_gutters(comment.content), comment.span);
            }
            if comment.is_line {
                line_comments.push(*comment);
            }
            next_start = comment.span.start;
        }
        line_comments.reverse();
        line_comments.retain(|comment| is_prose(comment.content));
        let first = line_comments.first().filter(|_| accept_line_comments)?;
        let lines: Vec<&str> = line_comments
            .iter()
            .map(|comment| {
                comment
                    .content
                    .strip_prefix(' ')
                    .unwrap_or(comment.content)
                    .trim_end()
            })
            .collect();
        let end = line_comments.iter().map(|comment| comment.span.end).max()?;
        self.build_docs(lines.join("\n"), Span::new(first.span.start, end))
    }

    /// Returns docs with the lines of `span`, or `None` when `text` is empty.
    fn build_docs(&self, text: String, span: Span) -> Option<JsDocs> {
        (!text.is_empty()).then(|| JsDocs {
            text,
            line: self.find_line(span.start),
            end_line: self.find_line(span.end),
        })
    }

    /// Returns the line of a byte offset, counted from 1.
    fn find_line(&self, offset: u32) -> u32 {
        let count = self
            .newlines
            .partition_point(|newline| *newline < offset as usize);
        count as u32 + 1
    }

    /// Returns the text between the start of the line and a byte offset.
    fn find_line_prefix(&self, offset: u32) -> &'s str {
        let before = &self.text[..offset as usize];
        let start = before.rfind('\n').map_or(0, |newline| newline + 1);
        // A byte order mark is not whitespace for `str::trim`.
        before[start..].trim_start_matches('\u{feff}')
    }
}

/// Returns the text in `span`.
fn slice_span(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

/// Returns the value of a string literal. A half of a surrogate pair is escaped.
fn read_string(literal: &StringLiteral<'_>) -> String {
    literal.value.display().to_string()
}

/// Returns the name of a function or class, or `default` when it has none.
fn read_declared_name(identifier: Option<&BindingIdentifier<'_>>) -> String {
    identifier.map_or_else(
        || "default".to_string(),
        |identifier| identifier.name.to_string(),
    )
}

/// Returns the first byte offset at or after `start` that is not in a decorator or in the
/// `export` keywords after it.
fn skip_decorators(start: u32, decorators: impl Iterator<Item = Span>) -> u32 {
    decorators.map(|span| span.end).fold(start, u32::max)
}

/// Returns whether a statement is an `import` statement.
fn is_import(statement: &Statement<'_>) -> bool {
    matches!(
        statement,
        Statement::ImportDeclaration(_) | Statement::TSImportEqualsDeclaration(_)
    )
}

/// Returns whether a statement is an import or a list of exports, which has no
/// documentation comment of its own.
fn is_import_or_reexport(statement: &Statement<'_>) -> bool {
    is_import(statement)
        || matches!(
            statement,
            Statement::ExportAllDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
        )
}

/// Returns the byte offset at which the signature of a function expression ends, or `None`
/// for another expression.
fn find_function_signature_end(expression: &Expression<'_>, text: &str) -> Option<u32> {
    match expression {
        Expression::ArrowFunctionExpression(arrow) => {
            let start = arrow.params.span.end;
            let code = slice_span(text, Span::new(start, arrow.body.span().start));
            code.rfind("=>").map(|offset| start + offset as u32)
        }
        Expression::FunctionExpression(function) => {
            function.body.as_ref().map(|body| body.span.start)
        }
        _ => None,
    }
}

/// Returns the body of a function expression that has braces.
fn find_function_body<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e FunctionBody<'a>> {
    match expression {
        Expression::FunctionExpression(function) => function.body.as_deref(),
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => Some(body),
            _ => None,
        },
        _ => None,
    }
}

/// Returns the last argument of a call that is a function.
fn find_callback<'e, 'a>(call: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    call.arguments
        .iter()
        .rev()
        .filter_map(Argument::as_expression)
        .map(Expression::get_inner_expression)
        .find(|argument| argument.is_function())
}

/// Returns the value of an argument that is a string or a template without expressions.
fn read_title(argument: &Argument<'_>) -> Option<String> {
    match argument.as_expression()?.get_inner_expression() {
        Expression::StringLiteral(literal) => Some(read_string(literal)),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            let quasi = template.quasis.first()?;
            quasi
                .value
                .cooked
                .map(|cooked| cooked.display().to_string())
        }
        _ => None,
    }
}

/// Returns the kind of test that a call of `callee` registers, as in `describe.each(rows)`
/// and `Deno.test`, or `None` when it registers no test.
fn read_test_kind(callee: &Expression<'_>) -> Option<JsTestKind> {
    let mut properties: Vec<&str> = Vec::new();
    let mut expression = callee.get_inner_expression();
    let base = loop {
        expression = match expression {
            Expression::StaticMemberExpression(member) => {
                properties.push(member.property.name.as_str());
                member.object.get_inner_expression()
            }
            Expression::CallExpression(call) => call.callee.get_inner_expression(),
            Expression::TaggedTemplateExpression(template) => template.tag.get_inner_expression(),
            Expression::Identifier(identifier) => break identifier.name.as_str(),
            _ => return None,
        };
    };
    let base = if base == "Deno" {
        properties.pop()?
    } else {
        base
    };
    let mut kind = match base {
        "describe" | "suite" | "context" => JsTestKind::Chapter,
        "it" | "test" | "specify" => JsTestKind::Test,
        _ => return None,
    };
    for property in properties {
        // Playwright and `node:test` have a `test.describe` function.
        if matches!(property, "describe" | "suite") {
            kind = JsTestKind::Chapter;
        } else if !TEST_MODIFIERS.contains(&property) {
            return None;
        }
    }
    Some(kind)
}

/// Returns whether a documentation comment has one of the `names` as a block tag.
fn contains_tag(content: &str, names: &[&str]) -> bool {
    JSDoc::new(content, Span::new(0, content.len() as u32))
        .tags()
        .iter()
        .any(|tag| names.contains(&tag.kind.parsed()))
}

/// Returns whether a `//` comment has text for a reader. A separator line and an
/// instruction for a tool do not.
fn is_prose(content: &str) -> bool {
    content.contains(char::is_alphanumeric)
        && !TOOL_COMMENT_STARTS
            .iter()
            .any(|start| content.trim_start().starts_with(start))
}

/// Returns the text of a `/** */` comment without the `*` at the start of each line and
/// without the blank lines around the text.
fn remove_gutters(content: &str) -> String {
    let content = content.strip_prefix('*').unwrap_or(content);
    let (first, rest) = content.split_once('\n').unwrap_or((content, ""));
    // The last line contains only the indentation of the comment marker at the end.
    let has_gutters = rest
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.is_empty())
        .all(|line| line.starts_with('*'));
    let indentation = rest
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut lines = vec![first.trim()];
    lines.extend(rest.lines().map(|line| {
        let line = if has_gutters {
            let line = line.trim_start();
            let line = line.strip_prefix('*').unwrap_or(line);
            line.strip_prefix(' ').unwrap_or(line)
        } else {
            line.get(indentation..).unwrap_or_default()
        };
        line.trim_end()
    }));
    join_without_outer_blank_lines(&lines)
}

/// Returns the docs of a file without the tags that only mark them as such. The text after
/// `@file` and `@fileoverview` stays, and the module name after `@module` does not.
fn remove_module_tags(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter_map(|line| {
            let (tag, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            match tag {
                "@module" => None,
                "@packageDocumentation" | "@fileoverview" | "@file" => {
                    let rest = rest.trim_start();
                    (!rest.is_empty()).then_some(rest)
                }
                _ => Some(line),
            }
        })
        .collect();
    join_without_outer_blank_lines(&lines)
}

/// Joins lines, without the blank lines at the start and at the end.
fn join_without_outer_blank_lines(lines: &[&str]) -> String {
    lines.join("\n").trim_matches('\n').to_string()
}

/// Collects the references to names and the `import("module")` expressions and types.
#[derive(Default)]
struct ReferenceCollector {
    /// The byte ranges of the references.
    identifiers: Vec<(u32, u32)>,
    /// The span, the module specifier and whether the import is in a type.
    dynamic_imports: Vec<(Span, String, bool)>,
}

impl<'a> Visit<'a> for ReferenceCollector {
    /// Adds the byte range of a reference.
    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        self.identifiers
            .push((identifier.span.start, identifier.span.end));
    }

    /// Adds an `import("module")` expression whose argument is a string.
    fn visit_import_expression(&mut self, import: &ImportExpression<'a>) {
        if let Expression::StringLiteral(source) = &import.source {
            self.dynamic_imports
                .push((import.span, read_string(source), false));
        }
        walk::walk_import_expression(self, import);
    }

    /// Adds an `import("module")` type.
    fn visit_ts_import_type(&mut self, import: &TSImportType<'a>) {
        self.dynamic_imports
            .push((import.span, read_string(&import.source), true));
        walk::walk_ts_import_type(self, import);
    }
}

/// The kind of a `JsLexeme`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JsLexemeKind {
    /// A name, which can also be a keyword that is used as a name.
    Identifier,
    /// A keyword, including `true`, `null` and type keywords such as `string`.
    Keyword,
    /// A number.
    Number,
    /// A string in quotes.
    String,
    /// A template without expressions, or the part of a template around an expression,
    /// including the `${` and `}` markers.
    Template,
    /// A regular expression.
    RegularExpression,
    /// Text between JSX tags.
    JsxText,
    /// An operator, a bracket or a separator.
    Punctuation,
    /// A comment.
    Comment,
}

/// A token or a comment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JsLexeme {
    /// The kind of the token.
    pub(crate) kind: JsLexemeKind,
    /// The byte offset at which the token starts.
    pub(crate) start: usize,
    /// The byte offset after the end of the token.
    pub(crate) end: usize,
}

/// The code before and after a fragment that can complete it to a program. The first entry
/// that parses is used.
const FRAGMENT_CONTEXTS: &[(&str, &str)] = &[
    ("", ""),
    // The header of a class or function.
    ("", "\n{}"),
    // The signature of an arrow function.
    ("", " => {}"),
    // The signature of a function without a name.
    ("(", "\n{})"),
    // A list of class members.
    ("class _ {", "\n}"),
    // The body of a test.
    ("async function _() {", "\n}"),
];

/// Returns the tokens and comments of a program or of a fragment, such as a signature
/// without a body, a list of class members or a function body. When no context completes
/// the fragment, the tokens come from a scan that does not recognize regular expressions,
/// JSX text and the expressions in templates.
pub(crate) fn lex_js(text: &str) -> Vec<JsLexeme> {
    for source_type in [SourceType::tsx(), SourceType::ts()] {
        for (prefix, suffix) in FRAGMENT_CONTEXTS {
            if let Some(lexemes) = lex_in_context(text, prefix, suffix, source_type) {
                return lexemes;
            }
        }
    }
    scan_lexemes(text)
}

/// Returns the tokens and comments of `text` when the parser accepts it between `prefix`
/// and `suffix`.
fn lex_in_context(
    text: &str,
    prefix: &str,
    suffix: &str,
    source_type: SourceType,
) -> Option<Vec<JsLexeme>> {
    let source = format!("{prefix}{text}{suffix}");
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &source, source_type)
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..ParseOptions::default()
        })
        .with_config(TokensParserConfig)
        .parse();
    if parsed.fatal_error {
        return None;
    }
    let mut names = NameCollector::default();
    names.visit_program(&parsed.program);
    names.starts.sort_unstable();

    let tokens = parsed.tokens.iter().map(|token| {
        let kind = classify_token(token, &names.starts);
        (kind, token.start(), token.end())
    });
    let comments = parsed
        .program
        .comments
        .iter()
        .map(|comment| (JsLexemeKind::Comment, comment.span.start, comment.span.end));
    let mut lexemes: Vec<JsLexeme> = tokens
        .chain(comments)
        .map(|(kind, start, end)| (kind, start as usize, end as usize))
        .filter(|(_, start, end)| {
            start < end && *start >= prefix.len() && *end <= prefix.len() + text.len()
        })
        .map(|(kind, start, end)| JsLexeme {
            kind,
            start: start - prefix.len(),
            end: end - prefix.len(),
        })
        .collect();
    lexemes.sort_by_key(|lexeme| lexeme.start);
    Some(lexemes)
}

/// Returns the kind of a token. The list `names` contains the sorted byte offsets of the
/// names in the syntax tree, because a word such as `type` can be a keyword or a name.
fn classify_token(token: &Token, names: &[u32]) -> JsLexemeKind {
    match token.kind() {
        Kind::Ident | Kind::PrivateIdentifier => JsLexemeKind::Identifier,
        Kind::Str => JsLexemeKind::String,
        Kind::RegExp => JsLexemeKind::RegularExpression,
        Kind::JSXText => JsLexemeKind::JsxText,
        Kind::HashbangComment => JsLexemeKind::Comment,
        Kind::NoSubstitutionTemplate
        | Kind::TemplateHead
        | Kind::TemplateMiddle
        | Kind::TemplateTail => JsLexemeKind::Template,
        kind if kind.is_number() => JsLexemeKind::Number,
        kind if kind.is_any_keyword() => {
            if names.binary_search(&token.start()).is_ok() {
                JsLexemeKind::Identifier
            } else {
                JsLexemeKind::Keyword
            }
        }
        _ => JsLexemeKind::Punctuation,
    }
}

/// Collects the byte offsets at which names start.
#[derive(Default)]
struct NameCollector {
    /// The byte offsets.
    starts: Vec<u32>,
}

impl<'a> Visit<'a> for NameCollector {
    /// Adds the name of a property, a method or an export.
    fn visit_identifier_name(&mut self, identifier: &IdentifierName<'a>) {
        self.starts.push(identifier.span.start);
    }

    /// Adds a reference.
    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        self.starts.push(identifier.span.start);
    }

    /// Adds the name of a declaration.
    fn visit_binding_identifier(&mut self, identifier: &BindingIdentifier<'a>) {
        self.starts.push(identifier.span.start);
    }

    /// Adds the name of a label.
    fn visit_label_identifier(&mut self, identifier: &LabelIdentifier<'a>) {
        self.starts.push(identifier.span.start);
    }

    /// Adds the name of a JSX element or attribute.
    fn visit_jsx_identifier(&mut self, identifier: &JSXIdentifier<'a>) {
        self.starts.push(identifier.span.start);
    }
}

/// Returns the tokens of code that the parser does not accept.
fn scan_lexemes(text: &str) -> Vec<JsLexeme> {
    let mut lexemes = Vec::new();
    let mut start = 0;
    while let Some(character) = text[start..].chars().next() {
        let rest = &text[start..];
        let (kind, length) = if rest.starts_with("//") {
            (JsLexemeKind::Comment, rest.find('\n').unwrap_or(rest.len()))
        } else if rest.starts_with("/*") {
            let length = rest.find("*/").map_or(rest.len(), |offset| offset + 2);
            (JsLexemeKind::Comment, length)
        } else if matches!(character, '"' | '\'') {
            (JsLexemeKind::String, measure_quoted_text(rest, character))
        } else if character == '`' {
            (JsLexemeKind::Template, measure_quoted_text(rest, character))
        } else if character.is_ascii_digit() {
            let is_part = |next: char| next.is_alphanumeric() || matches!(next, '.' | '_');
            let length = rest.find(|next| !is_part(next)).unwrap_or(rest.len());
            (JsLexemeKind::Number, length)
        } else if is_identifier_start(character) {
            let length = rest
                .find(|next| !is_identifier_part(next))
                .unwrap_or(rest.len());
            if is_reserved_keyword(&rest[..length]) {
                (JsLexemeKind::Keyword, length)
            } else {
                (JsLexemeKind::Identifier, length)
            }
        } else {
            (JsLexemeKind::Punctuation, character.len_utf8())
        };
        let end = start + length;
        if !character.is_whitespace() {
            lexemes.push(JsLexeme { kind, start, end });
        }
        start = end;
    }
    lexemes
}

/// Returns the length of the quoted text at the start of `text`, including the quotes. A
/// string without a closing quote ends at the end of the line, and a template without one
/// ends at the end of the text.
fn measure_quoted_text(text: &str, quote: char) -> usize {
    let mut is_escaped = false;
    for (offset, character) in text.char_indices().skip(1) {
        if is_escaped {
            is_escaped = false;
        } else if character == quote {
            return offset + 1;
        } else if character == '\n' && quote != '`' {
            return offset;
        } else {
            is_escaped = character == '\\';
        }
    }
    text.len()
}
