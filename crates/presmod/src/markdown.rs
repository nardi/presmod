//! Contains `write_poster_markdown`, which renders a poster as markdown, and
//! `write_docstring_markdown`, which changes a docstring so that it fits into the poster.
//!
//! The terminal output and the HTML pages both come from the poster markdown, so this
//! module sets the content and the order of every poster. A docstring is parsed with
//! pulldown-cmark, and its source text is copied into the poster with a list of edits.
//! The edits move the headings, replace the reference links with inline links and add
//! links to the code spans. All other markdown is copied without a change.

use std::borrow::Cow;
use std::fmt::{self, Write};
use std::ops::Range;

use pulldown_cmark::{BrokenLink, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::docstrings::{
    Docstring, StringKind, write_cleaned_docstring, write_collapsed_whitespace,
};
use crate::index::{ModuleId, ProjectIndex, StorylinePosition};
use crate::poster_model::{
    Chapter, ChapterHeading, ChapterItem, CoverageState, Definition, DefinitionKind, Demonstration,
    DemonstrationsSection, EntryOrigin, IndentedCode, InterfaceEntry, InterfaceSection, Numbering,
    Poster, PosterKind, Signature, SignatureParameter, TestFileItem, format_anchor_name,
};
use crate::references::{ReferenceNamespace, ReferenceResolution, ReferenceResolver};
use crate::rules::Rule;
use crate::titles::{TitleSource, write_title};
use crate::violations::{ViolationFile, ViolationLocation, ViolationSink};

/// The largest line length for a signature on one line, as in the Ruff formatter.
const SIGNATURE_LINE_LENGTH: usize = 88;

/// Returns the markdown extensions for docstrings and posters.
pub fn markdown_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
}

/// The place of a docstring on the poster, which sets how it is changed.
pub struct DocstringPlacement<'r, 'i> {
    /// The resolver for the references in the docstring.
    pub resolver: &'r ReferenceResolver<'i>,
    /// The level of the heading that contains the docstring.
    pub heading_level: u8,
    /// The file that contains the docstring, for the rule violations.
    pub file: ViolationFile,
    /// Whether the rule violations in the docstring are reported. They are not reported
    /// for a summary that a re-export entry copies from another module.
    pub reports_violations: bool,
}

/// A replacement for a range in the cleaned docstring text.
struct TextEdit {
    /// The replaced range.
    range: Range<usize>,
    /// The text that replaces the range.
    replacement: String,
}

/// A start tag whose inner range is not complete yet.
struct OpenTag {
    /// The range of the whole element.
    range: Range<usize>,
    /// The range of the inner events, which grows with each event.
    inner: Option<Range<usize>>,
    /// The element kind, with the data that the edit needs.
    kind: OpenTagKind,
}

/// The kinds of element whose inner range an edit needs.
enum OpenTagKind {
    /// A heading with the given level.
    Heading(u8),
    /// A link or image that keeps its source text.
    KeptLink,
    /// A reference link that becomes an inline link to the destination.
    ReferenceLink { destination: String, title: String },
}

/// A reference label that does not resolve, with its position in the cleaned text.
struct UnresolvedLabel {
    /// The position of the link in the cleaned text.
    position: usize,
    /// The label.
    label: String,
}

/// Writes the link destination for a resolution into a new string, or returns `None`
/// if the resolution is not a link.
fn create_destination(
    resolver: &ReferenceResolver<'_>,
    resolution: ReferenceResolution<'_>,
) -> Option<String> {
    let ReferenceResolution::Linked(target) = resolution else {
        return None;
    };
    let mut destination = String::new();
    resolver.write_destination(&mut destination, target).ok()?;
    Some(destination)
}

/// Returns whether a broken link with this label is reported as `PMD007`.
///
/// A shortcut link, as in `[text]`, is reported only when its label is a path with a
/// separator, because square brackets in prose are often not meant as a link.
fn is_reported_label(resolver: &ReferenceResolver<'_>, link: &BrokenLink<'_>) -> bool {
    let label = strip_code_span(&link.reference);
    match link.link_type {
        LinkType::Shortcut => {
            (label.contains('.') || label.contains("::")) && resolver.is_path(label)
        }
        _ => true,
    }
}

/// Returns the content of a label that is one code span, as in ``[`tokenize`]``, or the
/// label itself.
fn strip_code_span(label: &str) -> &str {
    let label = label.trim();
    label
        .strip_prefix('`')
        .and_then(|rest| rest.strip_suffix('`'))
        .filter(|content| !content.contains('`'))
        .unwrap_or(label)
}

/// Returns the escape sequence in math source text that Python decodes in a string
/// that is not raw, such as `\f` in `\frac`.
fn find_escape_sequence(math: &str) -> Option<&str> {
    let bytes = math.as_bytes();
    let mut position = 0;
    while position + 1 < bytes.len() {
        if bytes[position] == b'\\' {
            let next = bytes[position + 1];
            if matches!(
                next,
                b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'0'..=b'7'
            ) {
                return Some(&math[position..position + 2]);
            }
            // The second character of `\\` is not the start of another escape sequence.
            position += 2;
        } else {
            position += 1;
        }
    }
    None
}

/// Returns the line number for a position in the cleaned text of a docstring.
fn find_line(text: &str, first_line: u32, position: usize) -> u32 {
    let line_breaks = text[..position].matches('\n').count();
    first_line + u32::try_from(line_breaks).unwrap_or(0)
}

