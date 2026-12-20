//! Contains `scan_cython`, which reads the Cython-specific declarations of a `.pyx` or
//! `.pxd` file: `cimport` statements and `cdef`/`cpdef` declarations.
//!
//! The Python parser recovers from the Cython syntax, but it does not represent `cdef`
//! or `cimport`, so this module scans the top-level lines of the file. Only lines that
//! start at the first column count, so the declarations inside a function or class
//! body are not read.

use crate::summaries::DefinitionKindName;

/// A `cimport` statement in a Cython file, with the line on which it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CythonImport {
    /// The cimported module, as a dotted path.
    pub module: String,
    /// The name that the module is bound to, for `cimport a.b as c`. Without an alias,
    /// the module is bound to its first part.
    pub alias: Option<String>,
    /// The cimported names with their bound names, as `(name, bound_name)` pairs, for a
    /// `from` cimport. An empty list means that the whole module is cimported.
    pub names: Vec<(String, String)>,
    /// The line, counted from 1.
    pub line: u32,
}

/// A top-level `cdef` or `cpdef` declaration in a Cython file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CythonDefinition {
    /// The declared name.
    pub name: String,
    /// The kind of the declaration.
    pub kind: DefinitionKindName,
    /// The keyword that introduces the declaration: `cdef` or `cpdef`.
    pub keyword: &'static str,
    /// Whether the declaration is part of the public API: a `cpdef` item, a `cdef class`
    /// or a `cdef public` attribute.
    pub public: bool,
    /// The line, counted from 1.
    pub line: u32,
    /// The byte offset at which the declaration line starts.
    pub start: u32,
    /// The byte offset at which the declaration line ends.
    pub end: u32,
    /// The first paragraph of the docstring, with collapsed whitespace.
    pub docstring: Option<String>,
}

/// The Cython-specific declarations of a `.pyx` or `.pxd` file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CythonFile {
    /// The `cimport` statements, in source order.
    pub imports: Vec<CythonImport>,
    /// The top-level `cdef` and `cpdef` declarations, in source order.
    pub definitions: Vec<CythonDefinition>,
}

/// Returns whether `path` has the extension of a Cython source file.
pub fn is_cython_path(path: &str) -> bool {
    matches!(
        std::path::Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str()),
        Some("pyx" | "pxd")
    )
}

/// Returns the Cython declarations in `text`, scanning only the top-level lines.
pub fn scan_cython(text: &str) -> CythonFile {
    let mut file = CythonFile::default();
    let mut lines: Vec<(&str, u32)> = Vec::new();
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        lines.push((raw_line.trim_end_matches(['\n', '\r']), offset));
        offset += raw_line.len() as u32;
    }
    let mut index = 0;
    // The closing quotes of the triple-quoted string that is open at the current line.
    let mut open_string: Option<&'static str> = None;
    while index < lines.len() {
        let (line, start) = lines[index];
        let end = start + line.len() as u32;
        let line_number = (index + 1) as u32;
        let inside_string = open_string.is_some();
        open_string = track_triple_quotes(line, open_string);
        // Lines inside a triple-quoted string are text, even when they start at the first column.
        if inside_string
            || line.starts_with(|character: char| character.is_whitespace())
            || line.trim().is_empty()
        {
            index += 1;
            continue;
        }
        let trimmed = strip_comment(line).trim_end();
        if let Some(rest) = trimmed.strip_prefix("cimport ") {
            file.imports
                .extend(parse_cimport_modules(rest, line_number));
        } else if let Some(rest) = trimmed.strip_prefix("from ") {
            let (rest, continuation) = join_parenthesized(&lines, index, rest);
            if let Some((module, names)) = parse_from_cimport(&rest) {
                file.imports.push(CythonImport {
                    module,
                    alias: None,
                    names,
                    line: line_number,
                });
            }
            index += continuation;
        } else if let Some((rest, keyword)) = trimmed
            .strip_prefix("cdef ")
            .map(|rest| (rest, "cdef"))
            .or_else(|| trimmed.strip_prefix("cpdef ").map(|rest| (rest, "cpdef")))
        {
            file.definitions.extend(parse_cdef(
                rest,
                keyword,
                line_number,
                start,
                end,
                &lines,
                index,
            ));
        }
        index += 1;
    }
    file
}

/// Returns `line` without a trailing `#` comment. A `#` in a quoted string is kept.
pub(crate) fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (position, character) in line.char_indices() {
        match character {
            '"' | '\'' => {
                if quote == Some(character) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(character);
                }
            }
            '#' if quote.is_none() => return &line[..position],
            _ => {}
        }
    }
    line
}

