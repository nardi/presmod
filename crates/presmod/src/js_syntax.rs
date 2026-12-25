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
        // The span starts with whitespace when it starts after a decorator.
        let code = slice_span(self.text, span).trim_start();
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
    // The parser returns no token for a hashbang line, so its lexeme is added here.
    if text.starts_with("#!") {
        let end = text.find(['\r', '\n']).unwrap_or(text.len());
        let hashbang = JsLexeme {
            kind: JsLexemeKind::Comment,
            start: 0,
            end,
        };
        let rest = lex_js(&text[end..]).into_iter().map(|lexeme| JsLexeme {
            start: lexeme.start + end,
            end: lexeme.end + end,
            ..lexeme
        });
        return std::iter::once(hashbang).chain(rest).collect();
    }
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

#[cfg(test)]
mod tests {
    //! Shows which declarations, imports, exports, comments, test calls and lexemes the
    //! reader returns for JavaScript and TypeScript code.
    use super::{
        JsDeclaration, JsDocs, JsExport, JsExportSource, JsFile, JsImport, JsImportBinding, JsKind,
        JsLexeme, JsLexemeKind, JsTestCall, JsTestKind, lex_js, parse_js,
    };
    use crate::summaries::DefinitionKindName;
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    /// Parses `text` as a TypeScript file.
    fn parse_ts(text: &str) -> JsFile {
        parse_js("sample.ts", text)
    }

    /// Returns the names of the top-level declarations of `file`, in source order.
    fn declaration_names(file: &JsFile) -> Vec<&str> {
        file.declarations
            .iter()
            .map(|declaration| declaration.name.as_str())
            .collect()
    }

    /// Returns the kind and the text of each lexeme in `lexemes`, which are lexemes of `text`.
    fn pair_lexemes(text: &str, lexemes: Vec<JsLexeme>) -> Vec<(JsLexemeKind, &str)> {
        lexemes
            .into_iter()
            .map(|lexeme| (lexeme.kind, &text[lexeme.start..lexeme.end]))
            .collect()
    }

    /// Returns the kind and the text of each lexeme that `lex_js` returns for `text`.
    fn lex_pairs(text: &str) -> Vec<(JsLexemeKind, &str)> {
        pair_lexemes(text, lex_js(text))
    }

    /// Returns the kind and the text of each lexeme that `scan_lexemes` returns for `text`.
    fn scan_pairs(text: &str) -> Vec<(JsLexemeKind, &str)> {
        pair_lexemes(text, super::scan_lexemes(text))
    }

