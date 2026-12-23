//! Contains `read_all_items`, which reads `__all__` from the syntax tree,
//! `collect_definitions`, which finds the module-level definitions, and
//! `create_python_interface_section`, which applies the interface rules to a module.
//!
//! The interface rules depend on the definitions in the module and on the names that its
//! imports bind, so this module also finds the names that the declarations in the
//! interface use. The import graph uses these names to remove dependencies in cycles.

use std::collections::HashSet;

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, Stmt, StmtClassDef, StmtFunctionDef, StringLiteral};
use ruff_python_parser::parse_string_annotation;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::docstrings::{Docstring, read_body_docstring, read_docstring, string_statement};
use crate::index::{ModuleId, NameTarget, ProjectIndex};
use crate::poster_model::{
    CoverageState, Definition, DefinitionKind, EntryOrigin, InterfaceEntry, InterfaceSection,
    Signature, SignatureParameter, find_extern_item, find_external_import,
};
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::summaries::{AllItem, AllItems};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Returns the string literals in a list or tuple, or `None` if the value is not such a literal.
fn read_string_list(source: &SourceFile, value: &Expr) -> Option<Vec<AllItem>> {
    let elements = match value {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return None,
    };
    elements
        .iter()
        .map(|element| match element {
            Expr::StringLiteral(string) => Some(AllItem {
                name: string.value.to_str().to_owned(),
                line: source.line_number(string.range().start()),
            }),
            _ => None,
        })
        .collect()
}

/// Returns whether an expression is the name `__all__`.
fn is_all_target(target: &Expr) -> bool {
    matches!(target, Expr::Name(name) if name.id.as_str() == "__all__")
}

/// Reads `__all__` from the module-level statements.
///
/// An assignment or annotated assignment sets the names, and `+=` with a literal adds
/// names. Any other value, and any other statement that changes `__all__` at module
/// level, makes the result `AllItems::NotLiteral`.
pub fn read_all_items(source: &SourceFile) -> AllItems {
    let mut result = AllItems::Undeclared;
    for statement in source.statements() {
        let (value, extends) = match statement {
            Stmt::Assign(assign) if assign.targets.iter().any(is_all_target) => {
                (Some(assign.value.as_ref()), false)
            }
            Stmt::AnnAssign(assign) if is_all_target(&assign.target) => {
                (assign.value.as_deref(), false)
            }
            Stmt::AugAssign(assign) if is_all_target(&assign.target) => {
                (Some(assign.value.as_ref()), true)
            }
            Stmt::Expr(expression) if is_all_method_call(&expression.value) => (None, true),
            _ => continue,
        };
        let line = source.line_number(statement.range().start());
        let names = value.and_then(|value| read_string_list(source, value));
        result = match (result, names, extends) {
            (AllItems::NotLiteral { line }, _, true) => AllItems::NotLiteral { line },
            (AllItems::Declared(mut existing), Some(names), true) => {
                existing.extend(names);
                AllItems::Declared(existing)
            }
            (_, Some(names), false) => AllItems::Declared(names),
            _ => AllItems::NotLiteral { line },
        };
    }
    result
}

/// Returns whether an expression is a method call on `__all__`, such as `__all__.extend(...)`.
fn is_all_method_call(expression: &Expr) -> bool {
    let Expr::Call(call) = expression else {
        return false;
    };
    matches!(call.func.as_ref(), Expr::Attribute(attribute) if is_all_target(&attribute.value))
}

/// A statement that defines a name at module level.
#[derive(Clone, Copy)]
pub enum DefinitionStatement<'a> {
    /// A class definition.
    Class(&'a StmtClassDef),
    /// A function definition.
    Function(&'a StmtFunctionDef),
    /// An assignment, annotated assignment or type alias.
    Attribute {
        /// The assignment statement.
        statement: &'a Stmt,
        /// The string statement on the line below the assignment, if one follows it.
        docstring: Option<&'a StringLiteral>,
    },
}

/// A name that the module defines, with the statement that defines it.
#[derive(Clone, Copy)]
pub struct DefinitionNode<'a> {
    /// The defined item.
    pub name: &'a str,
    /// The statement that defines the name.
    pub statement: DefinitionStatement<'a>,
}

