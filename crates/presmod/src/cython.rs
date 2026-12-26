//! Contains `scan_cython`, which reads the Cython-specific declarations of a `.pyx` or
//! `.pxd` file: `cimport` statements, `cdef`/`cpdef` declarations, `cdef extern` blocks
//! and the headers of `cdef extern from` statements.
//!
//! The Python parser recovers from the Cython syntax, but it does not represent `cdef`
//! or `cimport`, so this module scans the file by lines. Outside `cdef extern` blocks,
//! only lines that start at the first column count, so the declarations inside a
//! function or class body are not read.

use crate::imports::ModuleFile;
use crate::summaries::{DefinitionKindName, ExternHeader, ExternItem};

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
    /// The items that `cdef extern` blocks and statements declare, in source order.
    pub extern_items: Vec<ExternItem>,
    /// The headers of the `cdef extern from` statements, in source order.
    pub extern_headers: Vec<ExternHeader>,
    /// The top-level C type aliases and unscoped `enum` constant names, in source order.
    pub c_declarations: Vec<String>,
    /// The byte ranges `(start, end)` of the `cdef extern` blocks and statements.
    pub extern_ranges: Vec<(u32, u32)>,
    /// The byte ranges `(start, end)` of top-level `ctypedef`, `cdef` and `cpdef`
    /// declarations other than `cdef class`.
    pub declaration_ranges: Vec<(u32, u32)>,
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

/// Returns the Cython declarations in `text`.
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
        } else if let Some(after_extern) = trimmed
            .strip_prefix("cdef ")
            .and_then(|rest| strip_keyword(rest.trim_start(), "extern"))
        {
            index = scan_extern_statement(
                &lines,
                index,
                line_number,
                start,
                end,
                after_extern.trim_start(),
                &mut open_string,
                &mut file,
            );
        } else if strip_keyword(trimmed, "ctypedef").is_some() {
            let (joined, continuation) = join_parenthesized(&lines, index, trimmed);
            let joined_end =
                lines[index + continuation].1 + lines[index + continuation].0.len() as u32;
            index += continuation;
            let (names, body) = parse_extern_declaration(&joined);
            file.c_declarations.extend(names);
            let (next_index, block_end) = scan_cython_block(
                &lines,
                index,
                joined_end,
                body,
                &mut open_string,
                &mut file.c_declarations,
            );
            index = next_index;
            file.declaration_ranges.push((start, block_end));
        } else if let Some((rest, keyword)) = trimmed
            .strip_prefix("cdef ")
            .map(|rest| (rest, "cdef"))
            .or_else(|| trimmed.strip_prefix("cpdef ").map(|rest| (rest, "cpdef")))
        {
            let (joined, continuation) = join_parenthesized(&lines, index, rest);
            let joined_end =
                lines[index + continuation].1 + lines[index + continuation].0.len() as u32;
            index += continuation;
            file.definitions.extend(parse_cdef(
                &joined,
                keyword,
                line_number,
                start,
                joined_end,
                &lines,
                index,
            ));
            let (names, body) = parse_extern_declaration(&format!("{keyword} {joined}"));
            if strip_keyword(joined.trim_start(), "typedef").is_some() {
                file.c_declarations.extend(names);
            }
            if keyword != "cdef" || !is_cdef_class(&joined) {
                let (next_index, block_end) = scan_cython_block(
                    &lines,
                    index,
                    joined_end,
                    body,
                    &mut open_string,
                    &mut file.c_declarations,
                );
                index = next_index;
                file.declaration_ranges.push((start, block_end));
            }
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

/// The kind of indented body that follows a declaration ending with `:`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockBody {
    /// The declaration has no indented body.
    None,
    /// An unscoped `enum` body, whose lines declare constants in the outer scope.
    Enum,
    /// A type or function body whose members are not module-level items.
    Skipped,
}

/// Returns `text` after `keyword` when `keyword` is a whole word at the start of `text`.
fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(keyword)?;
    if rest
        .chars()
        .next()
        .is_some_and(|character| character.is_alphanumeric() || character == '_')
    {
        return None;
    }
    Some(rest)
}