/// Writes a markdown text from a docstring, changed for its place on the poster.
///
/// `text` is the cleaned docstring text, and `first_line` is its line in the file. The
/// function reports `PMD007` for each reference that does not resolve and `PMD008` for
/// math with an escape sequence in a string that is not raw.
pub fn write_markdown_text<'a, W: Write>(
    output: &mut W,
    text: &str,
    first_line: u32,
    kind: StringKind,
    placement: &DocstringPlacement<'_, '_>,
    sink: &mut ViolationSink<'a>,
) -> fmt::Result {
    let resolver = placement.resolver;
    let mut unresolved_labels = Vec::new();
    let mut edits = Vec::new();
    let mut violations: Vec<(Rule, usize, String)> = Vec::new();
    {
        let callback = |link: BrokenLink<'_>| {
            let resolution = resolver.resolve_label(strip_code_span(&link.reference));
            match create_destination(resolver, resolution) {
                Some(destination) => Some((CowStr::from(destination), CowStr::from(""))),
                None => {
                    if is_reported_label(resolver, &link) {
                        unresolved_labels.push(UnresolvedLabel {
                            position: link.span.start,
                            label: strip_code_span(&link.reference).to_owned(),
                        });
                    }
                    None
                }
            }
        };
        let parser =
            Parser::new_with_broken_link_callback(text, markdown_options(), Some(callback));
        let events = parser.into_offset_iter();
        for (_, definition) in events.reference_definitions().iter() {
            let mut end = definition.span.end;
            // The removal includes the line break after the definition.
            if text[end..].starts_with('\n') {
                end += 1;
            }
            edits.push(TextEdit {
                range: definition.span.start..end,
                replacement: String::new(),
            });
        }
        let mut open_tags: Vec<OpenTag> = Vec::new();
        for (event, range) in events {
            // Each event inside an open element extends its inner range.
            if !matches!(event, Event::End(_))
                && let Some(open) = open_tags.last_mut()
            {
                let inner = open.inner.get_or_insert(range.clone());
                inner.start = inner.start.min(range.start);
                inner.end = inner.end.max(range.end);
            }
            match event {
                Event::Start(Tag::Heading { level, .. }) => open_tags.push(OpenTag {
                    range,
                    inner: None,
                    kind: OpenTagKind::Heading(level as u8),
                }),
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    ..
                }) => {
                    let kind = match link_type {
                        LinkType::Reference
                        | LinkType::Collapsed
                        | LinkType::Shortcut
                        | LinkType::ReferenceUnknown
                        | LinkType::CollapsedUnknown
                        | LinkType::ShortcutUnknown => OpenTagKind::ReferenceLink {
                            destination: dest_url.to_string(),
                            title: title.to_string(),
                        },
                        _ => OpenTagKind::KeptLink,
                    };
                    open_tags.push(OpenTag {
                        range,
                        inner: None,
                        kind,
                    });
                }
                Event::Start(Tag::Image { .. }) => open_tags.push(OpenTag {
                    range,
                    inner: None,
                    kind: OpenTagKind::KeptLink,
                }),
                Event::End(TagEnd::Heading(_) | TagEnd::Link | TagEnd::Image) => {
                    let open = open_tags.pop().expect("Each end event has a start event.");
                    // The end of an element also extends the inner range of its parent.
                    if let Some(parent) = open_tags.last_mut() {
                        let inner = parent.inner.get_or_insert(open.range.clone());
                        inner.start = inner.start.min(open.range.start);
                        inner.end = inner.end.max(open.range.end);
                    }
                    create_tag_edits(text, open, placement.heading_level, &mut edits);
                }
                Event::Code(_) => {
                    let is_in_link = open_tags
                        .iter()
                        .any(|open| !matches!(open.kind, OpenTagKind::Heading(_)));
                    if is_in_link {
                        continue;
                    }
                    let source = &text[range.clone()];
                    let content = source.trim_matches('`');
                    let resolution = resolver.resolve_code_span(content);
                    if let Some(destination) = create_destination(resolver, resolution) {
                        edits.push(TextEdit {
                            range,
                            replacement: format!("[{source}]({destination})"),
                        });
                    } else if resolution == ReferenceResolution::Unresolved
                        && resolver.is_project_path(content)
                    {
                        violations.push((
                            Rule::UnresolvedReference,
                            range.start,
                            content.trim().to_owned(),
                        ));
                    }
                }
                Event::InlineMath(_) | Event::DisplayMath(_) if kind == StringKind::Regular => {
                    if let Some(sequence) = find_escape_sequence(&text[range.clone()]) {
                        violations.push((Rule::EscapedMath, range.start, sequence.to_owned()));
                    }
                }
                _ => {}
            }
        }
    }
    if placement.reports_violations {
        for label in unresolved_labels {
            violations.push((Rule::UnresolvedReference, label.position, label.label));
        }
        violations.sort_by_key(|(_, position, _)| *position);
        for (rule, position, subject) in violations {
            sink.report(
                rule,
                placement.file,
                ViolationLocation::Line(find_line(text, first_line, position)),
                Some(Cow::Owned(subject)),
            );
        }
    }
    // An empty edit comes before an edit with the same start. A setext heading that
    // starts with a link has both, and the heading marker goes before the link.
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    // The changed text goes to a buffer first, because a removed reference definition at
    // the end leaves blank lines that the output must not contain.
    let mut changed = String::with_capacity(text.len());
    let mut position = 0;
    for edit in &edits {
        push_docstring_text(&mut changed, &text[position..edit.range.start], kind);
        changed.push_str(&edit.replacement);
        position = edit.range.end;
    }
    push_docstring_text(&mut changed, &text[position..], kind);
    output.write_str(changed.trim_end())
}

/// Adds source text from a docstring to `output`, with the escape sequences `\\`, `\"`
/// and `\'` decoded in a string that is not raw.
///
/// Python decodes these escape sequences in the docstring value, so a docstring that is
/// not raw contains `\\` where the markdown needs one backslash. The other escape
/// sequences stay as they are. In math, `PMD008` reports them.
fn push_docstring_text(output: &mut String, text: &str, kind: StringKind) {
    if kind == StringKind::Raw {
        output.push_str(text);
        return;
    }
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match characters.clone().next() {
            Some(escaped @ ('\\' | '"' | '\'')) => {
                output.push(escaped);
                characters.next();
            }
            _ => output.push(character),
        }
    }
}

/// Adds the edits for a heading or a reference link.
fn create_tag_edits(text: &str, open: OpenTag, heading_level: u8, edits: &mut Vec<TextEdit>) {
    let range = open.range;
    match open.kind {
        OpenTagKind::Heading(level) => {
            let new_level = usize::from((heading_level + level).min(6));
            let source = &text[range.clone()];
            let indentation = source.len() - source.trim_start_matches(' ').len();
            let marker_start = range.start + indentation;
            let hashes = text[marker_start..range.end].len()
                - text[marker_start..range.end].trim_start_matches('#').len();
            if hashes > 0 {
                edits.push(TextEdit {
                    range: range.start..marker_start + hashes,
                    replacement: "#".repeat(new_level),
                });
            } else {
                // A setext heading becomes an ATX heading, and its underline is removed.
                let content_end = open.inner.map_or(range.start, |inner| inner.end);
                edits.push(TextEdit {
                    range: range.start..marker_start,
                    replacement: format!("{} ", "#".repeat(new_level)),
                });
                let underline_end = text[..range.end].trim_end_matches('\n').len();
                edits.push(TextEdit {
                    range: content_end..underline_end,
                    replacement: String::new(),
                });
            }
        }
        OpenTagKind::KeptLink => {}
        OpenTagKind::ReferenceLink { destination, title } => {
            let inner = open.inner.map_or("", |inner| &text[inner]);
            let replacement = if title.is_empty() {
                format!("[{inner}]({destination})")
            } else {
                format!(
                    "[{inner}]({destination} \"{}\")",
                    title.replace('"', "\\\"")
                )
            };
            edits.push(TextEdit { range, replacement });
        }
    }
}

/// Writes a docstring, changed for its place on the poster.
pub fn write_docstring_markdown<'a, W: Write>(
    output: &mut W,
    docstring: &Docstring<'_>,
    placement: &DocstringPlacement<'_, '_>,
    sink: &mut ViolationSink<'a>,
    scratch: &mut String,
) -> fmt::Result {
    scratch.clear();
    write_cleaned_docstring(docstring, scratch);
    write_markdown_text(
        output,
        scratch,
        docstring.line,
        docstring.kind,
        placement,
        sink,
    )
}

/// Writes a code block with a fence that is longer than each backtick run in the code.
/// The tag is the language name after the fence.
pub fn write_code_block<W: Write>(
    output: &mut W,
    code: IndentedCode<'_>,
    tag: &str,
) -> fmt::Result {
    let longest_run = code
        .text
        .lines()
        .map(|line| line.trim_start().len() - line.trim_start().trim_start_matches('`').len())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    writeln!(output, "{fence}{tag}")?;
    write_dedented_code(output, code)?;
    writeln!(output, "{fence}")
}

/// Writes the lines of source code without the indentation and the trailing whitespace.
pub fn write_dedented_code<W: Write>(output: &mut W, code: IndentedCode<'_>) -> fmt::Result {
    for line in code.text.lines() {
        let width = line.len() - line.trim_start().len();
        let removed = width.min(usize::from(code.indentation));
        writeln!(output, "{}", line[removed..].trim_end())?;
    }
    Ok(())
}