impl<'a> DefinitionNode<'a> {
    /// Returns the docstring for the definition.
    pub fn docstring(&self, source: &'a SourceFile) -> Option<Docstring<'a>> {
        match self.statement {
            DefinitionStatement::Class(class) => read_body_docstring(source, &class.body),
            DefinitionStatement::Function(function) => read_body_docstring(source, &function.body),
            DefinitionStatement::Attribute { docstring, .. } => read_docstring(source, docstring?),
        }
    }

    /// Returns the range of the statement that defines the name.
    pub fn range(&self) -> ruff_text_size::TextRange {
        match self.statement {
            DefinitionStatement::Class(class) => class.range(),
            DefinitionStatement::Function(function) => function.range(),
            DefinitionStatement::Attribute { statement, .. } => statement.range(),
        }
    }

    /// Returns the offset where the defined item starts, after the decorators.
    pub fn name_start(&self) -> TextSize {
        match self.statement {
            DefinitionStatement::Class(class) => class.name.range().start(),
            DefinitionStatement::Function(function) => function.name.range().start(),
            DefinitionStatement::Attribute { statement, .. } => statement.range().start(),
        }
    }

    /// Returns the range from the first decorator, or from the statement if it has none.
    pub fn full_range(&self) -> ruff_text_size::TextRange {
        let decorators = match self.statement {
            DefinitionStatement::Class(class) => &class.decorator_list,
            DefinitionStatement::Function(function) => &function.decorator_list,
            DefinitionStatement::Attribute { .. } => return self.range(),
        };
        let range = self.range();
        decorators
            .first()
            .map_or(range, |decorator| range.cover(decorator.range()))
    }
}

/// Returns the names that the module-level statements define, in source order.
///
/// For a name with several definitions, the result contains the first one. The other
/// rules are those of `collect_all_definitions`.
pub fn collect_definitions(statements: &[Stmt]) -> Vec<DefinitionNode<'_>> {
    let mut definitions = collect_all_definitions(statements);
    let mut seen = HashSet::new();
    definitions.retain(|definition: &DefinitionNode<'_>| seen.insert(definition.name));
    definitions
}

/// Returns all definitions in the module-level statements, in source order.
///
/// The search includes the bodies of `if`, `try` and `with` statements at module level.
/// An `@overload` definition does not count when a function definition without
/// `@overload` has the same name, because that definition contains the implementation
/// and its docstring.
fn collect_all_definitions(statements: &[Stmt]) -> Vec<DefinitionNode<'_>> {
    let mut definitions = Vec::new();
    collect_body_definitions(statements, &mut definitions);
    let implemented: HashSet<&str> = definitions
        .iter()
        .filter(|definition| matches!(definition.statement, DefinitionStatement::Function(function) if !is_overload(function)))
        .map(|definition| definition.name)
        .collect();
    definitions.retain(|definition| {
        !matches!(definition.statement, DefinitionStatement::Function(function) if is_overload(function))
            || !implemented.contains(definition.name)
    });
    definitions
}

/// Returns whether a function has the decorator `overload` or `typing.overload`.
fn is_overload(function: &StmtFunctionDef) -> bool {
    function
        .decorator_list
        .iter()
        .any(|decorator| match &decorator.expression {
            Expr::Name(name) => name.id.as_str() == "overload",
            Expr::Attribute(attribute) => attribute.attr.as_str() == "overload",
            _ => false,
        })
}

