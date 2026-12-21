//! Contains `report_late_definitions`, which reports `PMT006` for each use of a
//! module-level name in a test file above the definition of the name.
//!
//! A test file reads from top to bottom. The check is separate from the demonstrations
//! section, because it compares the uses and the bindings in the whole file, and not the
//! items in one position.

use std::collections::{HashMap, HashSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_parameter, walk_stmt};
use ruff_python_ast::{Expr, ExprContext, Parameter, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextSize};

use crate::python::summary::is_test_function_name;
use crate::rules::Rule;
use crate::sources::SourceFile;
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// Collects the names that module-level statements bind.
///
/// The collector does not enter the bodies of functions and classes, because the names
/// that they bind are local.
struct BindingCollector<'a> {
    /// The bound names.
    names: Vec<&'a str>,
}

impl<'a> Visitor<'a> for BindingCollector<'a> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::FunctionDef(function) => self.names.push(function.name.as_str()),
            Stmt::ClassDef(class) => self.names.push(class.name.as_str()),
            Stmt::Import(import) => {
                for alias in &import.names {
                    let name = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                    // `import a.b` binds `a`.
                    self.names.push(name.split('.').next().unwrap_or(name));
                }
            }
            Stmt::ImportFrom(import) => {
                for alias in &import.names {
                    self.names
                        .push(alias.asname.as_ref().unwrap_or(&alias.name).as_str());
                }
            }
            _ => walk_stmt(self, statement),
        }
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Name(name) = expression
            && name.ctx == ExprContext::Store
        {
            self.names.push(name.id.as_str());
        }
        walk_expr(self, expression);
    }
}

/// Collects the names that one top-level function or class loads, and the names that it
/// binds itself.
#[derive(Default)]
struct UseCollector<'a> {
    /// The loaded names with the offset of their first load, in source order.
    loads: Vec<(&'a str, TextSize)>,
    /// The parameters and the other names that the function or class binds.
    local_names: HashSet<&'a str>,
}

impl<'a> Visitor<'a> for UseCollector<'a> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::FunctionDef(function) => {
                self.local_names.insert(function.name.as_str());
            }
            Stmt::ClassDef(class) => {
                self.local_names.insert(class.name.as_str());
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                let mut bindings = BindingCollector { names: Vec::new() };
                bindings.visit_stmt(statement);
                self.local_names.extend(bindings.names);
            }
            _ => {}
        }
        walk_stmt(self, statement);
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Name(name) = expression {
            let name_text = name.id.as_str();
            if name.ctx == ExprContext::Load {
                if !self.loads.iter().any(|(loaded, _)| *loaded == name_text) {
                    self.loads.push((name_text, name.range().start()));
                }
            } else {
                self.local_names.insert(name_text);
            }
        }
        walk_expr(self, expression);
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.local_names.insert(parameter.name.as_str());
        walk_parameter(self, parameter);
    }
}

/// Returns whether a decorator is `fixture` or `pytest.fixture`, with or without a call.
fn is_fixture_decorator(expression: &Expr) -> bool {
    let expression = match expression {
        Expr::Call(call) => call.func.as_ref(),
        other => other,
    };
    match expression {
        Expr::Name(name) => name.id.as_str() == "fixture",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "fixture",
        _ => false,
    }
}

/// Returns whether a function is a fixture.
fn is_fixture(function: &StmtFunctionDef) -> bool {
    function
        .decorator_list
        .iter()
        .any(|decorator| is_fixture_decorator(&decorator.expression))
}