/// Writes the declaration of a defined item as Python code, with a line break after each
/// line. An attribute without an annotation has no declaration.
pub fn write_declaration<W: Write>(
    output: &mut W,
    name: &str,
    kind: &DefinitionKind<'_>,
    scratch: &mut String,
) -> fmt::Result {
    match kind {
        DefinitionKind::Class {
            name,
            type_parameters,
            bases,
        } => {
            write!(output, "class {name}")?;
            if let Some(type_parameters) = type_parameters {
                write_collapsed(output, type_parameters, scratch)?;
            }
            if let Some(bases) = bases {
                output.write_char('(')?;
                write_collapsed(output, bases, scratch)?;
                output.write_char(')')?;
            }
            output.write_char('\n')
        }
        DefinitionKind::Function {
            signature,
            overloads,
        } => {
            if overloads.is_empty() {
                write_signature(output, signature, scratch)?;
            }
            for overload in overloads {
                output.write_str("@overload\n")?;
                write_signature(output, overload, scratch)?;
            }
            Ok(())
        }
        DefinitionKind::Attribute {
            annotation: Some(annotation),
        } => {
            write!(output, "{name}: ")?;
            write_collapsed(output, annotation, scratch)?;
            output.write_char('\n')
        }
        DefinitionKind::Attribute { annotation: None } => Ok(()),
        DefinitionKind::Source { text, .. } => {
            output.write_str(text)?;
            output.write_char('\n')
        }
        DefinitionKind::TypeAlias {
            type_parameters,
            value,
        } => {
            write!(output, "type {name}")?;
            if let Some(type_parameters) = type_parameters {
                write_collapsed(output, type_parameters, scratch)?;
            }
            output.write_str(" = ")?;
            write_collapsed(output, value, scratch)?;
            output.write_char('\n')
        }
    }
}

/// Writes a note that explains a missing section or entry.
fn write_note<W: Write>(output: &mut W, rule: Rule, text: fmt::Arguments<'_>) -> fmt::Result {
    write!(output, "> [!NOTE]\n> **{}** {text}\n\n", rule.code())
}

/// Writes source text with each whitespace run replaced by one space.
fn write_collapsed<W: Write>(output: &mut W, text: &str, scratch: &mut String) -> fmt::Result {
    scratch.clear();
    write_collapsed_whitespace(text, scratch);
    output.write_str(scratch)
}

/// Writes one parameter in a signature.
fn write_parameter<W: Write>(
    output: &mut W,
    parameter: SignatureParameter<'_>,
    scratch: &mut String,
) -> fmt::Result {
    match parameter {
        SignatureParameter::Parameter(text) => write_collapsed(output, text, scratch),
        SignatureParameter::VariadicPositional(text) => {
            output.write_char('*')?;
            write_collapsed(output, text.trim_start_matches('*'), scratch)
        }
        SignatureParameter::VariadicKeyword(text) => {
            output.write_str("**")?;
            write_collapsed(output, text.trim_start_matches('*'), scratch)
        }
        SignatureParameter::PositionalOnlyMarker => output.write_char('/'),
        SignatureParameter::KeywordOnlyMarker => output.write_char('*'),
    }
}

/// Writes a function signature on one line, or with one parameter on each line.
fn write_signature<W: Write>(
    output: &mut W,
    signature: &Signature<'_>,
    scratch: &mut String,
) -> fmt::Result {
    let mut line = String::new();
    write_signature_line(&mut line, signature, scratch)?;
    if line.len() <= SIGNATURE_LINE_LENGTH || signature.parameters.is_empty() {
        return writeln!(output, "{line}");
    }
    write_signature_start(output, signature, scratch)?;
    output.write_str("(\n")?;
    for parameter in &signature.parameters {
        output.write_str("    ")?;
        write_parameter(output, *parameter, scratch)?;
        output.write_str(",\n")?;
    }
    output.write_char(')')?;
    write_return_annotation(output, signature, scratch)?;
    output.write_char('\n')
}

/// Writes the part of a signature before the parameter list.
fn write_signature_start<W: Write>(
    output: &mut W,
    signature: &Signature<'_>,
    scratch: &mut String,
) -> fmt::Result {
    if signature.is_async {
        output.write_str("async ")?;
    }
    write!(output, "def {}", signature.name)?;
    if let Some(type_parameters) = signature.type_parameters {
        write_collapsed(output, type_parameters, scratch)?;
    }
    Ok(())
}

/// Writes the return annotation of a signature, if it has one.
fn write_return_annotation<W: Write>(
    output: &mut W,
    signature: &Signature<'_>,
    scratch: &mut String,
) -> fmt::Result {
    if let Some(annotation) = signature.return_annotation {
        output.write_str(" -> ")?;
        write_collapsed(output, annotation, scratch)?;
    }
    Ok(())
}

/// Writes a function signature on one line.
fn write_signature_line<W: Write>(
    output: &mut W,
    signature: &Signature<'_>,
    scratch: &mut String,
) -> fmt::Result {
    write_signature_start(output, signature, scratch)?;
    output.write_char('(')?;
    for (position, parameter) in signature.parameters.iter().enumerate() {
        if position > 0 {
            output.write_str(", ")?;
        }
        write_parameter(output, *parameter, scratch)?;
    }
    output.write_char(')')?;
    write_return_annotation(output, signature, scratch)
}

/// The number of a demonstration or chapter, written in the form that the numbering sets.
#[derive(Clone, Copy)]
pub struct DemonstrationNumber {
    /// The chapter number, counted from 1.
    pub chapter: usize,
    /// The demonstration number in the chapter, counted from 1, or `None` for a chapter.
    pub demonstration: Option<usize>,
    /// The numbering on the poster.
    pub numbering: Numbering,
}

impl fmt::Display for DemonstrationNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.numbering, self.demonstration) {
            (Numbering::SingleChapter, Some(demonstration)) => write!(formatter, "{demonstration}"),
            (Numbering::MultipleChapters, Some(demonstration)) => {
                write!(formatter, "{}.{demonstration}", self.chapter)
            }
            // The poster shows a chapter number only with `Numbering::MultipleChapters`.
            (_, None) => write!(formatter, "{}", self.chapter),
        }
    }
}

/// Writes the anchor for a demonstration.
fn write_demonstration_anchor<W: Write>(
    output: &mut W,
    demonstration: &Demonstration<'_>,
) -> fmt::Result {
    if let Some(class_name) = demonstration.anchor.class_name {
        write!(output, "{}.", format_anchor_name(class_name))?;
    }
    output.write_str(&format_anchor_name(demonstration.anchor.function_name))
}

/// Renders the poster markdown, with a scratch buffer that each docstring reuses.
struct PosterWriter<'p, 'a, 's, W> {
    /// The output.
    output: &'p mut W,
    /// The project index.
    index: &'a ProjectIndex,
    /// The poster.
    poster: &'p Poster<'a>,
    /// The sink for the rule violations in the docstrings.
    sink: &'s mut ViolationSink<'a>,
    /// The scratch buffer for the cleaned docstrings.
    docstring_scratch: String,
    /// The scratch buffer for collapsed source text.
    text_scratch: String,
}

impl<'a, W: Write> PosterWriter<'_, 'a, '_, W> {
    /// Writes a docstring from the source module.
    fn write_module_docstring(
        &mut self,
        docstring: &Docstring<'_>,
        heading_level: u8,
    ) -> fmt::Result {
        let resolver = ReferenceResolver {
            index: self.index,
            poster_module: self.poster.module,
            namespace: ReferenceNamespace::SourceModule {
                module: self.poster.module,
            },
        };
        let placement = DocstringPlacement {
            resolver: &resolver,
            heading_level,
            file: ViolationFile::SourceModule {
                module: self.poster.module,
            },
            reports_violations: true,
        };
        write_docstring_markdown(
            self.output,
            docstring,
            &placement,
            self.sink,
            &mut self.docstring_scratch,
        )?;
        self.output.write_str("\n\n")
    }