/// Returns the `@overload` definitions for a function name, in source order.
fn collect_overloads<'a>(statements: &'a [Stmt], name: &str) -> Vec<&'a StmtFunctionDef> {
    let mut definitions = Vec::new();
    collect_body_definitions(statements, &mut definitions);
    definitions
        .into_iter()
        .filter_map(|definition| match definition.statement {
            DefinitionStatement::Function(function)
                if definition.name == name && is_overload(function) =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect()
}

/// Adds the definitions in one body to `definitions`.
fn collect_body_definitions<'a>(body: &'a [Stmt], definitions: &mut Vec<DefinitionNode<'a>>) {
    for (index, statement) in body.iter().enumerate() {
        let docstring = || body.get(index + 1).and_then(string_statement);
        match statement {
            Stmt::ClassDef(class) => definitions.push(DefinitionNode {
                name: class.name.as_str(),
                statement: DefinitionStatement::Class(class),
            }),
            Stmt::FunctionDef(function) => definitions.push(DefinitionNode {
                name: function.name.as_str(),
                statement: DefinitionStatement::Function(function),
            }),
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    let mut names = Vec::new();
                    collect_target_names(target, &mut names);
                    for name in names {
                        definitions.push(DefinitionNode {
                            name,
                            statement: DefinitionStatement::Attribute {
                                statement,
                                docstring: docstring(),
                            },
                        });
                    }
                }
            }
            Stmt::AnnAssign(assign) => {
                if let Expr::Name(name) = assign.target.as_ref() {
                    definitions.push(DefinitionNode {
                        name: name.id.as_str(),
                        statement: DefinitionStatement::Attribute {
                            statement,
                            docstring: docstring(),
                        },
                    });
                }
            }
            Stmt::TypeAlias(alias) => {
                if let Expr::Name(name) = alias.name.as_ref() {
                    definitions.push(DefinitionNode {
                        name: name.id.as_str(),
                        statement: DefinitionStatement::Attribute {
                            statement,
                            docstring: docstring(),
                        },
                    });
                }
            }
            Stmt::If(if_statement) => {
                collect_body_definitions(&if_statement.body, definitions);
                for clause in &if_statement.elif_else_clauses {
                    collect_body_definitions(&clause.body, definitions);
                }
            }
            Stmt::Try(try_statement) => {
                collect_body_definitions(&try_statement.body, definitions);
                for handler in &try_statement.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                    collect_body_definitions(&handler.body, definitions);
                }
                collect_body_definitions(&try_statement.orelse, definitions);
                collect_body_definitions(&try_statement.finalbody, definitions);
            }
            Stmt::With(with_statement) => {
                collect_body_definitions(&with_statement.body, definitions)
            }
            _ => {}
        }
    }
}

/// Adds the names in an assignment target, including the names in a tuple or list target.
fn collect_target_names<'a>(target: &'a Expr, names: &mut Vec<&'a str>) {
    match target {
        Expr::Name(name) if name.id.as_str() != "__all__" => names.push(name.id.as_str()),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .for_each(|element| collect_target_names(element, names)),
        Expr::List(list) => list
            .elts
            .iter()
            .for_each(|element| collect_target_names(element, names)),
        Expr::Starred(starred) => collect_target_names(&starred.value, names),
        _ => {}
    }
}

/// A visitor that collects the names in expressions, including string annotations.
struct NameCollector<'s> {
    /// The source text, which `parse_string_annotation` needs.
    source: &'s str,
    /// The collected names.
    names: &'s mut HashSet<String>,
    /// Whether the visitor is inside an annotation, where a string is an annotation.
    in_annotation: bool,
}

impl<'a> Visitor<'a> for NameCollector<'_> {
    fn visit_annotation(&mut self, expression: &'a Expr) {
        let outer = std::mem::replace(&mut self.in_annotation, true);
        self.visit_expr(expression);
        self.in_annotation = outer;
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        match expression {
            Expr::Name(name) => {
                self.names.insert(name.id.to_string());
            }
            Expr::StringLiteral(string) if self.in_annotation => {
                for literal in string.value.as_slice() {
                    if let Ok(parsed) = parse_string_annotation(self.source, literal) {
                        let mut nested = NameCollector {
                            source: self.source,
                            names: self.names,
                            in_annotation: true,
                        };
                        nested.visit_expr(parsed.expr());
                    }
                }
            }
            _ => walk_expr(self, expression),
        }
    }
}

/// Adds the names in an expression to `names`.
fn collect_expression_names(
    source: &str,
    expression: &Expr,
    in_annotation: bool,
    names: &mut HashSet<String>,
) {
    let mut collector = NameCollector {
        source,
        names,
        in_annotation,
    };
    collector.visit_expr(expression);
}

/// Adds the names in the decorators, parameters and return annotation of a function.
fn collect_function_declaration_names(
    source: &str,
    function: &StmtFunctionDef,
    names: &mut HashSet<String>,
) {
    let mut collector = NameCollector {
        source,
        names,
        in_annotation: false,
    };
    for decorator in &function.decorator_list {
        collector.visit_expr(&decorator.expression);
    }
    collector.visit_parameters(&function.parameters);
    if let Some(returns) = &function.returns {
        collector.visit_annotation(returns);
    }
    if let Some(type_params) = &function.type_params {
        collector.visit_type_params(type_params);
    }
}

/// Returns whether a member name is public: it has no leading underscore, or it is a
/// name with two leading and two trailing underscores.
fn is_public_member(name: &str) -> bool {
    !name.starts_with('_') || (name.starts_with("__") && name.ends_with("__"))
}