/// Returns the quotes that close the triple-quoted string that is open at the end of
/// `line`, given the string that is open at its start.
fn track_triple_quotes(line: &str, mut open: Option<&'static str>) -> Option<&'static str> {
    let mut rest = if open.is_some() {
        line
    } else {
        strip_comment(line)
    };
    loop {
        if let Some(quote) = open {
            let Some(position) = rest.find(quote) else {
                return open;
            };
            rest = &rest[position + quote.len()..];
            open = None;
        } else {
            let double = rest.find("\"\"\"");
            let single = rest.find("'''");
            let (position, quote) = match (double, single) {
                (Some(double), Some(single)) if double < single => (double, "\"\"\""),
                (Some(_), Some(single)) | (None, Some(single)) => (single, "'''"),
                (Some(double), None) => (double, "\"\"\""),
                (None, None) => return None,
            };
            rest = &rest[position + quote.len()..];
            open = Some(quote);
        }
    }
}

/// Returns one module binding for each part of a `cimport a.b, c as d` statement.
fn parse_cimport_modules(rest: &str, line: u32) -> Vec<CythonImport> {
    split_top_level_commas(rest)
        .iter()
        .map(|part| {
            let part = part.trim();
            let (module, alias) = match part.split_once(" as ") {
                Some((module, alias)) => (module.trim().to_owned(), Some(alias.trim().to_owned())),
                None => (part.to_owned(), None),
            };
            CythonImport {
                module,
                alias,
                names: Vec::new(),
                line,
            }
        })
        .collect()
}

/// Returns `rest` with the following lines appended while a parenthesized list in it is
/// not closed, and the number of lines that were appended.
fn join_parenthesized(lines: &[(&str, u32)], index: usize, rest: &str) -> (String, usize) {
    let mut depth = paren_depth(rest);
    let mut joined = rest.to_owned();
    let mut consumed = 0;
    while depth > 0 && index + 1 + consumed < lines.len() {
        joined.push('\n');
        let continuation = strip_comment(lines[index + 1 + consumed].0);
        joined.push_str(continuation);
        depth += paren_depth(continuation);
        consumed += 1;
    }
    (joined, consumed)
}

/// Returns the parenthesis depth of `text`, ignoring quoted text.
fn paren_depth(text: &str) -> i32 {
    let mut depth: i32 = 0;
    let mut quote = None;
    for character in text.chars() {
        match character {
            '"' | '\'' => {
                if quote == Some(character) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(character);
                }
            }
            '(' | '[' | '{' if quote.is_none() => depth += 1,
            ')' | ']' | '}' if quote.is_none() => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Returns the module and the names of a `from a.b cimport x, y as z` statement.
fn parse_from_cimport(rest: &str) -> Option<(String, Vec<(String, String)>)> {
    let (module, names) = rest.split_once(" cimport ")?;
    let names = names.trim();
    let names = names
        .strip_prefix('(')
        .and_then(|stripped| stripped.strip_suffix(')'))
        .unwrap_or(names);
    let names = split_top_level_commas(names)
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once(" as ") {
            Some((name, bound)) => (name.trim().to_owned(), bound.trim().to_owned()),
            None => (part.to_owned(), part.to_owned()),
        })
        .collect();
    Some((module.trim().to_owned(), names))
}

/// Returns the declarations in a `cdef` or `cpdef` statement. The list is empty for a
/// statement that declares nothing, such as `cdef extern from "header.h":`. A statement
/// such as `cdef int a, b` declares one name for each declarator.
fn parse_cdef(
    rest: &str,
    keyword: &'static str,
    line: u32,
    start: u32,
    end: u32,
    lines: &[(&str, u32)],
    index: usize,
) -> Vec<CythonDefinition> {
    let rest = rest.trim();
    let mut declared: Vec<(String, DefinitionKindName)> = Vec::new();
    if let Some(name) = type_declaration(rest) {
        // An anonymous `cdef enum:` declares only constants, so it has no name to document.
        if !name.is_empty() {
            declared.push((name, DefinitionKindName::Class));
        }
    } else if !matches!(rest.split_whitespace().next(), Some("extern" | "typedef")) {
        for declarator in split_top_level_commas(rest) {
            let before_assignment = declarator.split('=').next().unwrap_or_default();
            if let Some(position) = before_assignment.find('(') {
                if let Some(name) = identifier_before(&before_assignment[..position]) {
                    declared.push((name, DefinitionKindName::Function));
                }
            } else {
                // An array size, as in `int values[3]`, is not part of the name.
                let before_size = before_assignment.split('[').next().unwrap_or_default();
                if let Some(name) = last_identifier(before_size) {
                    declared.push((name, DefinitionKindName::Attribute));
                }
            }
        }
    }
    let has_public_modifier = rest
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .any(|word| word == "public");
    let docstring = read_docstring(lines, index);
    declared
        .into_iter()
        .enumerate()
        .map(|(position, (name, kind))| CythonDefinition {
            public: keyword == "cpdef" || kind == DefinitionKindName::Class || has_public_modifier,
            name,
            kind,
            keyword,
            line,
            start,
            end,
            docstring: if position == 0 {
                docstring.clone()
            } else {
                None
            },
        })
        .collect()
}

/// Returns the name in a `class`, `struct`, `union` or `enum` declaration in `rest`. The
/// name is empty when the declaration has none. Modifiers such as `public` and `packed`
/// can precede the keyword. Returns `None` for other statements.
fn type_declaration(rest: &str) -> Option<String> {
    let mut words = rest.split_whitespace();
    let word = words.find(|word| !matches!(*word, "public" | "packed" | "api" | "readonly"))?;
    let keyword = word.trim_end_matches(':');
    if !matches!(keyword, "class" | "struct" | "union" | "enum") {
        return None;
    }
    let name: String = words
        .next()
        .unwrap_or_default()
        .chars()
        .take_while(|character| character.is_alphanumeric() || *character == '_')
        .collect();
    Some(name)
}

/// Returns the identifier that ends at the end of `text`.
fn identifier_before(text: &str) -> Option<String> {
    let name: String = text
        .trim_end()
        .chars()
        .rev()
        .take_while(|character| character.is_alphanumeric() || *character == '_')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Returns the last identifier in `text`.
fn last_identifier(text: &str) -> Option<String> {
    let mut name = String::new();
    for character in text.chars().rev() {
        if character.is_alphanumeric() || character == '_' {
            name.insert(0, character);
        } else if !name.is_empty() {
            break;
        }
    }
    (!name.is_empty()).then_some(name)
}

/// Returns the first paragraph of the docstring that follows the line at `index`. The
/// docstring is the first line after the declaration that is not blank and not a comment,
/// when that line is an indented string literal.
fn read_docstring(lines: &[(&str, u32)], index: usize) -> Option<String> {
    let mut current = index + 1;
    let first_line = loop {
        let (line, _) = lines.get(current)?;
        let content = line.trim_start();
        if !content.is_empty() && !content.starts_with('#') {
            break *line;
        }
        current += 1;
    };
    if !first_line.starts_with(|character: char| character.is_whitespace()) {
        return None;
    }
    let first = first_line.trim_start();
    let quote = if first.starts_with("\"\"\"") {
        "\"\"\""
    } else if first.starts_with("'''") {
        "'''"
    } else {
        return None;
    };
    let mut collected = String::new();
    let mut remaining = first.strip_prefix(quote).unwrap_or_default();
    loop {
        if let Some(end) = remaining.find(quote) {
            collected.push_str(&remaining[..end]);
            break;
        }
        collected.push_str(remaining);
        collected.push('\n');
        current += 1;
        remaining = lines.get(current)?.0;
    }
    let paragraph = collected.split("\n\n").next().unwrap_or_default();
    let collapsed = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

/// Splits `text` at commas that are not inside brackets or quotes.
fn split_top_level_commas(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth: u32 = 0;
    let mut quote = None;
    let mut start = 0;
    for (position, character) in text.char_indices() {
        match character {
            '"' | '\'' => {
                if quote == Some(character) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(character);
                }
            }
            '(' | '[' | '{' if quote.is_none() => depth += 1,
            ')' | ']' | '}' if quote.is_none() => depth = depth.saturating_sub(1),
            ',' if depth == 0 && quote.is_none() => {
                parts.push(&text[start..position]);
                start = position + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    //! Shows which top-level lines the scanner reads as Cython declarations.
    use super::{
        CythonDefinition, CythonFile, CythonImport, is_cython_path, scan_cython, strip_comment,
    };
    use crate::summaries::DefinitionKindName;

    /// A parenthesized `from` cimport list binds its names, on one line or on several, and
    /// commas and brackets inside quoted names do not split the list.
    #[test]
    fn a_parenthesized_from_cimport_binds_its_names() {
        let file = scan_cython(
            "from demo._ext cimport (run)\nfrom demo._ext cimport (\n    run,\n    stop as halt,\n)\nfrom demo._ext cimport (\"a(b,c\", d)\n",
        );
        assert_eq!(file.imports.len(), 3);
        assert_eq!(
            file.imports[0].names,
            [("run".to_owned(), "run".to_owned())]
        );
        assert_eq!(
            file.imports[1].names,
            [
                ("run".to_owned(), "run".to_owned()),
                ("stop".to_owned(), "halt".to_owned())
            ]
        );
        assert_eq!(
            file.imports[2].names,
            [
                ("\"a(b,c\"".to_owned(), "\"a(b,c\"".to_owned()),
                ("d".to_owned(), "d".to_owned())
            ]
        );
    }

    /// A `cdef extern` or `cdef typedef` statement declares nothing, and a `cdef` whose
    /// next line is not a docstring gets no docstring.
    #[test]
    fn an_extern_or_typedef_declaration_is_no_definition() {
        let file = scan_cython(
            "cdef extern from \"header.h\":\ncdef typedef int myint\ncdef class A:\n    pass\ncdef enum Color:\n    '''The colors.'''\n",
        );
        assert_eq!(file.definitions.len(), 2, "{file:?}");
        assert_eq!(file.definitions[0].name, "A");
        assert_eq!(file.definitions[0].docstring, None);
        assert_eq!(file.definitions[1].name, "Color");
        assert_eq!(
            file.definitions[1].docstring.as_deref(),
            Some("The colors.")
        );
        let file = scan_cython("from x cimport (a(b), c)\n");
        assert_eq!(
            file.imports[0].names,
            [
                ("a(b)".to_owned(), "a(b)".to_owned()),
                ("c".to_owned(), "c".to_owned())
            ]
        );
    }

    /// `cimport` statements become module and name bindings.
    #[test]
    fn cimport_statements_bind_modules_and_names() {
        let file = scan_cython(
            "cimport cyxla\ncimport a.b as c, d\nfrom cyxla._native cimport run, stop as halt\n",
        );
        assert_eq!(
            file.imports,
            [
                CythonImport {
                    module: "cyxla".to_owned(),
                    alias: None,
                    names: vec![],
                    line: 1,
                },
                CythonImport {
                    module: "a.b".to_owned(),
                    alias: Some("c".to_owned()),
                    names: vec![],
                    line: 2,
                },
                CythonImport {
                    module: "d".to_owned(),
                    alias: None,
                    names: vec![],
                    line: 2,
                },
                CythonImport {
                    module: "cyxla._native".to_owned(),
                    alias: None,
                    names: vec![
                        ("run".to_owned(), "run".to_owned()),
                        ("stop".to_owned(), "halt".to_owned())
                    ],
                    line: 3,
                },
            ]
        );
    }

    /// `cdef` and `cpdef` declarations become definitions with their docstring.
    #[test]
    fn cdef_declarations_become_definitions() {
        let file = scan_cython(concat!(
            "cdef class Native:\n",
            "    \"\"\"A native type.\n",
            "\n",
            "    More.\"\"\"\n",
            "cpdef int run(int x):\n",
            "    \"\"\"Runs.\"\"\"\n",
            "    return x\n",
            "cdef int LIMIT = 3\n",
            "cdef extern from \"header.h\":\n",
            "    int helper()\n",
            "ctypedef int word\n",
        ));
        let definitions: Vec<(
            String,
            DefinitionKindName,
            &'static str,
            bool,
            Option<String>,
        )> = file
            .definitions
            .iter()
            .map(|definition| {
                (
                    definition.name.clone(),
                    definition.kind,
                    definition.keyword,
                    definition.public,
                    definition.docstring.clone(),
                )
            })
            .collect();
        assert_eq!(
            definitions,
            [
                (
                    "Native".to_owned(),
                    DefinitionKindName::Class,
                    "cdef",
                    true,
                    Some("A native type.".to_owned())
                ),
                (
                    "run".to_owned(),
                    DefinitionKindName::Function,
                    "cpdef",
                    true,
                    Some("Runs.".to_owned())
                ),
                (
                    "LIMIT".to_owned(),
                    DefinitionKindName::Attribute,
                    "cdef",
                    false,
                    None
                ),
            ]
        );
        assert_eq!(file.definitions[0].line, 1);
        assert_eq!(file.definitions[0].start, 0);
    }

    /// A keyword is read only as a whole word, and a statement can declare several names.
    #[test]
    fn declarations_are_read_by_whole_words() {
        let file = scan_cython(concat!(
            "cdef int classify():\n",
            "    pass\n",
            "cdef int enumerate_items\n",
            "cdef int first, second = 2, third\n",
            "cdef int values[3]\n",
            "cdef int publication_count\n",
            "cdef public int visible\n",
            "cdef struct Point:\n",
            "    int x\n",
            "cdef packed struct Packed:\n",
            "    int y\n",
            "cdef enum:\n",
            "    ANONYMOUS = 1\n",
        ));
        let names: Vec<(&str, DefinitionKindName, bool)> = file
            .definitions
            .iter()
            .map(|definition| (definition.name.as_str(), definition.kind, definition.public))
            .collect();
        assert_eq!(
            names,
            [
                ("classify", DefinitionKindName::Function, false),
                ("enumerate_items", DefinitionKindName::Attribute, false),
                ("first", DefinitionKindName::Attribute, false),
                ("second", DefinitionKindName::Attribute, false),
                ("third", DefinitionKindName::Attribute, false),
                ("values", DefinitionKindName::Attribute, false),
                ("publication_count", DefinitionKindName::Attribute, false),
                ("visible", DefinitionKindName::Attribute, true),
                ("Point", DefinitionKindName::Class, true),
                ("Packed", DefinitionKindName::Class, true),
            ]
        );
    }

    /// A trailing comment is not part of a name, and a `#` in a string is kept.
    #[test]
    fn trailing_comments_are_removed() {
        let file = scan_cython(concat!(
            "cimport numpy as np  # noqa\n",
            "from libc.stdlib cimport malloc  # allocation\n",
            "from libc.stdlib cimport (\n",
            "    free,  # release\n",
            "    calloc,\n",
            ")\n",
            "cdef int limit = 3  # maximum\n",
        ));
        assert_eq!(file.imports[0].alias.as_deref(), Some("np"));
        assert_eq!(
            file.imports[1].names,
            [("malloc".to_owned(), "malloc".to_owned())]
        );
        assert_eq!(
            file.imports[2].names,
            [
                ("free".to_owned(), "free".to_owned()),
                ("calloc".to_owned(), "calloc".to_owned())
            ]
        );
        assert_eq!(file.definitions[0].name, "limit");
        assert_eq!(strip_comment("a = \"#\"  # c"), "a = \"#\"  ");
    }

    /// A docstring can follow blank lines and comments, and text in a triple-quoted
    /// string is not scanned, even at the first column.
    #[test]
    fn docstrings_and_strings_are_found_by_state() {
        let file = scan_cython(concat!(
            "cdef class A:\n",
            "\n",
            "    # A note.\n",
            "    \"\"\"Documented.\"\"\"\n",
            "MIXED = \"\"\"a '''b\"\"\"\n",
            "TEXT = \"\"\"\n",
            "cdef int hidden\n",
            "cimport hidden_module\n",
            "\"\"\"\n",
            "cdef int shown\n",
        ));
        assert_eq!(file.definitions.len(), 2, "{file:?}");
        assert_eq!(
            file.definitions[0].docstring.as_deref(),
            Some("Documented.")
        );
        assert_eq!(file.definitions[1].name, "shown");
        assert!(file.imports.is_empty());
    }

    /// Indented lines and Python statements are not Cython declarations.
    #[test]
    fn only_top_level_lines_are_scanned() {
        let file = scan_cython("def f():\n    cdef int x\n    cimport os\nimport sys\n");
        assert!(file.definitions.is_empty());
        assert!(file.imports.is_empty());
    }

    /// Only `.pyx` and `.pxd` paths are Cython files, and an empty `CythonFile` has no
    /// declarations.
    #[test]
    fn cython_paths_and_empty_files() {
        assert!(is_cython_path("src/a.pyx"));
        assert!(is_cython_path("src/a.pxd"));
        assert!(!is_cython_path("src/a.py"));
        assert!(!is_cython_path("src/a.pyi"));
        let file = CythonFile::default();
        assert!(file.definitions.is_empty());
        assert!(file.imports.is_empty());
        let definition = CythonDefinition {
            name: "run".to_owned(),
            kind: DefinitionKindName::Function,
            keyword: "cpdef",
            public: true,
            line: 1,
            start: 0,
            end: 16,
            docstring: None,
        };
        assert_eq!(definition.name, "run");
    }
}