/// Scans a top-level `cdef extern` statement or block, and returns the index of its last
/// line.
#[allow(clippy::too_many_arguments)]
fn scan_extern_statement(
    lines: &[(&str, u32)],
    index: usize,
    line: u32,
    start: u32,
    end: u32,
    after_extern: &str,
    open_string: &mut Option<&'static str>,
    file: &mut CythonFile,
) -> usize {
    if let Some(after_from) = strip_keyword(after_extern, "from") {
        let extern_header = parse_extern_from_header(after_from, line);
        let header = extern_header.as_ref().map(|entry| entry.header.clone());
        if let Some(entry) = extern_header {
            file.extern_headers.push(entry);
        }
        if after_from.ends_with(':') {
            return scan_extern_block(lines, index, start, end, header, open_string, file);
        }
        file.extern_ranges.push((start, end));
        return index;
    }
    if after_extern == ":" {
        return scan_extern_block(lines, index, start, end, None, open_string, file);
    }
    let (names, _) = parse_extern_declaration(after_extern);
    for name in names {
        file.extern_items.push(ExternItem { name, header: None });
    }
    file.extern_ranges.push((start, end));
    index
}

/// Returns the header after `from` in a `cdef extern from` statement, or `None` when
/// the statement names no header, as in `cdef extern from *`.
fn parse_extern_from_header(after_from: &str, line: u32) -> Option<ExternHeader> {
    let after_from = after_from.trim_start();
    let (closing, angle, rest) = match after_from.chars().next()? {
        '"' => ('"', false, &after_from[1..]),
        '\'' => ('\'', false, &after_from[1..]),
        '<' => ('>', true, &after_from[1..]),
        _ => return None,
    };
    let end = rest.find(closing)?;
    Some(ExternHeader {
        header: rest[..end].to_owned(),
        angle,
        file: ModuleFile::Primary,
        line,
    })
}

/// Scans the indented body of a `cdef extern` block that starts at `index`, and returns
/// the index of the last line in the block.
fn scan_extern_block(
    lines: &[(&str, u32)],
    index: usize,
    block_start: u32,
    header_end: u32,
    header: Option<String>,
    open_string: &mut Option<&'static str>,
    file: &mut CythonFile,
) -> usize {
    let mut current = index + 1;
    let mut block_end = header_end;
    let mut enum_indent: Option<usize> = None;
    let mut skip_indent: Option<usize> = None;
    while current < lines.len() {
        let (line, line_start) = lines[current];
        let line_end = line_start + line.len() as u32;
        if open_string.is_some() {
            *open_string = track_triple_quotes(line, *open_string);
            block_end = line_end;
            current += 1;
            continue;
        }
        let uncommented = strip_comment(line);
        if uncommented.trim().is_empty() {
            current += 1;
            continue;
        }
        let indentation = line.len() - line.trim_start().len();
        if indentation == 0 {
            break;
        }
        *open_string = track_triple_quotes(line, *open_string);
        if skip_indent.is_some_and(|skip| indentation > skip) {
            let (_, consumed) = join_parenthesized(lines, current, uncommented.trim());
            current += consumed;
            block_end = lines[current].1 + lines[current].0.len() as u32;
            current += 1;
            continue;
        }
        skip_indent = None;
        if enum_indent.is_some_and(|level| indentation > level) {
            let (joined, consumed) = join_parenthesized(lines, current, uncommented.trim());
            current += consumed;
            block_end = lines[current].1 + lines[current].0.len() as u32;
            for name in parse_enum_members(&joined) {
                file.extern_items.push(ExternItem {
                    name,
                    header: header.clone(),
                });
            }
            current += 1;
            continue;
        }
        enum_indent = None;
        let (joined, consumed) = join_parenthesized(lines, current, uncommented.trim());
        current += consumed;
        block_end = lines[current].1 + lines[current].0.len() as u32;
        let (names, body) = parse_extern_declaration(&joined);
        for name in names {
            file.extern_items.push(ExternItem {
                name,
                header: header.clone(),
            });
        }
        match body {
            BlockBody::None => {}
            BlockBody::Enum => enum_indent = Some(indentation),
            BlockBody::Skipped => skip_indent = Some(indentation),
        }
        current += 1;
    }
    file.extern_ranges.push((block_start, block_end));
    current - 1
}

/// Returns whether `rest` after `cdef` introduces an extension type (`cdef class`).
fn is_cdef_class(rest: &str) -> bool {
    rest.split_whitespace()
        .find(|word| !matches!(*word, "public" | "packed" | "api" | "readonly"))
        .is_some_and(|word| word == "class")
}