/// Returns the names that the declarations for the items in `__all__` use.
///
/// A declaration contains the annotations, base classes, decorators and default values
/// for the name and for its public members. Strings in annotations count as well.
pub fn collect_declaration_names(
    source: &SourceFile,
    definitions: &[DefinitionNode<'_>],
    all_items: &AllItems,
) -> HashSet<String> {
    let mut names = HashSet::new();
    let text = source.text.as_str();
    for definition in definitions
        .iter()
        .filter(|definition| all_items.contains(definition.name))
    {
        match definition.statement {
            DefinitionStatement::Function(function) => {
                collect_function_declaration_names(text, function, &mut names);
            }
            DefinitionStatement::Class(class) => {
                let mut collector = NameCollector {
                    source: text,
                    names: &mut names,
                    in_annotation: false,
                };
                for decorator in &class.decorator_list {
                    collector.visit_expr(&decorator.expression);
                }
                if let Some(arguments) = &class.arguments {
                    collector.visit_arguments(arguments);
                }
                if let Some(type_params) = &class.type_params {
                    collector.visit_type_params(type_params);
                }
                for member in collect_definitions(&class.body) {
                    if !is_public_member(member.name) {
                        continue;
                    }
                    collect_member_names(text, member, &mut names);
                }
            }
            DefinitionStatement::Attribute { statement, .. } => {
                collect_attribute_names(text, statement, &mut names);
            }
        }
    }
    names
}

/// Adds the names in the declaration for a class member.
fn collect_member_names(source: &str, member: DefinitionNode<'_>, names: &mut HashSet<String>) {
    match member.statement {
        DefinitionStatement::Function(function) => {
            collect_function_declaration_names(source, function, names)
        }
        DefinitionStatement::Class(class) => {
            if let Some(arguments) = &class.arguments {
                for base in arguments.args.iter() {
                    collect_expression_names(source, base, false, names);
                }
            }
        }
        DefinitionStatement::Attribute { statement, .. } => {
            collect_attribute_names(source, statement, names)
        }
    }
}

/// Adds the names in the annotation and the value of an attribute.
fn collect_attribute_names(source: &str, statement: &Stmt, names: &mut HashSet<String>) {
    match statement {
        Stmt::Assign(assign) => collect_expression_names(source, &assign.value, false, names),
        Stmt::AnnAssign(assign) => {
            collect_expression_names(source, &assign.annotation, true, names);
            if let Some(value) = &assign.value {
                collect_expression_names(source, value, false, names);
            }
        }
        _ => {
            let alias = statement
                .as_type_alias_stmt()
                .expect("An attribute statement is an assignment or a `type` statement.");
            collect_expression_names(source, &alias.value, true, names);
        }
    }
}

/// Returns the source text inside the brackets or parentheses of a node.
fn slice_inside<'a>(source: &'a SourceFile, node: &impl Ranged) -> &'a str {
    let text = source.node_text(node);
    text.get(1..text.len().saturating_sub(1))
        .unwrap_or_default()
        .trim()
}

/// Creates the signature for a function from its source text.
pub fn create_signature<'a>(
    source: &'a SourceFile,
    function: &'a StmtFunctionDef,
) -> Signature<'a> {
    let parameters = &function.parameters;
    let mut parts = Vec::new();
    for parameter in &parameters.posonlyargs {
        parts.push(SignatureParameter::Parameter(source.node_text(parameter)));
    }
    if !parameters.posonlyargs.is_empty() {
        parts.push(SignatureParameter::PositionalOnlyMarker);
    }
    for parameter in &parameters.args {
        parts.push(SignatureParameter::Parameter(source.node_text(parameter)));
    }
    match &parameters.vararg {
        Some(parameter) => parts.push(SignatureParameter::VariadicPositional(
            source.node_text(parameter.as_ref()),
        )),
        None if !parameters.kwonlyargs.is_empty() => {
            parts.push(SignatureParameter::KeywordOnlyMarker)
        }
        None => {}
    }
    for parameter in &parameters.kwonlyargs {
        parts.push(SignatureParameter::Parameter(source.node_text(parameter)));
    }
    if let Some(parameter) = &parameters.kwarg {
        parts.push(SignatureParameter::VariadicKeyword(
            source.node_text(parameter.as_ref()),
        ));
    }
    Signature {
        is_async: function.is_async,
        name: function.name.as_str(),
        type_parameters: function
            .type_params
            .as_deref()
            .map(|parameters| source.node_text(parameters)),
        parameters: parts,
        return_annotation: function
            .returns
            .as_deref()
            .map(|returns| source.node_text(returns)),
    }
}