    /// Writes a docstring from the test file.
    fn write_test_docstring(
        &mut self,
        docstring: &Docstring<'_>,
        heading_level: u8,
    ) -> fmt::Result {
        let test_file = self
            .poster
            .test_file
            .expect("A poster with demonstrations has a test file.");
        let resolver = ReferenceResolver {
            index: self.index,
            poster_module: self.poster.module,
            namespace: ReferenceNamespace::TestFile {
                test_file: test_file.index,
            },
        };
        let placement = DocstringPlacement {
            resolver: &resolver,
            heading_level,
            file: ViolationFile::TestFile {
                test_file: test_file.index,
            },
            reports_violations: true,
        };
        write_docstring_markdown(
            self.output,
            docstring,
            &placement,
            self.sink,
            &mut self.docstring_scratch,
        )?;
        self.output.write_str("\n\n")
    }

    /// Writes the title, the module path and the file path.
    fn write_header(&mut self) -> fmt::Result {
        let module = self.poster.module;
        writeln!(self.output, "# `{}`\n", self.index.module_name(module))?;
        writeln!(
            self.output,
            "`{}`\\\n`{}`\n",
            self.index
                .format_module_path(self.index.module_path(module)),
            self.index.module_file(module)
        )?;
        match &self.poster.overview {
            Some(overview) => self.write_module_docstring(overview, 1),
            None if self.poster.shows_note(Rule::MissingModuleDocs) => write_note(
                self.output,
                Rule::MissingModuleDocs,
                format_args!(
                    "This module has no {}, so the poster has no overview.",
                    self.poster.source.language().module_docs_term()
                ),
            ),
            None => Ok(()),
        }
    }

    /// Writes the public interface section.
    fn write_interface(&mut self) -> fmt::Result {
        match &self.poster.interface {
            InterfaceSection::Undeclared => {
                if self.poster.shows_note(Rule::MissingAll) {
                    self.output.write_str("## Public interface\n\n")?;
                    write_note(
                        self.output,
                        Rule::MissingAll,
                        format_args!(
                            "This module has no `__all__`, so the poster has no public interface."
                        ),
                    )?;
                }
                Ok(())
            }
            InterfaceSection::NotLiteral { line } => {
                if self.poster.shows_note(Rule::NonLiteralAll) {
                    self.output.write_str("## Public interface\n\n")?;
                    write_note(
                        self.output,
                        Rule::NonLiteralAll,
                        format_args!(
                            "The value of `__all__` on line {line} is not a list or tuple with only string literals, so the poster has no public interface."
                        ),
                    )?;
                }
                Ok(())
            }
            InterfaceSection::Declared(entries) if entries.is_empty() => Ok(()),
            InterfaceSection::Declared(entries) => {
                self.output.write_str("## Public interface\n\n")?;
                for entry in entries {
                    self.write_entry(entry)?;
                }
                Ok(())
            }
        }
    }