/// Scans the indented body of a top-level `ctypedef`, `cdef` or `cpdef` declaration
/// when `body` is not `BlockBody::None`, stores constant names for `BlockBody::Enum`,
/// and returns the last line index and byte end of the declaration.
fn scan_cython_block(
    lines: &[(&str, u32)],
    index: usize,
    header_end: u32,
    body: BlockBody,
    open_string: &mut Option<&'static str>,
    c_declarations: &mut Vec<String>,
) -> (usize, u32) {
    if body == BlockBody::None {
        return (index, header_end);
    }
    let mut current = index + 1;
    let mut block_end = header_end;
    while current < lines.len() {
        let (line, line_start) = lines[current];
        let line_end = line_start + line.len() as u32;
        if open_string.is_some() {
            *open_string = track_triple_quotes(line, *open_string);
            block_end = line_end;
            current += 1;
            continue;
        }
        let uncommented = strip_comment(line);
        if uncommented.trim().is_empty() {
            current += 1;
            continue;
        }
        if !line.starts_with(|character: char| character.is_whitespace()) {
            break;
        }
        *open_string = track_triple_quotes(line, *open_string);
        let (joined, consumed) = join_parenthesized(lines, current, uncommented.trim());
        current += consumed;
        block_end = lines[current].1 + lines[current].0.len() as u32;
        if body == BlockBody::Enum {
            c_declarations.extend(parse_enum_members(&joined));
        }
        current += 1;
    }
    (current - 1, block_end)
}

/// Returns the names that a declaration inside a `cdef extern` block declares, and the
/// kind of indented body that follows it.
fn parse_extern_declaration(statement: &str) -> (Vec<String>, BlockBody) {
    let cleaned = strip_quoted_strings(statement);
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "pass" {
        return (Vec::new(), BlockBody::None);
    }
    let (cleaned, has_indented_body) = match cleaned.rsplit_once(':') {
        Some((before, after)) if after.trim() == "pass" => (before.trim_end(), false),
        _ if cleaned.ends_with(':') => (cleaned.trim_end_matches(':').trim_end(), true),
        _ => (cleaned, false),
    };
    let rest = strip_keyword(cleaned, "ctypedef")
        .or_else(|| {
            strip_keyword(cleaned, "cdef")
                .or_else(|| strip_keyword(cleaned, "cpdef"))
                .map(|after_cdef| {
                    strip_keyword(after_cdef.trim_start(), "typedef").unwrap_or(after_cdef)
                })
        })
        .unwrap_or(cleaned)
        .trim_start();
    if let Some(after_extern) = strip_keyword(rest, "extern")
        && strip_keyword(after_extern.trim_start(), "from").is_some()
    {
        return (Vec::new(), BlockBody::None);
    }
    let mut modified = rest;
    while let Some(next) = ["public", "packed", "api", "readonly", "inline", "extern"]
        .iter()
        .find_map(|modifier| strip_keyword(modified, modifier))
    {
        modified = next.trim_start();
    }
    let skipped_body = if has_indented_body {
        BlockBody::Skipped
    } else {
        BlockBody::None
    };
    if let Some(after_enum) = strip_keyword(modified, "enum") {
        let after_enum = after_enum.trim_start();
        if let Some(after_scope) =
            strip_keyword(after_enum, "class").or_else(|| strip_keyword(after_enum, "struct"))
        {
            let names = leading_identifier(after_scope.trim_start())
                .into_iter()
                .collect();
            return (names, skipped_body);
        }
        if has_indented_body {
            let names = leading_identifier(after_enum).into_iter().collect();
            return (names, BlockBody::Enum);
        }
        return (
            last_identifier(after_enum).into_iter().collect(),
            BlockBody::None,
        );
    }
    if let Some(after_class) = strip_keyword(modified, "cppclass")
        .or_else(|| strip_keyword(modified, "class"))
        .or_else(|| strip_keyword(modified, "fused"))
    {
        return (
            dotted_type_name(after_class.trim_start())
                .into_iter()
                .collect(),
            skipped_body,
        );
    }
    if let Some(after_record) =
        strip_keyword(modified, "struct").or_else(|| strip_keyword(modified, "union"))
        && has_indented_body
    {
        return (
            leading_identifier(after_record.trim_start())
                .into_iter()
                .collect(),
            BlockBody::Skipped,
        );
    }
    let names = split_top_level_commas(modified)
        .into_iter()
        .filter_map(|declarator| parse_declarator_name(declarator).map(|(name, _)| name))
        .collect();
    (names, skipped_body)
}