/// Creates the entry content for a definition, without the demonstrations and the coverage.
fn create_definition<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    node: &DefinitionNode<'a>,
) -> Definition<'a> {
    let (kind, line) = match node.statement {
        DefinitionStatement::Class(class) => (
            DefinitionKind::Class {
                name: class.name.as_str(),
                type_parameters: class
                    .type_params
                    .as_deref()
                    .map(|parameters| source.node_text(parameters)),
                bases: class
                    .arguments
                    .as_deref()
                    .map(|arguments| slice_inside(source, arguments))
                    .filter(|bases| !bases.is_empty()),
            },
            source.line_number(class.name.range().start()),
        ),
        DefinitionStatement::Function(function) => {
            let overloads = if is_overload(function) {
                Vec::new()
            } else {
                collect_overloads(source.statements(), node.name)
                    .into_iter()
                    .map(|overload| create_signature(source, overload))
                    .collect()
            };
            (
                DefinitionKind::Function {
                    signature: create_signature(source, function),
                    overloads,
                },
                source.line_number(function.name.range().start()),
            )
        }
        DefinitionStatement::Attribute { statement, .. } => {
            let kind = match statement {
                Stmt::AnnAssign(assign) => DefinitionKind::Attribute {
                    annotation: Some(source.node_text(assign.annotation.as_ref())),
                },
                Stmt::TypeAlias(alias) => DefinitionKind::TypeAlias {
                    type_parameters: alias
                        .type_params
                        .as_deref()
                        .map(|parameters| source.node_text(parameters)),
                    value: source.node_text(alias.value.as_ref()),
                },
                _ => DefinitionKind::Attribute { annotation: None },
            };
            (kind, source.line_number(statement.range().start()))
        }
    };
    Definition {
        kind,
        line,
        docstring: node.docstring(source),
        reexporting_packages: index.find_reexporting_packages(module, node.name),
        demonstrations: Vec::new(),
        coverage: CoverageState::NotMeasured,
        full_range: node.full_range(),
    }
}

/// Returns the Cython declaration of `name` in `source`, if the file has one.
fn cython_definition<'a>(
    source: &'a SourceFile,
    name: &str,
) -> Option<&'a crate::cython::CythonDefinition> {
    source
        .cython
        .as_ref()?
        .definitions
        .iter()
        .find(|definition| definition.name == name)
}

/// Creates the definition for a Cython `cdef` or `cpdef` declaration, shown as source text.
fn create_cython_definition<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    definition: &'a crate::cython::CythonDefinition,
) -> Definition<'a> {
    Definition {
        kind: DefinitionKind::Source {
            label: definition.keyword,
            text: &source.text[definition.start as usize..definition.end as usize],
        },
        line: definition.line,
        docstring: None,
        reexporting_packages: index.find_reexporting_packages(module, &definition.name),
        demonstrations: Vec::new(),
        coverage: CoverageState::NotMeasured,
        full_range: TextRange::new(
            TextSize::new(definition.start),
            TextSize::new(definition.end),
        ),
    }
}