/// Returns the tests and fixtures in a top-level statement: the function itself, or the
/// methods of a class.
fn find_fixture_users(statement: &Stmt) -> Vec<&StmtFunctionDef> {
    let is_fixture_user =
        |function: &StmtFunctionDef| is_test_function_name(&function.name) || is_fixture(function);
    match statement {
        Stmt::FunctionDef(function) if is_fixture_user(function) => vec![function],
        Stmt::ClassDef(class) => class
            .body
            .iter()
            .filter_map(|member| match member {
                Stmt::FunctionDef(method) if is_fixture_user(method) => Some(method),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Reports `PMT006` for each module-level name that a top-level function or class in a
/// test file uses above the first binding of the name.
///
/// A use is a name that the function or class loads and does not bind itself, or a
/// parameter of a test or fixture with the name of a module-level fixture. Each name is
/// reported once for each function or class, on the line of its first use.
pub fn report_late_definitions<'a>(
    source: &'a SourceFile,
    file: ViolationFile,
    sink: &mut ViolationSink<'a>,
) {
    let statements = source.statements();
    let mut first_bindings: HashMap<&str, TextSize> = HashMap::new();
    let mut fixtures: HashSet<&str> = HashSet::new();
    for statement in statements {
        let mut bindings = BindingCollector { names: Vec::new() };
        bindings.visit_stmt(statement);
        for name in bindings.names {
            first_bindings
                .entry(name)
                .or_insert(statement.range().start());
        }
        if let Stmt::FunctionDef(function) = statement
            && is_fixture(function)
        {
            fixtures.insert(function.name.as_str());
        }
    }
    let is_defined_later = |name: &str, statement: &Stmt| {
        first_bindings
            .get(name)
            .is_some_and(|binding| *binding > statement.range().start())
    };
    for statement in statements {
        if !matches!(statement, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            continue;
        }
        let mut uses = UseCollector::default();
        walk_stmt(&mut uses, statement);
        let mut reported: Vec<(&str, TextSize)> = uses
            .loads
            .into_iter()
            .filter(|(name, _)| !uses.local_names.contains(name))
            .filter(|(name, _)| is_defined_later(name, statement))
            .collect();
        for function in find_fixture_users(statement) {
            for parameter in function.parameters.iter_non_variadic_params() {
                let name = parameter.parameter.name.as_str();
                if fixtures.contains(name)
                    && is_defined_later(name, statement)
                    && !reported.iter().any(|(other, _)| *other == name)
                {
                    reported.push((name, parameter.range().start()));
                }
            }
        }
        reported.sort_by_key(|(_, offset)| *offset);
        for (name, offset) in reported {
            sink.report(
                Rule::LateTestDefinition,
                file,
                ViolationLocation::Line(source.line_number(offset)),
                Some(name.into()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    //! Shows which names used above their definition are reported in test files.
    use super::report_late_definitions;
    use crate::language::Language;
    use crate::project_testing::{DEMO_FILES, render_markdown_poster};
    use crate::rules::{Rule, RuleLevel, Severity};
    use crate::settings::RuleLevels;
    use crate::sources::SourceFile;
    use crate::violations::{RuleViolation, ViolationFile, ViolationLocation, ViolationSink};

    /// Returns the `PMT006` subjects for `demo.tokens` with `test_file` as its test file.
    fn find_late_names(test_file: &str) -> Vec<String> {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| *path != "tests/test_tokens.py");
        files.push(("tests/test_tokens.py", test_file));
        let (_, violations) = render_markdown_poster(&files, "demo.tokens");
        violations
            .into_iter()
            .filter(|(rule, _)| *rule == Rule::LateTestDefinition)
            .filter_map(|(_, subject)| subject)
            .collect()
    }

    /// A test file name used above its definition is reported under `PMT006`.
    #[test]
    fn names_used_above_their_definition_are_reported() {
        let late_names = find_late_names(
            "\"\"\"Doc.\"\"\"\n\nimport pytest\n\n\ndef test_a(word, number):\n    \"\"\"A.\"\"\"\n    assert helper(word) == LIMIT + number + os.sep\n    assert helper(word)\n\n\nclass TestB:\n    def test_b(self, word):\n        \"\"\"B.\"\"\"\n        assert Shape()\n\n    def other(self, word):\n        pass\n\n\n@pytest.fixture(scope=\"module\")\ndef word():\n    return \"a\"\n\n\n@fixture\ndef number():\n    return 1\n\n\ndef helper(value):\n    return value\n\n\nclass Shape:\n    pass\n\n\nLIMIT = 3\nimport os.path\n",
        );
        assert_eq!(
            late_names,
            ["word", "number", "helper", "LIMIT", "os", "word", "Shape"]
        );
    }

    /// Local names and names defined before their use are not reported under `PMT006`.
    #[test]
    fn local_names_and_earlier_definitions_are_not_reported() {
        let late_names = find_late_names(
            "\"\"\"Doc.\"\"\"\n\nimport pytest\n\n\ndef helper():\n    return 1\n\n\n@decorators[0]\n@pytest.fixture\ndef word(value):\n    return \"a\"\n\n\ndef test_a(value, word):\n    \"\"\"A.\"\"\"\n    import json\n    from os import sep\n\n    def inner():\n        return 1\n\n    class Local:\n        pass\n\n    for value in range(helper()):\n        assert inner() and Local and json and sep and value and word\n\n\ndef value():\n    return 2\n\n\nvalue = 3\n",
        );
        assert_eq!(late_names, Vec::<String>::new());
    }

    /// A test that uses a helper above its definition causes one violation on the line of the use.
    #[test]
    fn a_helper_used_above_its_definition_is_reported_on_the_line_of_the_use() {
        let source = SourceFile::parse(
            Language::Python,
            "tests/test_tokens.py".to_owned(),
            "\"\"\"Doc.\"\"\"\n\n\ndef test_a():\n    \"\"\"A.\"\"\"\n    assert helper()\n\n\ndef helper():\n    return 1\n"
                .to_owned(),
        );
        let levels = RuleLevels([RuleLevel::Reported(Severity::Warning); Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        let file = ViolationFile::TestFile { test_file: 0 };
        report_late_definitions(&source, file, &mut sink);
        assert_eq!(
            sink.violations,
            [RuleViolation {
                rule: Rule::LateTestDefinition,
                severity: Severity::Warning,
                file,
                location: ViolationLocation::Line(6),
                subject: Some("helper".into()),
            }]
        );
    }
}