    /// Returns the text inside each byte range of `ranges`.
    fn range_texts<'t>(text: &'t str, ranges: &[(u32, u32)]) -> Vec<&'t str> {
        ranges
            .iter()
            .map(|(start, end)| &text[*start as usize..*end as usize])
            .collect()
    }

    /// Returns an import of `specifier` on `line` that adds `binding`.
    fn static_import(
        specifier: &str,
        binding: JsImportBinding,
        type_only: bool,
        line: u32,
    ) -> JsImport {
        JsImport {
            specifier: specifier.to_owned(),
            binding,
            type_only,
            is_dynamic: false,
            line,
        }
    }

    /// Returns the binding of the named import `imported` that is called `local`.
    fn named_binding(imported: &str, local: &str) -> JsImportBinding {
        JsImportBinding::Name {
            imported: imported.to_owned(),
            local: local.to_owned(),
        }
    }

    /// Returns the binding of a default import that is called `local`.
    fn default_binding(local: &str) -> JsImportBinding {
        JsImportBinding::Default {
            local: local.to_owned(),
        }
    }

    /// Returns the binding of a namespace import that is called `local`.
    fn namespace_binding(local: &str) -> JsImportBinding {
        JsImportBinding::Namespace {
            local: local.to_owned(),
        }
    }

    /// `parse_js` reads a function, a class, an interface, a type alias, an enum and a namespace.
    #[test]
    fn parse_js_reads_each_kind_of_declaration() {
        let text = "\
export function add(left: number, right: number): number {
  return left + right;
}
export class Shape {
  area(): number {
    return 0;
  }
}
export interface Named {
  name: string;
}
export type Identifier = string;
export enum Color {
  Red,
}
export namespace Shapes {
  export const sides = 4;
}
";
        let file = parse_ts(text);
        let kinds: Vec<(&str, JsKind)> = file
            .declarations
            .iter()
            .map(|declaration| (declaration.name.as_str(), declaration.kind))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("add", JsKind::Function),
                ("Shape", JsKind::Class),
                ("Named", JsKind::Interface),
                ("Identifier", JsKind::TypeAlias),
                ("Color", JsKind::Enum),
                ("Shapes", JsKind::Namespace),
            ]
        );
    }

    /// `parse_js` keeps the code of each declaration without its body, `export`, or the trailing `;`.
    #[test]
    fn parse_js_keeps_the_signature_of_each_declaration() {
        let text = "\
export function add(left: number, right: number): number {
  return left + right;
}
export class Shape {
  area(): number {
    return 0;
  }
}
export interface Named {
  name: string;
}
export type Identifier = string;
export enum Color {
  Red,
}
export namespace Shapes {
  export const sides = 4;
}
";
        let file = parse_ts(text);
        let signatures: Vec<&str> = file
            .declarations
            .iter()
            .map(|declaration| declaration.signature.as_str())
            .collect();
        assert_eq!(
            signatures,
            vec![
                "function add(left: number, right: number): number",
                "class Shape {\n  area(): number;\n}",
                "interface Named {\n  name: string;\n}",
                "type Identifier = string",
                "enum Color {\n  Red,\n}",
                "namespace Shapes",
            ]
        );
    }

    /// `parse_js` reads the module of an ambient `declare module` block as a namespace.
    #[test]
    fn parse_js_reads_an_ambient_module_as_a_namespace() {
        let text = "\
declare module \"pkg\" {
  export const version: string;
}
declare global {
  interface Window {}
}
";
        let file = parse_ts(text);
        let found: Vec<(&str, JsKind, &str)> = file
            .declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.name.as_str(),
                    declaration.kind,
                    declaration.signature.as_str(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("pkg", JsKind::Namespace, "module \"pkg\""),
                ("global", JsKind::Namespace, "global"),
            ]
        );
    }

    /// `parse_js` reads each name of a variable statement as its own declaration.
    #[test]
    fn parse_js_reads_each_name_of_a_variable_statement() {
        let text = "\
export const first = 1, second = 2;
const { alpha, beta: gamma } = source;
let [left, right] = pair;
";
        let file = parse_ts(text);
        let found: Vec<(&str, &str, u32, u32)> = file
            .declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.name.as_str(),
                    declaration.signature.as_str(),
                    declaration.line,
                    declaration.end_line,
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("first", "const first = 1", 1, 1),
                ("second", "const second = 2", 1, 1),
                ("alpha", "const alpha", 2, 2),
                ("gamma", "const gamma", 2, 2),
                ("left", "let left", 3, 3),
                ("right", "let right", 3, 3),
            ]
        );
        assert_eq!(
            file.exports
                .iter()
                .map(|export| export.name.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
    }

    /// `parse_js` reports a variable whose initializer is a function as a function.
    #[test]
    fn parse_js_reads_a_variable_holding_a_function_as_a_function() {
        let text = "\
let arrow = (value: number) => value * 2;
const expression = function (text: string) {
  return text;
};
";
        let file = parse_ts(text);
        let found: Vec<(&str, JsKind, &str)> = file
            .declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.name.as_str(),
                    declaration.kind,
                    declaration.signature.as_str(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("arrow", JsKind::Function, "let arrow = (value: number)"),
                (
                    "expression",
                    JsKind::Function,
                    "const expression = function (text: string)"
                ),
            ]
        );
    }

    /// `parse_js` keeps a short literal initializer and omits any other initializer.
    #[test]
    fn parse_js_keeps_only_short_literal_initializers() {
        let text = "\
const count = 3;
const label = \"a\";
const negative = -1;
const template = `plain`;
const interpolated = `a${count}`;
const call = build(1);
const longText = \"this string is longer than forty bytes in total\";
const multiline = `line
break`;
let pending;
";
        let file = parse_ts(text);
        let signatures: Vec<&str> = file
            .declarations
            .iter()
            .map(|declaration| declaration.signature.as_str())
            .collect();
        assert_eq!(
            signatures,
            vec![
                "const count = 3",
                "const label = \"a\"",
                "const negative = -1",
                "const template = `plain`",
                "const interpolated",
                "const call",
                "const longText",
                "const multiline",
                "let pending",
            ]
        );
    }

    /// `parse_js` reads the public members of a class and omits the hidden members.
    #[test]
    fn parse_js_reads_the_public_members_of_a_class() {
        let text = "\
export class Account {
  owner: string = \"anon\";
  private balance = 0;
  protected audit(): void {}
  #secret = 1;
  static count = 0;
  accessor limit = 10;
  declared;
  [key: string]: unknown;
  static {
    Account.count += 1;
  }
  /** @internal */
  reset(): void {}
  constructor(readonly id: string) {}
  deposit(amount: number): number {
    return this.balance += amount;
  }
  run(
    first: number,
    second: string,
  ): void {}
}
";
        let file = parse_ts(text);
        assert_eq!(
            file.declarations[0].signature,
            "class Account {\n  owner: string = \"anon\";\n  static count = 0;\n  accessor limit = 10;\n  declared;\n  [key: string]: unknown;\n  constructor(readonly id: string);\n  deposit(amount: number): number;\n  run(\n    first: number,\n    second: string,\n  ): void;\n}"
        );
    }

    /// `parse_js` reads a class without public members as a class without a body.
    #[test]
    fn parse_js_reads_an_empty_class_without_a_body() {
        let file = parse_ts("export class Empty {}\n");
        assert_eq!(file.declarations[0].signature, "class Empty");
        assert_eq!(file.declarations[0].kind, JsKind::Class);
    }

    /// `parse_js` removes member decorators from a class signature without blank lines.
    #[test]
    fn parse_js_removes_member_decorators_without_blank_lines() {
        let text = "export class A {\n  @log\n  run() {}\n  @log stop() {}\n}\n";
        let file = parse_ts(text);
        assert_eq!(
            file.declarations[0].signature,
            "class A {\n  run();\n  stop();\n}"
        );
    }

    /// `parse_js` starts a class declaration at a decorator that precedes `export`.
    #[test]
    fn parse_js_starts_a_decorated_class_at_its_decorator() {
        let text = "@sealed\nexport class Sealed {}\n";
        let file = parse_ts(text);
        assert_eq!(file.declarations[0].start, 0);
        assert_eq!(file.declarations[0].line, 1);
        assert_eq!(file.declarations[0].end_line, 2);
    }

    /// `parse_js` gives a declaration the documentation comment directly above it.
    #[test]
    fn parse_js_gives_a_declaration_its_documentation_comment() {
        let text = "\
/**
 * Adds numbers.
 *
 * @param left The first value.
 */
export function add(left: number) {}
";
        let file = parse_ts(text);
        assert_eq!(
            file.declarations[0].docs,
            Some(JsDocs {
                text: "Adds numbers.\n\n@param left The first value.".to_owned(),
                line: 1,
                end_line: 5,
            })
        );
    }

    /// `parse_js` reads the position and the code of a variable declaration.
    #[test]
    fn parse_js_reads_the_position_of_a_declaration() {
        let file = parse_ts("export const value = 1;\n");
        assert_eq!(
            file.declarations,
            vec![JsDeclaration {
                name: "value".to_owned(),
                kind: JsKind::Variable,
                signature: "const value = 1".to_owned(),
                docs: None,
                line: 1,
                end_line: 1,
                start: 0,
                end: 23,
            }]
        );
    }

    /// `parse_js` removes the indentation from a comment that has no leading `*` on each line.
    #[test]
    fn parse_js_removes_the_indentation_of_a_comment_without_gutters() {
        let text = "\
/**
   Indented line.
   Second line.
   */
export const value = 1;
";
        let file = parse_ts(text);
        let docs = file.declarations[0].docs.as_ref().expect("docs");
        assert_eq!(docs.text, "Indented line.\nSecond line.");
    }

    /// `parse_js` gives no documentation to a license, a banner, a copyright or a plain comment.
    #[test]
    fn parse_js_gives_no_docs_to_license_banners_and_plain_comments() {
        let text = "\
/* Plain comment. */
export const plain = 1;
/** @license MIT */
export const licensed = 2;
/** Copyright 2024 Example. */
export const copyright = 3;
/*********/
export const banner = 4;
// Line comment.
export const line = 5;
";
        let file = parse_ts(text);
        assert_eq!(file.module_docs, None);
        assert!(
            file.declarations
                .iter()
                .all(|declaration| declaration.docs.is_none())
        );
        assert_eq!(file.declarations.len(), 5);
    }

    /// `parse_js` gives no documentation to a declaration that follows a trailing comment.
    #[test]
    fn parse_js_gives_no_docs_after_a_trailing_comment() {
        let text = "const first = 1; // Note.\nexport const second = 2;\n";
        let file = parse_ts(text);
        assert_eq!(file.declarations[1].docs, None);
    }

    /// `parse_js` gives no documentation across a blank line and keeps the comment as file docs.
    #[test]
    fn parse_js_reads_a_comment_before_a_blank_line_as_file_docs() {
        let text = "/** Helpers for parsing. */\n\nexport const value = 1;\n";
        let file = parse_ts(text);
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Helpers for parsing.");
        assert_eq!(file.declarations[0].docs, None);
    }

    /// `parse_js` reads the documentation of a declaration that is above other comments.
    #[test]
    fn parse_js_reads_docs_above_other_comments() {
        let text = "const first = 1;\n/** Adds. */\n// Between.\nexport const second = 2;\n";
        let file = parse_ts(text);
        let docs = file.declarations[1].docs.as_ref().expect("docs");
        assert_eq!(docs.text, "Adds.");
    }

    /// `parse_js` reads a documentation comment as the file docs when it is the only comment.
    #[test]
    fn parse_js_reads_a_comment_in_a_file_without_statements_as_file_docs() {
        let file = parse_ts("/** Only a comment. */\n");
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Only a comment.");
        assert_eq!(module_docs.line, 1);
        assert_eq!(file.preamble_end_line, 1);
    }

    /// `parse_js` reads a file with no text as an empty file.
    #[test]
    fn parse_js_reads_an_empty_file_as_an_empty_file() {
        assert_eq!(parse_ts(""), JsFile::default());
    }

    /// `parse_js` reads a comment that is followed by a directive as the file docs.
    #[test]
    fn parse_js_reads_a_comment_before_a_directive_as_file_docs() {
        let text = "/** Module docs. */\n\"use strict\";\nexport const value = 1;\n";
        let file = parse_ts(text);
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Module docs.");
    }

    /// `parse_js` reads a comment before a re-export as the file docs.
    #[test]
    fn parse_js_reads_a_comment_before_a_re_export_as_file_docs() {
        let text = "/** Re-exports. */\nexport * from \"./all.js\";\n";
        let file = parse_ts(text);
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Re-exports.");
        assert_eq!(file.exports.len(), 1);

        let named = "/** Names. */\nexport { first } from \"./first.js\";\n";
        let file = parse_ts(named);
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Names.");
    }

    /// `parse_js` reads a file comment that starts with a tag and removes the module tags.
    #[test]
    fn parse_js_removes_the_module_tags_from_file_docs() {
        let text = "\
/**
 * @packageDocumentation
 * Shapes for the demo.
 * @module shapes
 */
import { Shape } from \"./shape\";
";
        let file = parse_ts(text);
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Shapes for the demo.");
        assert_eq!(module_docs.line, 1);
        assert_eq!(module_docs.end_line, 5);
        assert_eq!(file.preamble_end_line, 6);
    }

    /// `parse_js` keeps the text after a `@file` tag in the file docs.
    #[test]
    fn parse_js_keeps_the_text_after_a_file_tag() {
        let file = parse_ts("/** @file Parser helpers. */\nexport const value = 1;\n");
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "Parser helpers.");
    }

    /// `parse_js` reads the first comment as the file docs when a second comment follows it.
    #[test]
    fn parse_js_reads_the_first_of_two_comments_as_file_docs() {
        let text = "/** One. */\n/** Two. */\nexport const value = 1;\n";
        let file = parse_ts(text);
        let module_docs = file.module_docs.as_ref().expect("module docs");
        assert_eq!(module_docs.text, "One.");
        let docs = file.declarations[0].docs.as_ref().expect("docs");
        assert_eq!(docs.text, "Two.");
    }

    /// `parse_js` gives no documentation to a declaration that the file docs already use.
    #[test]
    fn parse_js_gives_no_docs_to_a_declaration_that_follows_file_docs() {
        let text = "/** Module. */\n\nexport const value = 1;\n";
        let file = parse_ts(text);
        assert_eq!(file.declarations[0].docs, None);
    }

    /// `parse_js` reads the declaration docs of a comment that does not document the file.
    #[test]
    fn parse_js_reads_a_comment_before_a_declaration_as_its_docs() {
        let text = "/** Adds numbers. */\nexport function add() {}\n";
        let file = parse_ts(text);
        assert_eq!(file.module_docs, None);
        let docs = file.declarations[0].docs.as_ref().expect("docs");
        assert_eq!(docs.text, "Adds numbers.");
    }

    /// `parse_js` gives no documentation to a declaration when the comment is empty.
    #[test]
    fn parse_js_gives_no_docs_for_an_empty_documentation_comment() {
        let file = parse_ts("/** */\nexport const value = 1;\n");
        assert_eq!(file.declarations[0].docs, None);
    }

    /// `parse_js` reads the line of the first and the last line comments of a documentation
    /// block for a test call.
    #[test]
    fn parse_js_reads_line_comments_as_the_docs_of_a_test() {
        let text = "\
describe(\"Group\", () => {
  // eslint-disable-next-line no-undef
  // Checks the first case.
  it(\"first\", () => {});
  /// <reference types=\"node\" />
  // ----
  it(\"second\", () => {});
});
";
        let file = parse_ts(text);
        let chapter = &file.tests[0];
        assert_eq!(
            chapter.children[0].docs.as_ref().expect("docs").text,
            "Checks the first case."
        );
        assert_eq!(chapter.children[1].docs, None);
    }

    /// `parse_js` ignores line comments for the declarations that have only line comments.
    #[test]
    fn parse_js_ignores_line_comments_above_a_declaration() {
        let file = parse_ts("// Checks the value.\nexport const value = 1;\n");
        assert_eq!(file.declarations[0].docs, None);
    }

    /// `parse_js` reads the default export of a function, a class and an interface.
    #[test]
    fn parse_js_reads_the_default_export_of_a_named_declaration() {
        let function = parse_ts("export default function greet() {}\n");
        assert_eq!(function.default_export.as_deref(), Some("greet"));
        assert_eq!(function.declarations[0].kind, JsKind::Function);
        assert_eq!(
            function.exports,
            vec![JsExport {
                name: "greet".to_owned(),
                source: JsExportSource::Local {
                    name: "greet".to_owned(),
                },
                type_only: false,
                line: 1,
            }]
        );

        let class = parse_ts("export default class {}\n");
        assert_eq!(class.default_export.as_deref(), Some("default"));
        assert_eq!(class.declarations[0].name, "default");
        assert_eq!(class.declarations[0].kind, JsKind::Class);

        let interface = parse_ts("export default interface Props {}\n");
        assert_eq!(interface.default_export.as_deref(), Some("Props"));
        assert_eq!(interface.declarations[0].kind, JsKind::Interface);
    }

    /// `parse_js` reads the default export of an expression as a declaration called `default`.
    #[test]
    fn parse_js_reads_the_default_export_of_an_expression() {
        let arrow = parse_ts("export default (value: number) => value * 2;\n");
        assert_eq!(arrow.declarations[0].name, "default");
        assert_eq!(arrow.declarations[0].kind, JsKind::Function);
        assert_eq!(arrow.declarations[0].signature, "(value: number)");

        let literal = parse_ts("export default 42;\n");
        assert_eq!(literal.declarations[0].signature, "default = 42");
        assert_eq!(literal.declarations[0].kind, JsKind::Variable);

        let long =
            parse_ts("export default \"a string that is longer than forty bytes in all\";\n");
        assert_eq!(long.declarations[0].signature, "default");

        let call = parse_ts("export default build(1);\n");
        assert_eq!(call.declarations[0].signature, "default");
        assert_eq!(call.default_export.as_deref(), Some("default"));

        let existing = parse_ts("const existing = 1;\nexport default existing;\n");
        assert_eq!(existing.default_export.as_deref(), Some("existing"));
        assert_eq!(declaration_names(&existing), vec!["existing"]);
    }

    /// `parse_js` reads a function or class without a name as a declaration called `default`.
    #[test]
    fn parse_js_names_an_unnamed_default_function_default() {
        let file = parse_ts("export default function () {}\n");
        assert_eq!(file.declarations[0].name, "default");
        assert_eq!(file.declarations[0].kind, JsKind::Function);
        assert_eq!(file.default_export.as_deref(), Some("default"));
    }

    /// `parse_js` reads an `export =` statement as the default export.
    #[test]
    fn parse_js_reads_an_export_assignment_as_the_default_export() {
        let identifier = parse_ts("const legacy = 1;\nexport = legacy;\n");
        assert_eq!(identifier.default_export.as_deref(), Some("legacy"));
        assert_eq!(identifier.exports[0].name, "legacy");

        let literal = parse_ts("export = 7;\n");
        assert_eq!(literal.default_export.as_deref(), Some("default"));
        assert_eq!(literal.declarations[0].signature, "default = 7");
    }

    /// `parse_js` reads each name of a local export list and the local name of a default export.
    #[test]
    fn parse_js_reads_a_local_export_list() {
        let text = "\
const local = 1;
export { local, local as renamed, local as default };
export type { Options };
interface Options {}
";
        let file = parse_ts(text);
        assert_eq!(file.default_export.as_deref(), Some("local"));
        assert_eq!(
            file.exports,
            vec![
                JsExport {
                    name: "local".to_owned(),
                    source: JsExportSource::Local {
                        name: "local".to_owned(),
                    },
                    type_only: false,
                    line: 2,
                },
                JsExport {
                    name: "renamed".to_owned(),
                    source: JsExportSource::Local {
                        name: "local".to_owned(),
                    },
                    type_only: false,
                    line: 2,
                },
                JsExport {
                    name: "Options".to_owned(),
                    source: JsExportSource::Local {
                        name: "Options".to_owned(),
                    },
                    type_only: true,
                    line: 3,
                },
            ]
        );
    }

    /// `parse_js` reads each re-export as a `from` export, and a namespace re-export as a
    /// `namespace` export.
    #[test]
    fn parse_js_reads_each_kind_of_re_export() {
        let text = "\
export * from \"./all.js\";
export * as tools from \"./tools.js\";
export type * from \"./types.js\";
export { first, second as renamed } from \"./module.js\";
export type { Options } from \"./types.js\";
";
        let file = parse_ts(text);
        let found: Vec<(&str, JsExportSource, bool, u32)> = file
            .exports
            .iter()
            .map(|export| {
                (
                    export.name.as_str(),
                    export.source.clone(),
                    export.type_only,
                    export.line,
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                (
                    "",
                    JsExportSource::Star {
                        module: "./all.js".to_owned(),
                    },
                    false,
                    1,
                ),
                (
                    "tools",
                    JsExportSource::Namespace {
                        module: "./tools.js".to_owned(),
                    },
                    false,
                    2,
                ),
                (
                    "",
                    JsExportSource::Star {
                        module: "./types.js".to_owned(),
                    },
                    true,
                    3,
                ),
                (
                    "first",
                    JsExportSource::From {
                        module: "./module.js".to_owned(),
                        name: "first".to_owned(),
                    },
                    false,
                    4,
                ),
                (
                    "renamed",
                    JsExportSource::From {
                        module: "./module.js".to_owned(),
                        name: "second".to_owned(),
                    },
                    false,
                    4,
                ),
                (
                    "Options",
                    JsExportSource::From {
                        module: "./types.js".to_owned(),
                        name: "Options".to_owned(),
                    },
                    true,
                    5,
                ),
            ]
        );
    }

    /// `parse_js` reads each overload of a function as a declaration and exports the name once.
    #[test]
    fn parse_js_reads_each_overload_as_a_declaration() {
        let text = "\
export const first = 1, second = 2;
export function over(value: string): void;
export function over(value: number): void;
export function over(value: unknown) {}
";
        let file = parse_ts(text);
        assert_eq!(
            declaration_names(&file),
            vec!["first", "second", "over", "over", "over"]
        );
        assert_eq!(
            file.declarations[2].signature,
            "function over(value: string): void"
        );
        assert_eq!(
            file.declarations[4].signature,
            "function over(value: unknown)"
        );
        let exported: Vec<(&str, u32)> = file
            .exports
            .iter()
            .map(|export| (export.name.as_str(), export.line))
            .collect();
        assert_eq!(exported, vec![("first", 1), ("second", 1), ("over", 2)]);
    }

    /// `parse_js` reads each import form as one import for each name that it adds.
    #[test]
    fn parse_js_reads_each_kind_of_import() {
        let text = "\
import \"./polyfill.js\";
import fallback, { first, second as renamed } from \"./module.js\";
import * as everything from \"./all.js\";
import type { Options } from \"./types.js\";
import { type Token, Kind } from \"./lexer.js\";
import {} from \"./empty.js\";
import local = require(\"legacy\");
import type Legacy = require(\"legacy-types\");
import Alias = Namespace.Member;
";
        let file = parse_ts(text);
        assert_eq!(
            file.imports,
            vec![
                static_import("./polyfill.js", JsImportBinding::SideEffect, false, 1),
                static_import("./module.js", default_binding("fallback"), false, 2),
                static_import("./module.js", named_binding("first", "first"), false, 2),
                static_import("./module.js", named_binding("second", "renamed"), false, 2),
                static_import("./all.js", namespace_binding("everything"), false, 3),
                static_import("./types.js", named_binding("Options", "Options"), true, 4),
                static_import("./lexer.js", named_binding("Token", "Token"), true, 5),
                static_import("./lexer.js", named_binding("Kind", "Kind"), false, 5),
                static_import("./empty.js", JsImportBinding::SideEffect, false, 6),
                static_import("legacy", default_binding("local"), false, 7),
                static_import("legacy-types", default_binding("Legacy"), true, 8),
            ]
        );
    }

    /// `parse_js` reads each `import()` expression and `import()` type with a string argument as
    /// a dynamic import, in source order with the static imports.
    #[test]
    fn parse_js_reads_dynamic_imports_in_source_order() {
        let text = "\
const lazy = import(\"./lazy.js\");
import eager from \"./eager.js\";
type Shape = typeof import(\"./shape.js\");
const name = \"x\";
const computed = import(name);
";
        let file = parse_ts(text);
        assert_eq!(
            file.imports,
            vec![
                JsImport {
                    specifier: "./lazy.js".to_owned(),
                    binding: JsImportBinding::SideEffect,
                    type_only: false,
                    is_dynamic: true,
                    line: 1,
                },
                static_import("./eager.js", default_binding("eager"), false, 2),
                JsImport {
                    specifier: "./shape.js".to_owned(),
                    binding: JsImportBinding::SideEffect,
                    type_only: true,
                    is_dynamic: true,
                    line: 3,
                },
            ]
        );
    }

    /// `parse_js` reads the names that the file references, including the component of JSX.
    #[test]
    fn parse_js_reads_the_references_of_a_file() {
        let text = "\
const first = 1;
const second = first + first;
console.log(second);
const view = <Widget label=\"x\"><span /></Widget>;
";
        let file = parse_js("sample.tsx", text);
        let names = range_texts(text, &file.identifiers);
        assert_eq!(
            names,
            vec!["first", "first", "console", "second", "Widget", "Widget"]
        );
    }

    /// `parse_js` reads a `.js` file with JSX and an unknown extension with TSX syntax.
    #[test]
    fn parse_js_accepts_jsx_in_javascript_and_unknown_files() {
        let javascript = parse_js("component.js", "export const view = <div />;\n");
        assert!(!javascript.has_errors);
        assert_eq!(declaration_names(&javascript), vec!["view"]);

        let unknown = parse_js("notes.txt", "export const view = <p />;\n");
        assert!(!unknown.has_errors);
    }

    /// `parse_js` reports a recoverable error and keeps the declarations that it reads.
    #[test]
    fn parse_js_reports_a_recoverable_error_and_keeps_the_declarations() {
        let file = parse_ts("export function ok() {}\n\"unterminated\n");
        assert!(file.has_errors);
        assert_eq!(declaration_names(&file), vec!["ok"]);
    }

    /// `parse_js` returns an empty file with an error when the parser cannot recover.
    #[test]
    fn parse_js_returns_an_empty_file_when_the_parser_fails() {
        let file = parse_ts("enum Color { 1 = 2 }\n");
        assert_eq!(
            file,
            JsFile {
                has_errors: true,
                ..JsFile::default()
            }
        );
    }

    /// `JsKind::definition_kind` maps each kind to the definition kind of the summaries.
    #[test]
    fn js_kind_maps_to_a_definition_kind() {
        assert_eq!(
            JsKind::Function.definition_kind(),
            DefinitionKindName::Function
        );
        assert_eq!(JsKind::Class.definition_kind(), DefinitionKindName::Class);
        assert_eq!(
            JsKind::Interface.definition_kind(),
            DefinitionKindName::Class
        );
        assert_eq!(JsKind::Enum.definition_kind(), DefinitionKindName::Class);
        assert_eq!(
            JsKind::Namespace.definition_kind(),
            DefinitionKindName::Class
        );
        assert_eq!(
            JsKind::TypeAlias.definition_kind(),
            DefinitionKindName::Attribute
        );
        assert_eq!(
            JsKind::Variable.definition_kind(),
            DefinitionKindName::Attribute
        );
    }

    /// `parse_js` reads the test calls of a chapter with their titles, kinds and children.
    #[test]
    fn parse_js_reads_the_tests_of_a_chapter() {
        let text = "\
describe(\"Widget\", () => {
  /** Adds two numbers. */
  it(\"adds\", () => {});
  test.skip(\"skipped\", () => {});
  test.only(`only`, () => {});
  suite.each(rows)(\"row\", () => {});
});
";
        let file = parse_ts(text);
        assert_eq!(file.tests.len(), 1);
        let chapter: &JsTestCall = &file.tests[0];
        assert_eq!(chapter.kind, JsTestKind::Chapter);
        assert_eq!(chapter.title.as_deref(), Some("Widget"));
        assert_eq!(chapter.name, "Widget");
        assert_eq!(chapter.line, 1);
        assert_eq!(chapter.end_line, 7);
        let children: Vec<(&str, JsTestKind)> = chapter
            .children
            .iter()
            .map(|child| (child.name.as_str(), child.kind))
            .collect();
        assert_eq!(
            children,
            vec![
                ("adds", JsTestKind::Test),
                ("skipped", JsTestKind::Test),
                ("only", JsTestKind::Test),
                ("row", JsTestKind::Chapter),
            ]
        );
        assert_eq!(
            chapter.children[0].docs.as_ref().expect("docs").text,
            "Adds two numbers."
        );
        assert!(chapter.children[1].children.is_empty());
    }

    /// `parse_js` reads a test whose title is a template without expressions.
    #[test]
    fn parse_js_reads_a_title_from_a_template_without_expressions() {
        let file = parse_ts("test(`plain title`, () => {});\n");
        assert_eq!(file.tests[0].title.as_deref(), Some("plain title"));
        assert_eq!(file.tests[0].name, "plain title");
    }

    /// `parse_js` names a test from its first argument when the argument has no string title.
    #[test]
    fn parse_js_names_a_test_from_its_first_argument_without_a_title() {
        let text = "\
it(`with ${value}`, () => {});
it(makeTitle( \"a\",   \"b\" ), () => {});
";
        let file = parse_ts(text);
        assert_eq!(file.tests[0].title, None);
        assert_eq!(file.tests[0].name, "`with ${value}`");
        assert_eq!(file.tests[1].title, None);
        assert_eq!(file.tests[1].name, "makeTitle( \"a\", \"b\" )");
    }

    /// `parse_js` ignores a call that registers no test.
    #[test]
    fn parse_js_ignores_calls_that_register_no_test() {
        let text = "\
helper(\"x\", () => {});
test.skip(condition);
test.beforeEach(() => {});
describe.foo(\"x\", () => {});
console.log(\"x\");
Deno(\"x\", () => {});
it();
const value = 1;
await value;
";
        let file = parse_ts(text);
        assert!(file.tests.is_empty());
    }

    /// `parse_js` ignores a test call whose callee starts with an expression that is not a name.
    #[test]
    fn parse_js_ignores_a_test_call_on_an_expression() {
        let file = parse_ts("(flag ? suite : other).each(\"x\", () => {});\n");
        assert!(file.tests.is_empty());
    }

    /// `find_function_body` returns no body for an expression that is not a function.
    #[test]
    fn find_function_body_returns_no_body_for_another_expression() {
        let allocator = Allocator::default();
        let expression = Parser::new(&allocator, "value", SourceType::ts())
            .parse_expression()
            .expect("expression");
        assert!(super::find_function_body(&expression).is_none());
    }

    /// `parse_js` reads a test with `await`, a `describe` modifier and a `Deno` test.
    #[test]
    fn parse_js_reads_await_and_modifier_test_calls() {
        let text = "\
await test(\"awaited\", async () => {});
test.describe(\"Playwright\", () => {});
Deno.test(\"deno\", () => {});
Deno.test.ignore(\"ignored\", () => {});
describe.each`
  a | b
`(\"pair\", () => {});
";
        let file = parse_ts(text);
        let found: Vec<(&str, JsTestKind)> = file
            .tests
            .iter()
            .map(|test_call| (test_call.name.as_str(), test_call.kind))
            .collect();
        assert_eq!(
            found,
            vec![
                ("awaited", JsTestKind::Test),
                ("Playwright", JsTestKind::Chapter),
                ("deno", JsTestKind::Test),
                ("ignored", JsTestKind::Test),
                ("pair", JsTestKind::Chapter),
            ]
        );
    }

    /// `parse_js` reads a chapter that contains a function body and a test without a body.
    #[test]
    fn parse_js_reads_the_bodies_of_test_calls() {
        let text = "\
describe(\"fn\", function () { it(\"inner\", () => {}); });
it(\"arrow\", () => check());
it(\"reference\", helper);
";
        let file = parse_ts(text);
        let chapter = &file.tests[0];
        assert_eq!(chapter.children.len(), 1);
        assert_eq!(chapter.children[0].name, "inner");
        let body = chapter.body.expect("body");
        assert_eq!(
            text[body.0 as usize..body.1 as usize].trim(),
            "it(\"inner\", () => {});"
        );
        assert_eq!(file.tests[1].body, None);
        assert_eq!(file.tests[2].body, None);
        assert_eq!(file.tests[2].title.as_deref(), Some("reference"));
    }

    /// `parse_js` reads the first and the last line of a test call, counted from 1.
    #[test]
    fn parse_js_reads_the_line_offsets_of_a_test_call() {
        let file = parse_ts("\n\nit(\"third\", () => {});\n");
        assert_eq!(file.tests[0].line, 3);
        assert_eq!(file.tests[0].end_line, 3);
        assert_eq!(file.tests[0].kind, JsTestKind::Test);
    }

    /// `parse_js` reads the docs of a test after a byte order mark at the start of the file.
    #[test]
    fn parse_js_reads_docs_after_a_byte_order_mark() {
        let text = "\u{feff}// Doc line.\nit(\"after\", () => {});\n";
        let file = parse_ts(text);
        assert_eq!(file.tests[0].docs.as_ref().expect("docs").text, "Doc line.");
    }

    /// `parse_js` gives no docs to a test whose only comment is an instruction for a tool.
    #[test]
    fn parse_js_gives_no_docs_to_a_test_with_only_tool_comments() {
        let text = "/// <reference types=\"node\" />\nit(\"tool\", () => {});\n";
        let file = parse_ts(text);
        assert_eq!(file.tests[0].docs, None);
    }

    /// `parse_js` reads the imports of a file that has no import statements.
    #[test]
    fn parse_js_reads_no_imports_when_there_are_none() {
        let file = parse_ts("export const value = 1;\n");
        assert!(file.imports.is_empty());
        assert_eq!(file.preamble_end_line, 0);
    }

    /// `parse_js` sets the preamble end to the last import when the file has no docs.
    #[test]
    fn parse_js_sets_the_preamble_end_to_the_last_import() {
        let text = "import { a } from \"./a\";\nimport b = require(\"b\");\nexport const c = 1;\n";
        let file = parse_ts(text);
        assert_eq!(file.preamble_end_line, 2);
    }

    /// `lex_js` classifies the keywords, names, punctuation, strings and comments of a statement.
    #[test]
    fn lex_js_classifies_the_tokens_of_a_statement() {
        let text = "const value = \"text\"; // note\n";
        assert_eq!(
            lex_pairs(text),
            vec![
                (JsLexemeKind::Keyword, "const"),
                (JsLexemeKind::Identifier, "value"),
                (JsLexemeKind::Punctuation, "="),
                (JsLexemeKind::String, "\"text\""),
                (JsLexemeKind::Punctuation, ";"),
                (JsLexemeKind::Comment, "// note"),
            ]
        );
    }

    /// `lex_js` classifies a hashbang line as a comment.
    #[test]
    fn lex_js_classifies_a_hashbang_line_as_a_comment() {
        assert_eq!(
            lex_pairs("#!/usr/bin/env node\nconst a = 1;")[..2],
            [
                (JsLexemeKind::Comment, "#!/usr/bin/env node"),
                (JsLexemeKind::Keyword, "const"),
            ]
        );
    }

    /// `lex_js` returns the byte offsets of each lexeme, without the whitespace between them.
    #[test]
    fn lex_js_returns_the_byte_offsets_of_each_lexeme() {
        assert_eq!(
            lex_js("a = 1;\n"),
            vec![
                JsLexeme {
                    kind: JsLexemeKind::Identifier,
                    start: 0,
                    end: 1,
                },
                JsLexeme {
                    kind: JsLexemeKind::Punctuation,
                    start: 2,
                    end: 3,
                },
                JsLexeme {
                    kind: JsLexemeKind::Number,
                    start: 4,
                    end: 5,
                },
                JsLexeme {
                    kind: JsLexemeKind::Punctuation,
                    start: 5,
                    end: 6,
                },
            ]
        );
    }

    /// `lex_js` classifies a keyword that is used as a name as an identifier.
    #[test]
    fn lex_js_classifies_a_keyword_used_as_a_name_as_an_identifier() {
        let text = "const type = obj.type;\ntype Alias = string;\n";
        assert_eq!(
            lex_pairs(text),
            vec![
                (JsLexemeKind::Keyword, "const"),
                (JsLexemeKind::Identifier, "type"),
                (JsLexemeKind::Punctuation, "="),
                (JsLexemeKind::Identifier, "obj"),
                (JsLexemeKind::Punctuation, "."),
                (JsLexemeKind::Identifier, "type"),
                (JsLexemeKind::Punctuation, ";"),
                (JsLexemeKind::Keyword, "type"),
                (JsLexemeKind::Identifier, "Alias"),
                (JsLexemeKind::Punctuation, "="),
                (JsLexemeKind::Keyword, "string"),
                (JsLexemeKind::Punctuation, ";"),
            ]
        );
    }

    /// `lex_js` classifies hexadecimal, separated and decimal numbers as numbers.
    #[test]
    fn lex_js_classifies_each_form_of_a_number_as_a_number() {
        let text = "const numbers = [0x1f, 1_000, 3.5];\n";
        let numbers: Vec<&str> = lex_pairs(text)
            .into_iter()
            .filter(|(kind, _)| *kind == JsLexemeKind::Number)
            .map(|(_, token)| token)
            .collect();
        assert_eq!(numbers, vec!["0x1f", "1_000", "3.5"]);
    }

    /// `lex_js` classifies a template with and without an expression as a template.
    #[test]
    fn lex_js_classifies_the_parts_of_a_template() {
        let text = "const plain = `text`;\nconst mixed = `a${first}b`;\n";
        let templates: Vec<(JsLexemeKind, &str)> = lex_pairs(text)
            .into_iter()
            .filter(|(kind, _)| {
                *kind != JsLexemeKind::Keyword && *kind != JsLexemeKind::Punctuation
            })
            .collect();
        assert_eq!(
            templates,
            vec![
                (JsLexemeKind::Identifier, "plain"),
                (JsLexemeKind::Template, "`text`"),
                (JsLexemeKind::Identifier, "mixed"),
                (JsLexemeKind::Template, "`a${"),
                (JsLexemeKind::Identifier, "first"),
                (JsLexemeKind::Template, "}b`"),
            ]
        );
    }

    /// `lex_js` classifies a regular expression literal as a regular expression.
    #[test]
    fn lex_js_classifies_a_regular_expression_literal() {
        let text = "const pattern = /ab+c/gi;\n";
        assert!(lex_pairs(text).contains(&(JsLexemeKind::RegularExpression, "/ab+c/gi")));
    }

    /// `lex_js` classifies the text between JSX tags as JSX text.
    #[test]
    fn lex_js_classifies_the_text_of_jsx_as_jsx_text() {
        let text = "<p>Hello world</p>";
        let pairs = lex_pairs(text);
        assert!(pairs.contains(&(JsLexemeKind::JsxText, "Hello world")));
        assert!(pairs.contains(&(JsLexemeKind::Identifier, "p")));
    }

    /// `lex_js` classifies a private name and a label as identifiers.
    #[test]
    fn lex_js_classifies_a_private_name_and_a_label_as_identifiers() {
        let private = lex_pairs("class Box { #secret = 1; }");
        assert!(private.contains(&(JsLexemeKind::Identifier, "#secret")));

        let label = lex_pairs("outer: for (;;) { break outer; }");
        assert_eq!(label[0], (JsLexemeKind::Identifier, "outer"));
        assert!(label.contains(&(JsLexemeKind::Identifier, "outer")));
    }

    /// `lex_js` reads a list of class members without the wrapping class.
    #[test]
    fn lex_js_reads_a_list_of_class_members_without_the_wrapping_class() {
        let text = "value = 1;\nlabel(): void {}";
        let lexemes = lex_js(text);
        assert_eq!(lexemes[0].start, 0);
        assert_eq!(lexemes[0].end, 5);
        assert_eq!(&text[lexemes[0].start..lexemes[0].end], "value");
        assert!(!lex_pairs(text).contains(&(JsLexemeKind::Keyword, "class")));
        assert_eq!(lexemes.last().map(|lexeme| lexeme.end), Some(text.len()));
    }

    /// `scan_lexemes` classifies each kind of token in text without a parser.
    #[test]
    fn scan_lexemes_classifies_each_kind_of_token() {
        let text = "} \u{20ac} 'a\\'b' 0.5 name if `t` \"x\n\u{e9}";
        assert_eq!(
            scan_pairs(text),
            vec![
                (JsLexemeKind::Punctuation, "}"),
                (JsLexemeKind::Punctuation, "\u{20ac}"),
                (JsLexemeKind::String, "'a\\'b'"),
                (JsLexemeKind::Number, "0.5"),
                (JsLexemeKind::Identifier, "name"),
                (JsLexemeKind::Keyword, "if"),
                (JsLexemeKind::Template, "`t`"),
                (JsLexemeKind::String, "\"x"),
                (JsLexemeKind::Identifier, "\u{e9}"),
            ]
        );
    }

    /// `scan_lexemes` reads each comment up to its end, or up to the end of the text.
    #[test]
    fn scan_lexemes_reads_comments_up_to_their_end() {
        assert_eq!(
            scan_pairs("} /* a */ b /* open"),
            vec![
                (JsLexemeKind::Punctuation, "}"),
                (JsLexemeKind::Comment, "/* a */"),
                (JsLexemeKind::Identifier, "b"),
                (JsLexemeKind::Comment, "/* open"),
            ]
        );
        assert_eq!(
            scan_pairs("} // tail"),
            vec![
                (JsLexemeKind::Punctuation, "}"),
                (JsLexemeKind::Comment, "// tail"),
            ]
        );
    }

    /// `scan_lexemes` reads a template up to its closing backtick, or up to the end of the text.
    #[test]
    fn scan_lexemes_reads_a_template_that_spans_lines() {
        assert_eq!(
            scan_pairs("} `a\nb`"),
            vec![
                (JsLexemeKind::Punctuation, "}"),
                (JsLexemeKind::Template, "`a\nb`"),
            ]
        );
        assert_eq!(
            scan_pairs("} `abc"),
            vec![
                (JsLexemeKind::Punctuation, "}"),
                (JsLexemeKind::Template, "`abc"),
            ]
        );
    }

    /// `lex_js` reads the tokens after a syntax error when the parser recovers from it.
    #[test]
    fn lex_js_reads_the_tokens_after_a_recovered_syntax_error() {
        let text = "const value = ;\nconst other = \"text\";\n";
        let pairs = lex_pairs(text);
        assert_eq!(pairs.last(), Some(&(JsLexemeKind::Punctuation, ";")));
        assert!(pairs.contains(&(JsLexemeKind::String, "\"text\"")));
    }
}