    /// Writes one interface entry.
    fn write_entry(&mut self, entry: &InterfaceEntry<'_>) -> fmt::Result {
        writeln!(self.output, "### `{0}` {{#{0}}}\n", entry.name)?;
        match &entry.origin {
            EntryOrigin::Definition(definition) => self.write_definition(entry.name, definition),
            EntryOrigin::Reexport {
                module,
                definition_name,
            } => {
                let path = self.index.module_path(*module);
                writeln!(
                    self.output,
                    "Re-exported from [`{}`]({path}.md#{definition_name}).\n",
                    self.index
                        .format_module_path(&format!("{path}.{definition_name}"))
                )?;
                let summary = self
                    .index
                    .find_definition(*module, definition_name)
                    .and_then(|definition| definition.summary.as_deref());
                if let Some(summary) = summary {
                    self.write_copied_summary(summary, *module)?;
                }
                Ok(())
            }
            EntryOrigin::ModuleReexport { module } => {
                let path = self.index.module_path(*module);
                writeln!(
                    self.output,
                    "Re-exported from [`{}`]({path}.md).\n",
                    self.index.format_module_path(path)
                )?;
                if let Some(summary) = self
                    .index
                    .module(*module)
                    .summary
                    .docstring_summary
                    .as_deref()
                {
                    self.write_copied_summary(summary, *module)?;
                }
                Ok(())
            }
            EntryOrigin::ExternalImport { module, name } => match name {
                Some(name) => writeln!(self.output, "Import path: `{module}.{name}`\n"),
                None => writeln!(self.output, "Import path: `{module}`\n"),
            },
            EntryOrigin::Extern { header } => match header {
                Some(header) => writeln!(self.output, "Header: `{header}`\n"),
                None => Ok(()),
            },
            EntryOrigin::Unresolved => {
                if self.poster.shows_note(Rule::UnresolvedInterfaceItem) {
                    write_note(
                        self.output,
                        Rule::UnresolvedInterfaceItem,
                        format_args!("This module does not define or import `{}`.", entry.name),
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Writes a summary from another module, with the references resolved in the namespace
    /// for that module.
    fn write_copied_summary(&mut self, summary: &str, module: ModuleId) -> fmt::Result {
        self.write_resolved_summary(summary, module)?;
        self.output.write_str("\n\n")
    }

    /// Writes a summary from a module, with the references resolved in the namespace for
    /// that module and no line break at the end.
    fn write_resolved_summary(&mut self, summary: &str, module: ModuleId) -> fmt::Result {
        let resolver = ReferenceResolver {
            index: self.index,
            poster_module: self.poster.module,
            namespace: ReferenceNamespace::SourceModule { module },
        };
        let placement = DocstringPlacement {
            resolver: &resolver,
            heading_level: 3,
            file: ViolationFile::SourceModule { module },
            reports_violations: false,
        };
        write_markdown_text(
            self.output,
            summary,
            1,
            StringKind::Raw,
            &placement,
            self.sink,
        )
    }

    /// Writes the content of an entry for a defined item.
    fn write_definition(&mut self, name: &str, definition: &Definition<'_>) -> fmt::Result {
        let mut declaration = String::new();
        // Writing into a `String` never returns an error.
        let _ = write_declaration(
            &mut declaration,
            name,
            &definition.kind,
            &mut self.text_scratch,
        );
        if !declaration.is_empty() {
            write!(
                self.output,
                "```{}\n{declaration}```\n\n",
                self.poster.source.language().code_fence_tag()
            )?;
        }
        if let Some(docstring) = &definition.docstring {
            self.write_module_docstring(docstring, 3)?;
        }
        if !definition.reexporting_packages.is_empty() {
            self.output.write_str("Re-exported as:\n\n")?;
            for (package, reexported_item) in &definition.reexporting_packages {
                writeln!(
                    self.output,
                    "- `{}`",
                    self.index.format_module_path(&format!(
                        "{}.{reexported_item}",
                        self.index.module_path(*package)
                    ))
                )?;
            }
            self.output.write_char('\n')?;
        }
        if !definition.demonstrations.is_empty() {
            self.output.write_str("Demonstrated in: ")?;
            self.write_demonstration_links(&definition.demonstrations)?;
            self.output.write_str("\n\n")?;
        }
        if let CoverageState::Measured(percentage) = definition.coverage {
            writeln!(self.output, "Line coverage: {percentage}%\n")?;
        }
        Ok(())
    }

    /// Writes the shortest list of links to the demonstrations with the given indexes.
    ///
    /// The list contains "all" when it covers every demonstration, and a chapter number
    /// when it covers every demonstration in a chapter with a title.
    fn write_demonstration_links(&mut self, indexes: &[u16]) -> fmt::Result {
        let numbering = self.poster.demonstrations.numbering();
        let total = self.poster.demonstrations.demonstrations().count();
        if indexes.len() == total {
            return self.output.write_str("[all](#demonstrations)");
        }
        let mut is_first = true;
        let mut first_index = 0;
        for (chapter_position, chapter) in self.poster.demonstrations.chapters().enumerate() {
            let count = chapter.demonstrations().count();
            let selected: Vec<usize> = indexes
                .iter()
                .map(|index| usize::from(*index))
                .filter(|index| (first_index..first_index + count).contains(index))
                .map(|index| index - first_index)
                .collect();
            first_index += count;
            if selected.is_empty() {
                continue;
            }
            let chapter_number = DemonstrationNumber {
                chapter: chapter_position + 1,
                demonstration: None,
                numbering,
            };
            if let ChapterHeading::TestClass { name, .. } = chapter.heading
                && selected.len() == count
                && numbering == Numbering::MultipleChapters
            {
                if !is_first {
                    self.output.write_str(", ")?;
                }
                is_first = false;
                write!(self.output, "[{chapter_number}](#{name})")?;
                continue;
            }
            for (position, demonstration) in chapter.demonstrations().enumerate() {
                if !selected.contains(&position) {
                    continue;
                }
                if !is_first {
                    self.output.write_str(", ")?;
                }
                is_first = false;
                let number = DemonstrationNumber {
                    demonstration: Some(position + 1),
                    ..chapter_number
                };
                write!(self.output, "[{number}](#")?;
                write_demonstration_anchor(self.output, demonstration)?;
                self.output.write_char(')')?;
            }
        }
        Ok(())
    }

    /// Writes the table of contents for a package.
    fn write_contents(&mut self) -> fmt::Result {
        let PosterKind::Package { table_of_contents } = self.poster.kind else {
            return Ok(());
        };
        if table_of_contents.is_empty() {
            return Ok(());
        }
        self.output.write_str("## Contents\n\n")?;
        for entry in table_of_contents {
            let module = entry.module;
            write!(
                self.output,
                "- [`{}`]({}.md)",
                self.index.module_name(module),
                self.index.module_path(module)
            )?;
            if let StorylinePosition::ImportCycle { group } = entry.position {
                write!(self.output, " (import cycle {group})")?;
            }
            if let Some(summary) = self
                .index
                .module(module)
                .summary
                .docstring_summary
                .as_deref()
            {
                self.output.write_str(": ")?;
                self.write_resolved_summary(summary, module)?;
            }
            self.output.write_char('\n')?;
        }
        self.output.write_char('\n')
    }

    /// Writes the demonstrations section.
    fn write_demonstrations(&mut self) -> fmt::Result {
        match &self.poster.demonstrations {
            DemonstrationsSection::NotNeeded | DemonstrationsSection::NoTests => Ok(()),
            DemonstrationsSection::MissingTestModule { expected_path } => {
                if self.poster.shows_note(Rule::MissingTestModule) {
                    self.output
                        .write_str("## Demonstrations {#demonstrations}\n\n")?;
                    let test_module = self.poster.source.language().test_module_term();
                    let path_sentence = expected_path
                        .map(|path| format!(" The expected path is `{path}`."))
                        .unwrap_or_default();
                    write_note(
                        self.output,
                        Rule::MissingTestModule,
                        format_args!(
                            "This module has no {test_module}, so the poster has no demonstrations.{path_sentence}"
                        ),
                    )?;
                }
                Ok(())
            }
            DemonstrationsSection::ExternalTestModule => {
                if self.poster.shows_note(Rule::MisplacedTestModule) {
                    self.output
                        .write_str("## Demonstrations {#demonstrations}\n\n")?;
                    write_note(
                        self.output,
                        Rule::MisplacedTestModule,
                        format_args!(
                            "The `tests` module of this module is in another file, so the poster has no demonstrations."
                        ),
                    )?;
                }
                Ok(())
            }
            DemonstrationsSection::SharedTestFile { others } => {
                if self.poster.shows_note(Rule::SharedTestFile) {
                    self.output
                        .write_str("## Demonstrations {#demonstrations}\n\n")?;
                    let test_file_name = &self.index.layout.source_modules
                        [self.poster.module.index()]
                    .test_file_name;
                    write!(
                        self.output,
                        "> [!NOTE]\n> **{}** The modules `{}`",
                        Rule::SharedTestFile.code(),
                        self.index
                            .format_module_path(self.index.module_path(self.poster.module))
                    )?;
                    for (position, other) in others.iter().enumerate() {
                        let separator = if position + 1 == others.len() {
                            " and"
                        } else {
                            ","
                        };
                        write!(
                            self.output,
                            "{separator} `{}`",
                            self.index.module_path(*other)
                        )?;
                    }
                    write!(
                        self.output,
                        " map to the same test file name `{test_file_name}`, so the poster has no demonstrations.\n\n"
                    )?;
                }
                Ok(())
            }
            DemonstrationsSection::TestFile {
                introduction,
                numbering,
                items,
                ..
            } => {
                self.output
                    .write_str("## Demonstrations {#demonstrations}\n\n")?;
                if let Some(introduction) = introduction {
                    self.write_test_docstring(introduction, 2)?;
                }
                let mut chapter_number = 0;
                for item in items {
                    match item {
                        TestFileItem::Code(code) => {
                            write_code_block(
                                self.output,
                                *code,
                                self.poster.source.language().code_fence_tag(),
                            )?;
                            self.output.write_char('\n')?;
                        }
                        TestFileItem::Chapter(chapter) => {
                            chapter_number += 1;
                            self.write_chapter(chapter, chapter_number, *numbering)?;
                        }
                    }
                }
                Ok(())
            }
        }
    }

    /// Writes a chapter with its demonstrations.
    fn write_chapter(
        &mut self,
        chapter: &Chapter<'_>,
        chapter_number: usize,
        numbering: Numbering,
    ) -> fmt::Result {
        let number = DemonstrationNumber {
            chapter: chapter_number,
            demonstration: None,
            numbering,
        };
        let demonstration_level = match &chapter.heading {
            ChapterHeading::Untitled => "###",
            ChapterHeading::TestClass {
                name,
                title,
                introduction,
                ..
            } => {
                self.output.write_str("### ")?;
                if numbering == Numbering::MultipleChapters {
                    write!(self.output, "{number}. ")?;
                }
                write_title(self.output, *title, name, TitleSource::Class)?;
                writeln!(self.output, " {{#{}}}\n", format_anchor_name(name))?;
                if let Some(introduction) = introduction {
                    self.write_test_docstring(introduction, 3)?;
                }
                "####"
            }
        };
        let mut demonstration_number = 0;
        for item in &chapter.items {
            match item {
                ChapterItem::Code(code) => {
                    write_code_block(
                        self.output,
                        *code,
                        self.poster.source.language().code_fence_tag(),
                    )?;
                    self.output.write_char('\n')?;
                }
                ChapterItem::Demonstration(demonstration) => {
                    demonstration_number += 1;
                    let number = DemonstrationNumber {
                        demonstration: Some(demonstration_number),
                        ..number
                    };
                    write!(self.output, "{demonstration_level} {number}. ")?;
                    write_title(
                        self.output,
                        demonstration.title,
                        demonstration.anchor.function_name,
                        TitleSource::Function,
                    )?;
                    self.output.write_str(" {#")?;
                    write_demonstration_anchor(self.output, demonstration)?;
                    self.output.write_str("}\n\n")?;
                    if let Some(description) = &demonstration.description {
                        let level = u8::try_from(demonstration_level.len()).unwrap_or(4);
                        self.write_test_docstring(description, level)?;
                    }
                    if let Some(body) = demonstration.body {
                        write_code_block(
                            self.output,
                            body,
                            self.poster.source.language().code_fence_tag(),
                        )?;
                        self.output.write_char('\n')?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// A writer that holds back the line breaks at the end of the text, so that the
/// markdown ends with exactly one line break.
struct TrimmedWriter<'o, W> {
    /// The output.
    output: &'o mut W,
    /// The number of line breaks that are not written yet.
    pending_line_breaks: usize,
}

impl<W: Write> Write for TrimmedWriter<'_, W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let content = text.trim_end_matches('\n');
        if !content.is_empty() {
            for _ in 0..self.pending_line_breaks {
                self.output.write_char('\n')?;
            }
            self.output.write_str(content)?;
            self.pending_line_breaks = 0;
        }
        self.pending_line_breaks += text.len() - content.len();
        Ok(())
    }
}

/// Writes the poster markdown and reports `PMD007` and `PMD008` for the docstrings on it.
pub fn write_poster_markdown<'a, W: Write>(
    output: &mut W,
    index: &'a ProjectIndex,
    poster: &Poster<'a>,
    sink: &mut ViolationSink<'a>,
) -> fmt::Result {
    let mut trimmed = TrimmedWriter {
        output,
        pending_line_breaks: 0,
    };
    let mut writer = PosterWriter {
        output: &mut trimmed,
        index,
        poster,
        sink,
        docstring_scratch: String::new(),
        text_scratch: String::new(),
    };
    writer.write_header()?;
    writer.write_interface()?;
    writer.write_contents()?;
    writer.write_demonstrations()?;
    writer.output.output.write_char('\n')
}

#[cfg(test)]
mod tests {
    //! Shows how the Markdown poster renders docstrings, notes, and demonstrations.
    use super::{
        DemonstrationNumber, DocstringPlacement, markdown_options, write_code_block,
        write_declaration, write_dedented_code, write_docstring_markdown, write_markdown_text,
        write_poster_markdown,
    };
    use crate::docstrings::Docstring;
    use crate::docstrings::StringKind;
    use crate::poster_model::DefinitionKind;
    use crate::poster_model::IndentedCode;
    use crate::poster_model::Numbering;
    use crate::poster_model::Signature;
    use crate::poster_model::SignatureParameter;
    use crate::posters::{PosterInputs, create_poster};
    use crate::project::Project;
    use crate::project_testing::{DEMO_FILES, load_memory_project, render_markdown_poster};
    use crate::references::ReferenceNamespace;
    use crate::references::ReferenceResolver;
    use crate::rules::Rule;
    use crate::settings::RuleLevels;
    use crate::violations::ViolationFile;
    use crate::violations::ViolationSink;
    use pulldown_cmark::Event;
    use pulldown_cmark::Options;
    use pulldown_cmark::Parser;
    use pulldown_cmark::Tag;

    /// Returns the markdown poster for `module_path` in the demo project, with `extra`
    /// added or replacing the files with its paths.
    fn render_with(
        extra: &[(&str, &str)],
        module_path: &str,
    ) -> (String, Vec<(Rule, Option<String>)>) {
        let mut files = DEMO_FILES.to_vec();
        files.retain(|(path, _)| extra.iter().all(|(extra_path, _)| extra_path != path));
        files.extend_from_slice(extra);
        render_markdown_poster(&files, module_path)
    }

    /// The notes on a Rust poster name the `//!` comments and the `tests` module, and give
    /// no expected path, because the test module is part of the source file.
    #[test]
    fn rust_notes_use_the_terms_of_the_language() {
        let files: &[(&str, &str)] = &[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", "/// Counts.\npub fn count() {}\n"),
        ];
        let (markdown, _) = render_markdown_poster(files, "demo");
        assert!(
            markdown.contains("**PMD001** This module has no `//!` comments, so the poster"),
            "{markdown}"
        );
        assert!(
            markdown.contains("has no `tests` module, so the poster has no demonstrations.\n"),
            "{markdown}"
        );
    }

    /// Docstring headings move below the poster headings, and bracketed names become links.
    #[test]
    fn docstring_edits_move_headings_and_add_links() {
        let (markdown, violations) = render_with(
            &[(
                "src/demo/tokens.py",
                "\"\"\"Splits text.\n\n# About [the parser](https://example.com)\n\n[`tokenize`]\n---\n\nSee `demo.missing`.\n\n[label]: https://example.com\n\"\"\"\n\n__all__ = [\"tokenize\"]\n\n\ndef tokenize(text):\n    pass\n",
            )],
            "demo.tokens",
        );
        assert!(
            markdown.contains(
                "Splits text.\n\n## About [the parser](https://example.com)\n\n### [`tokenize`](#tokenize)\n\nSee `demo.missing`.\n\n## Public interface"
            ),
            "{markdown}"
        );
        assert_eq!(
            violations,
            [
                (Rule::MissingItemDocs, Some("tokenize".to_owned())),
                (Rule::UnresolvedReference, Some("demo.missing".to_owned()))
            ]
        );
    }

    /// The modules for the notes about missing sections.
    const NOTE_FILES: &[(&str, &str)] = &[
        ("src/demo/bare.py", "value = 1\n"),
        (
            "src/demo/computed.py",
            "\"\"\"Doc.\"\"\"\n\n__all__ = names()\n",
        ),
        (
            "src/demo/unknown.py",
            "\"\"\"Doc.\"\"\"\n\n__all__ = [\"missing\"]\n",
        ),
        ("src/demo/_tokens.py", "\"\"\"Doc.\"\"\"\n"),
        ("src/demo/__tokens.py", "\"\"\"Doc.\"\"\"\n"),
    ];

    /// The poster adds a note with the rule code for each problem it finds in a module.
    #[test]
    fn notes_explain_missing_sections() {
        let (bare, _) = render_with(NOTE_FILES, "demo.bare");
        assert!(
            bare.contains("> [!NOTE]\n> **PMD001** This module has no docstring"),
            "{bare}"
        );
        assert!(
            bare.contains("## Public interface\n\n> [!NOTE]\n> **PMI001**"),
            "{bare}"
        );
        let (parse, _) = render_with(NOTE_FILES, "demo.parse");
        assert!(
            parse.contains("## Demonstrations {#demonstrations}\n\n> [!NOTE]\n> **PMT001**"),
            "{parse}"
        );
        let (computed, _) = render_with(NOTE_FILES, "demo.computed");
        assert!(
            computed.contains("> **PMI002** The value of `__all__` on line 3"),
            "{computed}"
        );
        let (unknown, _) = render_with(NOTE_FILES, "demo.unknown");
        assert!(
            unknown.contains("> **PMI003** This module does not define or import `missing`."),
            "{unknown}"
        );
        let (shared, _) = render_with(NOTE_FILES, "demo.tokens");
        assert!(
            shared.contains(
                "> **PMT004** The modules `demo.tokens`, `demo.__tokens` and `demo._tokens` map to the same test file name `test_tokens.py`"
            ),
            "{shared}"
        );
    }

    /// Notes for rules that are set to off are not rendered.
    #[test]
    fn notes_are_hidden_for_rules_that_are_off() {
        let mut files = NOTE_FILES.to_vec();
        files.push((
            "pyproject.toml",
            "[project]\nname = \"demo\"\n\n[tool.presmod.lint.rules]\nPMD001 = \"off\"\nPMI001 = \"off\"\nPMI002 = \"off\"\nPMI003 = \"off\"\nPMT001 = \"off\"\nPMT004 = \"off\"\n",
        ));
        for module_path in [
            "demo.bare",
            "demo.computed",
            "demo.unknown",
            "demo.parse",
            "demo.tokens",
        ] {
            let (markdown, _) = render_with(&files, module_path);
            assert!(!markdown.contains("[!NOTE]"), "{markdown}");
        }
    }

    /// A re-exported item links to its original definition and copies its summary.
    #[test]
    fn reexports_copy_the_summary() {
        let (markdown, _) = render_with(
            &[
                ("src/demo/bare.py", "value = 1\n"),
                (
                    "src/demo/reexports.py",
                    "\"\"\"Doc.\"\"\"\n\nfrom . import bare, tokens\nfrom .parse import _helper\nfrom .tokens import tokenize\n\n__all__ = [\"bare\", \"tokens\", \"_helper\", \"tokenize\"]\n",
                ),
            ],
            "demo.reexports",
        );
        assert!(
            markdown.contains(
                "### `bare` {#bare}\n\nRe-exported from [`demo.bare`](demo.bare.md).\n\n### `tokens` {#tokens}\n\nRe-exported from [`demo.tokens`](demo.tokens.md).\n\nSplits text into tokens.\n\n### `_helper` {#_helper}\n\nRe-exported from [`demo.parse._helper`](demo.parse.md#_helper).\n\n### `tokenize` {#tokenize}\n\nRe-exported from [`demo.tokens.tokenize`](demo.tokens.md#tokenize).\n\nSplit `text` at whitespace.\n"
            ),
            "{markdown}"
        );
    }

    /// Declarations are rendered as Python code blocks.
    #[test]
    fn declarations_are_code_blocks() {
        let (markdown, _) = render_with(
            &[(
                "src/demo/types.py",
                "\"\"\"Doc.\"\"\"\n\n__all__ = [\"Pair\", \"pair\"]\n\ntype Pair[T] = tuple[T, T]\n\n\ndef pair(value):\n    return (value, value)\n",
            )],
            "demo.types",
        );
        assert!(
            markdown.contains("```python\ntype Pair[T] = tuple[T, T]\n```"),
            "{markdown}"
        );
        assert!(
            markdown.contains("```python\ndef pair(value)\n```"),
            "{markdown}"
        );
    }

    /// Links to a demonstration class use its chapter number, and its tests are numbered below it.
    #[test]
    fn links_to_whole_chapters_use_the_chapter_numbers() {
        let (markdown, _) = render_with(
            &[(
                "tests/test_tokens.py",
                "\"\"\"Demonstrations.\"\"\"\n\nfrom demo.tokens import tokenize\n\nVALUE = 1\n\n\nclass TestFirst:\n    \"\"\"The first chapter.\n\n    More about it.\n    \"\"\"\n\n    def test_a(self):\n        \"\"\"A.\"\"\"\n        assert tokenize(\"a\")\n\n\nclass TestSecond:\n    def test_b(self):\n        \"\"\"B.\"\"\"\n        assert tokenize(\"b\")\n\n\ndef test_other():\n    \"\"\"Other.\"\"\"\n    assert VALUE\n",
            )],
            "demo.tokens",
        );
        assert!(
            markdown.contains("Demonstrated in: [1](#TestFirst), [2](#TestSecond)\n"),
            "{markdown}"
        );
        assert!(
            markdown
                .contains("### 1. The first chapter {#TestFirst}\n\nMore about it.\n\n#### 1.1. A"),
            "{markdown}"
        );
    }

    /// A package poster has a contents list of its modules.
    #[test]
    fn package_posters_have_contents() {
        let (markdown, _) = render_with(&[], "demo");
        assert!(
            markdown.contains("## Contents\n\n- [`tokens`]"),
            "{markdown}"
        );
    }

    /// Creates a sink that reports each rule at its default level.
    fn create_default_sink() -> ViolationSink<'static> {
        let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        ViolationSink::new(levels, levels)
    }

    /// Creates the resolver for the docstrings of the module `demo.tokens` in `project`.
    fn create_tokens_resolver(project: &Project) -> ReferenceResolver<'_> {
        let module = project.index.find_module("demo.tokens").unwrap();
        ReferenceResolver {
            index: &project.index,
            poster_module: module,
            namespace: ReferenceNamespace::SourceModule { module },
        }
    }

    /// Creates a signature without type parameters and without a return annotation.
    fn create_signature<'a>(
        name: &'a str,
        parameters: Vec<SignatureParameter<'a>>,
    ) -> Signature<'a> {
        Signature {
            is_async: false,
            name,
            type_parameters: None,
            parameters,
            return_annotation: None,
        }
    }

    /// Returns the declaration that `write_declaration` writes for a definition.
    fn write_declaration_text(name: &str, kind: &DefinitionKind<'_>) -> String {
        let mut output = String::new();
        write_declaration(&mut output, name, kind, &mut String::new()).unwrap();
        output
    }

    /// The markdown options enable tables, strikethrough and math, which plain markdown does not have.
    #[test]
    fn markdown_options_enable_tables_strikethrough_and_math() {
        let text = "| a |\n| - |\n| b |\n\n~~old~~ $x$\n";
        let has_event = |options: Options, predicate: fn(&Event<'_>) -> bool| {
            Parser::new_ext(text, options).any(|event| predicate(&event))
        };
        let is_table = |event: &Event<'_>| matches!(event, Event::Start(Tag::Table(_)));
        let is_strikethrough =
            |event: &Event<'_>| matches!(event, Event::Start(Tag::Strikethrough));
        let is_math = |event: &Event<'_>| matches!(event, Event::InlineMath(_));
        assert!(has_event(markdown_options(), is_table));
        assert!(has_event(markdown_options(), is_strikethrough));
        assert!(has_event(markdown_options(), is_math));
        assert!(!has_event(Options::empty(), is_table));
        assert!(!has_event(Options::empty(), is_strikethrough));
        assert!(!has_event(Options::empty(), is_math));
    }

    /// A `DocstringPlacement` sets the heading level and the links, and it sets whether `write_markdown_text` reports violations.
    #[test]
    fn placements_set_the_headings_the_links_and_the_reports() {
        let project = load_memory_project(DEMO_FILES);
        let resolver = create_tokens_resolver(&project);
        let text = "# Details\n\nCall `tokenize` or `demo.missing`.";
        let mut placement = DocstringPlacement {
            resolver: &resolver,
            heading_level: 2,
            file: ViolationFile::SourceModule {
                module: resolver.poster_module,
            },
            reports_violations: true,
        };
        let mut sink = create_default_sink();
        let mut output = String::new();
        write_markdown_text(
            &mut output,
            text,
            1,
            StringKind::Regular,
            &placement,
            &mut sink,
        )
        .unwrap();
        assert_eq!(
            output,
            "### Details\n\nCall [`tokenize`](#tokenize) or `demo.missing`."
        );
        let subjects: Vec<_> = sink
            .violations
            .iter()
            .map(|violation| (violation.rule, violation.subject.as_deref()))
            .collect();
        assert_eq!(
            subjects,
            [(Rule::UnresolvedReference, Some("demo.missing"))]
        );
        placement.reports_violations = false;
        let mut quiet_sink = create_default_sink();
        write_markdown_text(
            &mut String::new(),
            text,
            1,
            StringKind::Regular,
            &placement,
            &mut quiet_sink,
        )
        .unwrap();
        assert!(quiet_sink.violations.is_empty());
    }

    /// `write_docstring_markdown` removes the indentation of the docstring before it changes the text.
    #[test]
    fn docstrings_are_cleaned_before_they_are_changed() {
        let project = load_memory_project(DEMO_FILES);
        let resolver = create_tokens_resolver(&project);
        let placement = DocstringPlacement {
            resolver: &resolver,
            heading_level: 1,
            file: ViolationFile::SourceModule {
                module: resolver.poster_module,
            },
            reports_violations: true,
        };
        let docstring = Docstring {
            text: "Summary.\n\n    # Details\n\n    Call `tokenize`.",
            indentation: 4,
            line: 3,
            kind: StringKind::Regular,
        };
        let mut sink = create_default_sink();
        let mut scratch = String::new();
        let mut output = String::new();
        write_docstring_markdown(&mut output, &docstring, &placement, &mut sink, &mut scratch)
            .unwrap();
        assert_eq!(
            output,
            "Summary.\n\n## Details\n\nCall [`tokenize`](#tokenize)."
        );
        assert_eq!(scratch, "Summary.\n\n# Details\n\nCall `tokenize`.");
        assert!(sink.violations.is_empty());
    }

    /// A code block has a fence that is longer than each run of backticks at the start of a line in the code.
    #[test]
    fn code_blocks_have_a_fence_longer_than_the_code_backticks() {
        let plain = IndentedCode {
            text: "    x = 1\n",
            indentation: 4,
        };
        let mut output = String::new();
        write_code_block(&mut output, plain, "python").unwrap();
        assert_eq!(output, "```python\nx = 1\n```\n");
        let fenced = IndentedCode {
            text: "    ````\n    text\n",
            indentation: 4,
        };
        output.clear();
        write_code_block(&mut output, fenced, "").unwrap();
        assert_eq!(output, "`````\n````\ntext\n`````\n");
    }

    /// Dedented code has no indentation up to the given width and no whitespace at the end of a line.
    #[test]
    fn dedented_code_has_no_indentation_and_no_trailing_whitespace() {
        let code = IndentedCode {
            text: "    first  \n      second\n  third\n",
            indentation: 4,
        };
        let mut output = String::new();
        write_dedented_code(&mut output, code).unwrap();
        assert_eq!(output, "first\n  second\nthird\n");
    }

    /// A declaration for a class, a type alias or a Rust item is one collapsed line, and an attribute without an annotation has no declaration.
    #[test]
    fn declarations_for_other_definitions_are_collapsed_lines() {
        let class = DefinitionKind::Class {
            name: "Pair",
            type_parameters: Some("[T]"),
            bases: Some("Base,\n    Other"),
        };
        assert_eq!(
            write_declaration_text("Pair", &class),
            "class Pair[T](Base, Other)\n"
        );
        let bare_class = DefinitionKind::Class {
            name: "Bare",
            type_parameters: None,
            bases: None,
        };
        assert_eq!(write_declaration_text("Bare", &bare_class), "class Bare\n");
        let annotated = DefinitionKind::Attribute {
            annotation: Some("int"),
        };
        assert_eq!(write_declaration_text("limit", &annotated), "limit: int\n");
        let unannotated = DefinitionKind::Attribute { annotation: None };
        assert_eq!(write_declaration_text("limit", &unannotated), "");
        let alias = DefinitionKind::TypeAlias {
            type_parameters: Some("[T]"),
            value: "tuple[T,\n    T]",
        };
        assert_eq!(
            write_declaration_text("Pair", &alias),
            "type Pair[T] = tuple[T, T]\n"
        );
        let source = DefinitionKind::Source {
            label: "fn",
            text: "pub fn answer() -> u32",
        };
        assert_eq!(
            write_declaration_text("answer", &source),
            "pub fn answer() -> u32\n"
        );
    }

    /// A function declaration is one line when it fits, and it has one parameter on each line when it is longer.
    #[test]
    fn function_declarations_wrap_long_signatures_and_list_overloads() {
        let short = Signature {
            is_async: true,
            name: "fetch",
            type_parameters: Some("[T]"),
            parameters: vec![
                SignatureParameter::Parameter("url:  str"),
                SignatureParameter::PositionalOnlyMarker,
                SignatureParameter::KeywordOnlyMarker,
                SignatureParameter::Parameter("retries: int = 3"),
                SignatureParameter::VariadicKeyword("**options"),
            ],
            return_annotation: Some("bytes"),
        };
        let function = DefinitionKind::Function {
            signature: short,
            overloads: Vec::new(),
        };
        assert_eq!(
            write_declaration_text("fetch", &function),
            "async def fetch[T](url: str, /, *, retries: int = 3, **options) -> bytes\n"
        );
        let long = Signature {
            return_annotation: Some("int"),
            ..create_signature(
                "combine",
                vec![
                    SignatureParameter::Parameter("first_argument: int"),
                    SignatureParameter::Parameter("second_argument: int"),
                    SignatureParameter::VariadicPositional("*rest"),
                    SignatureParameter::Parameter("fourth_argument: int"),
                ],
            )
        };
        let function = DefinitionKind::Function {
            signature: long,
            overloads: Vec::new(),
        };
        assert_eq!(
            write_declaration_text("combine", &function),
            "def combine(\n    first_argument: int,\n    second_argument: int,\n    *rest,\n    fourth_argument: int,\n) -> int\n"
        );
        let overloaded = DefinitionKind::Function {
            signature: create_signature("parse", vec![SignatureParameter::Parameter("value")]),
            overloads: vec![
                create_signature("parse", vec![SignatureParameter::Parameter("text: str")]),
                create_signature("parse", Vec::new()),
            ],
        };
        assert_eq!(
            write_declaration_text("parse", &overloaded),
            "@overload\ndef parse(text: str)\n@overload\ndef parse()\n"
        );
    }

    /// A demonstration number has the chapter number only when the poster has several chapters.
    #[test]
    fn demonstration_numbers_follow_the_numbering() {
        let create_text = |numbering, demonstration| {
            DemonstrationNumber {
                chapter: 2,
                demonstration,
                numbering,
            }
            .to_string()
        };
        assert_eq!(create_text(Numbering::SingleChapter, Some(3)), "3");
        assert_eq!(create_text(Numbering::MultipleChapters, Some(3)), "2.3");
        assert_eq!(create_text(Numbering::MultipleChapters, None), "2");
        assert_eq!(create_text(Numbering::SingleChapter, None), "2");
    }

    /// `write_poster_markdown` writes the module heading first and ends the markdown with one line break.
    #[test]
    fn poster_markdown_ends_with_one_line_break() {
        let project = load_memory_project(DEMO_FILES);
        let module = project.index.find_module("demo.tokens").unwrap();
        let test_source = project
            .index
            .test_file(module)
            .and_then(|test_file| project.test_source(test_file));
        let inputs = PosterInputs {
            index: &project.index,
            project_root: &project.settings.project_root,
            module,
            source: project.module_source(module).unwrap(),
            test_source,
            coverage: None,
        };
        let mut sink = create_default_sink();
        let poster = create_poster(&inputs, &mut sink);
        let mut markdown = String::new();
        write_poster_markdown(&mut markdown, &project.index, &poster, &mut sink).unwrap();
        assert!(markdown.starts_with("# `tokens`\n"), "{markdown}");
        assert!(markdown.ends_with("\n"), "{markdown}");
        assert!(!markdown.ends_with("\n\n"), "{markdown}");
    }
}