/// Creates the public interface section for a module and reports `PMI001` to `PMI003` and
/// `PMD002`.
///
/// The entries for defined items have no demonstrations and no coverage yet, because
/// these depend on the demonstrations section.
pub fn create_python_interface_section<'a>(
    index: &'a ProjectIndex,
    module: ModuleId,
    source: &'a SourceFile,
    sink: &mut ViolationSink<'a>,
) -> InterfaceSection<'a> {
    let file = ViolationFile::SourceModule { module };
    let summary = &index.module(module).summary;
    let names = match &summary.all_items {
        AllItems::Undeclared => {
            sink.report(Rule::MissingAll, file, ViolationLocation::File, None);
            return InterfaceSection::Undeclared;
        }
        AllItems::NotLiteral { line } => {
            sink.report(
                Rule::NonLiteralAll,
                file,
                ViolationLocation::Line(*line),
                None,
            );
            return InterfaceSection::NotLiteral { line: *line };
        }
        AllItems::Declared(names) => names,
    };
    let mut definitions = collect_definitions(source.statements());
    definitions.retain(|definition| {
        !source.is_in_cython_extern(definition.name_start())
            && !source.is_in_cython_declaration(definition.name_start())
    });
    let mut all_definitions = collect_all_definitions(source.statements());
    all_definitions.retain(|definition| {
        !source.is_in_cython_extern(definition.name_start())
            && !source.is_in_cython_declaration(definition.name_start())
    });
    let entries = names
        .iter()
        .map(|entry| {
            let name = entry.name.as_str();
            let origin = match definitions
                .iter()
                .find(|definition| definition.name == name)
            {
                Some(node) => {
                    // `PMD002` checks the last definition, because it is the value
                    // that the name has after an import.
                    let last_node = all_definitions
                        .iter()
                        .rfind(|definition| definition.name == name)
                        .unwrap_or(node);
                    if last_node.docstring(source).is_none() {
                        sink.report(
                            Rule::MissingItemDocs,
                            file,
                            ViolationLocation::Line(source.line_number(last_node.name_start())),
                            Some(name.into()),
                        );
                    }
                    let definition = create_definition(index, module, source, node);
                    EntryOrigin::Definition(definition)
                }
                None => {
                    if let Some(definition) = cython_definition(source, name) {
                        if definition.docstring.is_none() {
                            sink.report(
                                Rule::MissingItemDocs,
                                file,
                                ViolationLocation::Line(definition.line),
                                Some(name.into()),
                            );
                        }
                        EntryOrigin::Definition(create_cython_definition(
                            index, module, source, definition,
                        ))
                    } else {
                        match index.resolve_attribute(module, name, 0) {
                            NameTarget::Definition {
                                module: defining_module,
                                name: definition_name,
                            } if defining_module != module => EntryOrigin::Reexport {
                                module: defining_module,
                                definition_name,
                            },
                            NameTarget::Module(submodule) => {
                                EntryOrigin::ModuleReexport { module: submodule }
                            }
                            _ => find_external_import(&summary.imports, name)
                                .or_else(|| find_extern_item(&summary.extern_items, name))
                                .unwrap_or(EntryOrigin::Unresolved),
                        }
                    }
                }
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

#[cfg(test)]
mod tests {
    //! Shows how the interface of a module is read and reported.
    use super::{
        DefinitionNode, DefinitionStatement, collect_declaration_names, collect_definitions,
        create_python_interface_section, create_signature, read_all_items,
    };
    use crate::language::Language;
    use crate::poster_model::{InterfaceSection, Signature, SignatureParameter};
    use crate::project_testing::{DEMO_FILES, load_memory_project, render_markdown_poster};
    use crate::rules::{Rule, RuleLevel, Severity};
    use crate::settings::RuleLevels;
    use crate::sources::SourceFile;
    use crate::summaries::AllItem;
    use crate::summaries::AllItems;
    use crate::violations::ViolationSink;

    /// Returns `__all__` for the module source `text`.
    fn read_all(text: &str) -> AllItems {
        read_all_items(&SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            text.to_owned(),
        ))
    }

    /// The `__all__` value is read only when it is a literal list or tuple of strings.
    #[test]
    fn all_is_a_literal_list_or_tuple_of_strings() {
        assert_eq!(
            read_all("__all__ = (\"a\",)\n"),
            AllItems::Declared(vec![AllItem {
                name: "a".to_owned(),
                line: 1
            }])
        );
        assert_eq!(
            read_all("__all__ = [\"a\", 1]\n"),
            AllItems::NotLiteral { line: 1 }
        );
        // An extension does not make a value that is not a literal into a literal.
        assert_eq!(
            read_all("__all__ = names()\n__all__ += [\"b\"]\n"),
            AllItems::NotLiteral { line: 1 }
        );
        assert_eq!(
            read_all("__all__ = [\"a\"]\nprint(1)\n__all__.extend([\"b\"])\n"),
            AllItems::NotLiteral { line: 3 }
        );
    }

    /// Declaration names include the bases of public classes and the values of public type aliases.
    #[test]
    fn declarations_include_public_members() {
        let text = "__all__ = [\"Outer\", \"Alias\"]\n\nclass Outer(Base):\n    class Inner:\n        pass\n\n    class Other(Mixin):\n        pass\n\n    type Member = Thing\n\n\ntype Alias = Value\n";
        let source = SourceFile::parse(Language::Python, "a.py".to_owned(), text.to_owned());
        let definitions = collect_definitions(source.statements());
        let all_items = read_all_items(&source);
        let mut names: Vec<String> = collect_declaration_names(&source, &definitions, &all_items)
            .into_iter()
            .collect();
        names.sort();
        assert_eq!(names, ["Base", "Mixin", "Thing", "Value"]);
    }

    /// A function with only `overload` stubs shows its last overload in the poster.
    #[test]
    fn a_function_with_only_overloads_shows_its_last_overload() {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| *path != "src/demo/tokens.py");
        files.push((
            "src/demo/tokens.py",
            "\"\"\"Splits text.\"\"\"\n\nfrom typing import overload\n\n__all__ = [\"tokenize\"]\n\n\n@overload\ndef tokenize(text: str) -> list[str]: ...\n",
        ));
        let (markdown, _) = render_markdown_poster(&files, "demo.tokens");
        assert!(
            markdown.contains("```python\ndef tokenize(text: str) -> list[str]\n```"),
            "{markdown}"
        );
    }

    /// Returns the `PMD002` subjects for `demo.tokens` with the module source `text`.
    fn find_missing_docstrings(text: &str) -> Vec<String> {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| *path != "src/demo/tokens.py");
        files.push(("src/demo/tokens.py", text));
        let (_, violations) = render_markdown_poster(&files, "demo.tokens");
        violations
            .into_iter()
            .filter(|(rule, _)| *rule == Rule::MissingItemDocs)
            .filter_map(|(_, subject)| subject)
            .collect()
    }

    /// Entries without a docstring are reported under `PMD002`, and a string after an assignment counts as one.
    #[test]
    fn entries_without_a_docstring_are_reported() {
        let missing = find_missing_docstrings(
            "\"\"\"Doc.\"\"\"\n\nfrom typing import overload\n\nfrom demo.parse import parse\n\n__all__ = [\"tokenize\", \"Kind\", \"LIMIT\", \"WIDTH\", \"parse\", \"Fallback\"]\n\n\n@overload\ndef tokenize(text: str) -> list[str]: ...\n\n\ndef tokenize(text):\n    \"\"\"Doc.\"\"\"\n\n\nclass Kind:\n    pass\n\n\nLIMIT = 1\n\"\"\"The limit.\"\"\"\n\nWIDTH = 2\n\n\nclass Fallback:\n    \"\"\"Doc.\"\"\"\n\n\nFallback = None\n",
        );
        assert_eq!(missing, ["Kind", "WIDTH", "Fallback"]);
    }

    /// A name that only a `.pxd` companion declares is a Cython definition, and without a
    /// docstring there it is reported under `PMD002`.
    #[test]
    fn a_cython_definition_without_a_docstring_is_reported() {
        let files = [
            ("pyproject.toml", "[project]\nname = \"cydemo\"\n"),
            (
                "src/cydemo/__init__.py",
                "\"\"\"Demo.\"\"\"\n__all__ = []\n",
            ),
            (
                "src/cydemo/_native.pyx",
                "\"\"\"Native module.\"\"\"\n\n__all__ = [\"run\"]\n\ncdef int run\n",
            ),
            (
                "tests/test_native.py",
                "\"\"\"Docs.\"\"\"\n\n\ndef test_run():\n    \"\"\"Runs.\"\"\"\n    pass\n",
            ),
        ];
        let (_, violations) = render_markdown_poster(&files, "cydemo._native");
        assert!(
            violations.contains(&(Rule::MissingItemDocs, Some("run".to_owned()))),
            "{violations:?}"
        );
    }

    /// A function, a class and a documented assignment are definition nodes with their own statements.
    #[test]
    fn definition_nodes_hold_the_statement_of_each_kind() {
        let source = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "def scale(value):\n    \"\"\"Scales.\"\"\"\n\n\nclass Box:\n    \"\"\"Holds.\"\"\"\n\n\nLIMIT = 3\n\"\"\"The limit.\"\"\"\n"
                .to_owned(),
        );
        let definitions: Vec<DefinitionNode<'_>> = collect_definitions(source.statements());
        let names: Vec<&str> = definitions.iter().map(|node| node.name).collect();
        assert_eq!(names, ["scale", "Box", "LIMIT"]);
        assert!(matches!(
            definitions[0].statement,
            DefinitionStatement::Function(_)
        ));
        assert!(matches!(
            definitions[1].statement,
            DefinitionStatement::Class(_)
        ));
        assert!(matches!(
            definitions[2].statement,
            DefinitionStatement::Attribute {
                docstring: Some(_),
                ..
            }
        ));
        let docstrings: Vec<String> = definitions
            .iter()
            .map(|node| node.docstring(&source).unwrap().text.to_owned())
            .collect();
        assert_eq!(docstrings, ["Scales.", "Holds.", "The limit."]);
    }

    /// The signature of a function lists the markers for positional-only and keyword-only parameters.
    #[test]
    fn a_signature_lists_the_markers_and_the_variadic_parameters() {
        let source = SourceFile::parse(
            Language::Python,
            "a.py".to_owned(),
            "async def scale[T](value: T, /, other, *items, factor: float = 2.0, **options) -> T:\n    return value\n"
                .to_owned(),
        );
        let function = source
            .statements()
            .iter()
            .find_map(|statement| statement.as_function_def_stmt())
            .unwrap();
        assert_eq!(
            create_signature(&source, function),
            Signature {
                is_async: true,
                name: "scale",
                type_parameters: Some("[T]"),
                parameters: vec![
                    SignatureParameter::Parameter("value: T"),
                    SignatureParameter::PositionalOnlyMarker,
                    SignatureParameter::Parameter("other"),
                    SignatureParameter::VariadicPositional("*items"),
                    SignatureParameter::Parameter("factor: float = 2.0"),
                    SignatureParameter::VariadicKeyword("**options"),
                ],
                return_annotation: Some("T"),
            }
        );
    }

    /// A module with `__all__` has an entry for each item in it, and a missing item violates `PMI003`.
    #[test]
    fn the_interface_section_has_an_entry_for_each_name_in_all() {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| *path != "src/demo/tokens.py");
        files.push((
            "src/demo/tokens.py",
            "\"\"\"Splits text.\"\"\"\n\n__all__ = [\"tokenize\", \"missing\"]\n\n\ndef tokenize(text):\n    \"\"\"Splits.\"\"\"\n",
        ));
        let project = load_memory_project(&files);
        let module = project.index.find_module("demo.tokens").unwrap();
        let source = project.module_source(module).unwrap();
        let levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_python_interface_section(&project.index, module, source, &mut sink);
        assert!(matches!(
            &section,
            InterfaceSection::Declared(entries)
                if entries.iter().map(|entry| entry.name).collect::<Vec<_>>()
                    == ["tokenize", "missing"]
        ));
        let reported: Vec<_> = sink
            .violations
            .iter()
            .map(|violation| (violation.rule, violation.subject.as_deref()))
            .collect();
        assert_eq!(reported, [(Rule::UnresolvedInterfaceItem, Some("missing"))]);
    }

    /// Items in a `cdef extern` block count as re-exported items: they resolve in
    /// `__all__`, need no test module or docstring, and can be cimported by other modules.
    #[test]
    fn extern_items_count_as_re_exported_items() {
        let files = [
            ("pyproject.toml", "[project]\nname = \"cydemo\"\n"),
            (
                "src/cydemo/__init__.py",
                "\"\"\"Demo.\"\"\"\n\n__all__ = []\n",
            ),
            (
                "src/cydemo/_clock.pxd",
                concat!(
                    "\"\"\"The C declarations of `clock.h`.\"\"\"\n\n",
                    "__all__ = [\"read_clock\", \"CLOCK_RATE\", \"ExtClock\", \"inline_tick\"]\n\n\n",
                    "cdef extern from \"clock.h\" nogil:\n",
                    "    double read_clock()\n\n",
                    "    enum:\n",
                    "        CLOCK_RATE = 100\n\n",
                    "    cdef class ExtClock:\n",
                    "        pass\n\n",
                    "cdef extern from *:\n",
                    "    int inline_tick()\n",
                ),
            ),
            (
                "src/cydemo/reexport.pxd",
                "\"\"\"Re-exports `read_clock`.\"\"\"\n\nfrom cydemo._clock cimport read_clock\n\n__all__ = [\"read_clock\"]\n",
            ),
        ];
        let (clock_markdown, clock_violations) = render_markdown_poster(&files, "cydemo._clock");
        assert_eq!(clock_violations, []);
        assert!(
            clock_markdown.contains("### `read_clock` {#read_clock}\n\nHeader: `clock.h`\n"),
            "{clock_markdown}"
        );
        assert!(
            clock_markdown.contains("### `inline_tick` {#inline_tick}\n"),
            "{clock_markdown}"
        );
        let (reexport_markdown, reexport_violations) =
            render_markdown_poster(&files, "cydemo.reexport");
        assert_eq!(reexport_violations, []);
        assert!(
            reexport_markdown.contains("Import path: `cydemo._clock.read_clock`"),
            "{reexport_markdown}"
        );
    }
}