/// Returns the constant names that one line in an unscoped `enum` body declares.
fn parse_enum_members(line: &str) -> Vec<String> {
    let cleaned = strip_quoted_strings(line);
    split_top_level_commas(&cleaned)
        .into_iter()
        .filter_map(|part| {
            let before_value = part.split('=').next().unwrap_or_default().trim();
            if before_value == "pass" {
                return None;
            }
            leading_identifier(before_value)
        })
        .collect()
}

/// Returns `text` with each single-quoted or double-quoted string literal replaced by a
/// space, so Cython cname specifications do not hide the declared identifier.
fn strip_quoted_strings(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut characters = text.chars();
    let mut quote = None;
    while let Some(character) = characters.next() {
        if let Some(open) = quote {
            if character == '\\' {
                let _ = characters.next();
            } else if character == open {
                quote = None;
                output.push(' ');
            }
        } else if matches!(character, '"' | '\'') {
            quote = Some(character);
        } else {
            output.push(character);
        }
    }
    output
}

/// Returns the declared name of a `class`, `cppclass` or `fused` declaration, taking the
/// last segment of a dotted extension type such as `numpy.ndarray`.
fn dotted_type_name(text: &str) -> Option<String> {
    let prefix: String = text
        .chars()
        .take_while(|character| {
            character.is_alphanumeric() || *character == '_' || *character == '.'
        })
        .collect();
    let last = prefix.rsplit('.').next().unwrap_or_default();
    leading_identifier(last)
}

/// Returns the identifier at the start of `text`, if `text` starts with a non-digit
/// identifier character.
fn leading_identifier(text: &str) -> Option<String> {
    let name: String = text
        .chars()
        .take_while(|character| character.is_alphanumeric() || *character == '_')
        .collect();
    let starts_with_digit = name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_digit());
    (!name.is_empty() && !starts_with_digit).then_some(name)
}

/// Returns the offset of the closing delimiter that matches the opening delimiter at the
/// start of `text`.
fn find_matching_close(text: &str, open_char: char, close_char: char) -> Option<usize> {
    let mut depth = 0_u32;
    for (offset, character) in text.char_indices() {
        if character == open_char {
            depth += 1;
        } else if character == close_char {
            depth -= 1;
            if depth == 0 {
                return Some(offset);
            }
        }
    }
    None
}

/// Returns the identifier before trailing bracketed template arguments, as in `max[T]`.
fn identifier_before_brackets(text: &str) -> Option<String> {
    let trimmed = text.trim_end();
    let without_templates = match trimmed.strip_suffix(']') {
        Some(before_close) => before_close
            .rfind('[')
            .map_or(trimmed, |open| &before_close[..open]),
        None => trimmed,
    };
    identifier_before(without_templates)
}

/// Returns the declared name and kind of one function, function pointer or variable
/// declarator, after quoted cname literals have been removed.
fn parse_declarator_name(declarator: &str) -> Option<(String, DefinitionKindName)> {
    let before_assignment = declarator.split('=').next().unwrap_or_default();
    if let Some(open) = before_assignment.find('(') {
        if let Some(close) = find_matching_close(&before_assignment[open..], '(', ')') {
            let after_close = before_assignment[open + close + 1..].trim_start();
            if after_close.starts_with('(') {
                // A parenthesized declarator followed by `(`, such as `int (*fn)(int)` or
                // `int (*factory(int))(double)`.
                let inner = &before_assignment[open + 1..open + close];
                if let Some(inner_open) = inner.find('(') {
                    let name = identifier_before_brackets(&inner[..inner_open])?;
                    return Some((name, DefinitionKindName::Function));
                }
                let before_size = inner.split('[').next().unwrap_or_default();
                let name = last_identifier(before_size)?;
                return Some((name, DefinitionKindName::Attribute));
            }
        }
        let name = identifier_before_brackets(&before_assignment[..open])?;
        return Some((name, DefinitionKindName::Function));
    }
    // An array size, as in `int values[3]`, is not part of the name.
    let before_size = before_assignment.split('[').next().unwrap_or_default();
    let name = last_identifier(before_size)?;
    Some((name, DefinitionKindName::Attribute))
}

/// Returns the declarations in a `cdef` or `cpdef` statement. The list is empty for a
/// statement that declares nothing, such as `cdef typedef int myint`. A statement such as
/// `cdef int a, b` declares one name for each declarator.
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
    } else if !matches!(rest.split_whitespace().next(), Some("typedef")) {
        let cleaned = strip_quoted_strings(rest);
        for declarator in split_top_level_commas(&cleaned) {
            if let Some((name, kind)) = parse_declarator_name(declarator) {
                declared.push((name, kind));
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

/// Returns the name in a `class`, `cppclass`, `struct`, `union` or `enum` declaration in
/// `rest`. The name is empty when the declaration has none. Modifiers such as `public`
/// and `packed` can precede the keyword. Returns `None` for other statements.
fn type_declaration(rest: &str) -> Option<String> {
    let mut words = rest.split_whitespace();
    let word = words.find(|word| !matches!(*word, "public" | "packed" | "api" | "readonly"))?;
    let keyword = word.trim_end_matches(':');
    if !matches!(keyword, "class" | "cppclass" | "struct" | "union" | "enum") {
        return None;
    }
    let mut next = words.next().unwrap_or_default();
    if keyword == "enum" && matches!(next, "class" | "struct") {
        next = words.next().unwrap_or_default();
    }
    let name: String = next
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
    use crate::imports::ModuleFile;
    use crate::summaries::{DefinitionKindName, ExternHeader};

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

    /// Declarations in `cdef extern` blocks and statements become `ExternItem` entries
    /// with their header name, and type bodies other than unscoped `enum` blocks are
    /// skipped.
    #[test]
    fn extern_blocks_declare_items_of_each_kind() {
        let file = scan_cython(concat!(
            "cdef extern from \"clock.h\" nogil:\n",
            "    \"\"\" Header notes.\n",
            "    Still inside the string.\"\"\"\n",
            "    # A comment inside the block.\n",
            "    pass\n",
            "    double read_clock \"c_read_clock\\\"1\"()\n",
            "\n",
            "    enum:\n",
            "        pass\n",
            "        CLOCK_RATE \"C_CLOCK_RATE\",\n",
            "        CLOCK_FAST = (1 +\n",
            "            1)\n",
            "\n",
            "    ctypedef enum ClockMode:\n",
            "        MODE_A\n",
            "\n",
            "    cdef enum class ScopedMode:\n",
            "        HIDDEN_MEMBER\n",
            "\n",
            "    enum ForwardEnum\n",
            "    cdef public struct ClockState:\n",
            "        double seconds\n",
            "        void (*reset)(\n",
            "            int code,\n",
            "        )\n",
            "    union ClockValue:\n",
            "        int ticks\n",
            "    ctypedef struct OpaqueClock\n",
            "    ctypedef void* ClockList 'Clock* const*'\n",
            "    cdef typedef int ClockWord\n",
            "    ctypedef const char* (*ClockCallback \"CClockCallback\")(\n",
            "        void* data,\n",
            "    ) noexcept nogil\n",
            "    int (*make_callback(int kind))(double)\n",
            "    int (*handlers[2])(int)\n",
            "    T clamp_value[T](T value)\n",
            "    int first_var, *second_var = 0, buffer[4]\n",
            "    cdef class ext.ClockObject [object PyClockObject]:\n",
            "        cdef int handle\n",
            "    ctypedef fused number_t:\n",
            "        int\n",
            "        double\n",
            "cdef extern from * namespace \"ns\":\n",
            "    cppclass Vector[T]:\n",
            "        Vector()\n",
            "        Vector operator+(Vector)\n",
            "    cppclass InlineHandle: pass\n",
            "    cdef extern from * namespace \"inner\":\n",
            "        int nested_call()\n",
            "cdef extern from <math.h>:\n",
            "    double cos(double x)\n",
            "cdef extern from 'single.h':\n",
            "    int single_header()\n",
            "cdef extern:\n",
            "    int bare_extern\n",
            "cdef extern int single_extern\n",
            "cdef extern int unclosed_fn(\n",
            "cdef extern from \"empty.h\": pass\n",
            "cdef extern from \"unclosed:\n",
            "    int after_unclosed()\n",
            "cdef externals_not_extern()\n",
        ));
        let items: Vec<(&str, Option<&str>)> = file
            .extern_items
            .iter()
            .map(|item| (item.name.as_str(), item.header.as_deref()))
            .collect();
        assert_eq!(
            items,
            [
                ("read_clock", Some("clock.h")),
                ("CLOCK_RATE", Some("clock.h")),
                ("CLOCK_FAST", Some("clock.h")),
                ("ClockMode", Some("clock.h")),
                ("MODE_A", Some("clock.h")),
                ("ScopedMode", Some("clock.h")),
                ("ForwardEnum", Some("clock.h")),
                ("ClockState", Some("clock.h")),
                ("ClockValue", Some("clock.h")),
                ("OpaqueClock", Some("clock.h")),
                ("ClockList", Some("clock.h")),
                ("ClockWord", Some("clock.h")),
                ("ClockCallback", Some("clock.h")),
                ("make_callback", Some("clock.h")),
                ("handlers", Some("clock.h")),
                ("clamp_value", Some("clock.h")),
                ("first_var", Some("clock.h")),
                ("second_var", Some("clock.h")),
                ("buffer", Some("clock.h")),
                ("ClockObject", Some("clock.h")),
                ("number_t", Some("clock.h")),
                ("Vector", None),
                ("InlineHandle", None),
                ("nested_call", None),
                ("cos", Some("math.h")),
                ("single_header", Some("single.h")),
                ("bare_extern", None),
                ("single_extern", None),
                ("unclosed_fn", None),
                ("after_unclosed", None),
            ]
        );
        assert_eq!(
            file.definitions
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["externals_not_extern"]
        );
    }

    /// Top-level `ctypedef` aliases, `cdef typedef` aliases and unscoped `enum` members
    /// are recorded in `c_declarations`, while `cppclass` and scoped enums record their
    /// type names in `definitions`.
    #[test]
    fn top_level_c_declarations_and_types_are_scanned() {
        let file = scan_cython(concat!(
            "ctypedef const void* (*Callback)(\n",
            "    int x,\n",
            ") noexcept nogil\n",
            "ctypedef enum Flag:\n",
            "    FLAG_A\n",
            "    FLAG_B\n",
            "cdef typedef int myint\n",
            "cpdef enum class ScopedStatus:\n",
            "    READY = 1\n",
            "cdef cppclass Box:\n",
            "    int value\n",
            "cdef enum:\n",
            "    \"\"\"Constants.\n",
            "    More.\"\"\"\n",
            "    # Comment inside enum.\n",
            "\n",
            "    SHIFTED = (\n",
            "        1 << 2\n",
            "    )\n",
            "cdef int after_enum\n",
            "cdef enum:\n",
            "    LAST = 9\n",
        ));
        assert_eq!(
            file.c_declarations,
            [
                "Callback", "Flag", "FLAG_A", "FLAG_B", "myint", "SHIFTED", "LAST"
            ]
        );
        let defined_names: Vec<&str> = file
            .definitions
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();
        assert_eq!(defined_names, ["ScopedStatus", "Box", "after_enum"]);
    }

    /// `parse_extern_from_header` reads the header of a `cdef extern from` statement into an
    /// `ExternHeader`, and ignores a statement that names no header.
    #[test]
    fn extern_from_statements_record_their_header() {
        let file = scan_cython(concat!(
            "cdef extern from \"_ffi.h\":\n",
            "    int run()\n",
            "cdef extern from 'other.h' namespace \"ns\" nogil:\n",
            "cdef extern from <math.h>:\n",
            "cdef extern from *:\n",
            "cdef extern from \"open:\n",
            "cdef extern int global_value\n",
            "cdef externals from \"no.h\"\n",
            "cdef int value\n",
        ));
        let headers: Vec<(&str, bool, u32)> = file
            .extern_headers
            .iter()
            .map(|header| (header.header.as_str(), header.angle, header.line))
            .collect();
        assert_eq!(
            headers,
            [
                ("_ffi.h", false, 1),
                ("other.h", false, 3),
                ("math.h", true, 4)
            ]
        );
        assert_eq!(
            file.extern_headers[0],
            ExternHeader {
                header: "_ffi.h".to_owned(),
                angle: false,
                file: ModuleFile::Primary,
                line: 1
            }
        );
    }
}
