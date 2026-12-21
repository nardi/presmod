//! Contains `write_poster_html` and `write_page_html`, which render the poster markdown as
//! an HTML fragment and as a page with the navigation column.
//!
//! The renderer parses the poster markdown with pulldown-cmark and changes four kinds of
//! events. Code blocks in a supported language get syntax highlighting, math becomes
//! MathML, links to other posters become links to their pages, and each heading for an
//! entry or a demonstration gets the file and the line that it comes from.

use std::collections::HashMap;
use std::fmt::{self, Write};

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Parser, Tag, TagEnd};
use pulldown_latex::config::DisplayMode;
use pulldown_latex::{RenderConfig, Storage, push_mathml};

use crate::highlighting::{NameKind, NameKinds, write_escaped_html, write_highlighted_code};
use crate::imports::{ImportBinding, ImportLocation};
use crate::index::{ModuleId, NameTarget, ProjectIndex};
use crate::markdown::markdown_options;
use crate::poster_model::{
    ChapterHeading, EntryOrigin, InterfaceSection, Poster, format_anchor_name,
};
use crate::summaries::{DefinitionKindName, FileSummary};

/// The stylesheet for the poster pages.
pub(crate) const PAGE_STYLESHEET: &str = include_str!("assets/poster.css");

/// The script for the poster pages, which opens the navigation and reloads the page.
const PAGE_SCRIPT: &str = include_str!("assets/poster.js");

/// The color theme for a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageTheme {
    /// The theme follows the system setting.
    Auto,
    /// The light theme.
    Light,
    /// The dark theme.
    Dark,
}

impl PageTheme {
    /// Returns the theme for the value of the `theme` query parameter.
    ///
    /// A value that is not `light` or `dark` selects `PageTheme::Auto`.
    pub fn from_parameter(value: Option<&str>) -> PageTheme {
        match value {
            Some("light") => PageTheme::Light,
            Some("dark") => PageTheme::Dark,
            _ => PageTheme::Auto,
        }
    }

    /// Returns the value of the `data-theme` attribute.
    fn attribute(self) -> &'static str {
        match self {
            PageTheme::Auto => "auto",
            PageTheme::Light => "light",
            PageTheme::Dark => "dark",
        }
    }
}

/// The source of a heading on the poster.
#[derive(Clone)]
struct HeadingSource {
    /// The file path, relative to the project root.
    path: String,
    /// The line in the file, counted from 1.
    line: u32,
    /// Whether the heading is an interface entry.
    is_entry: bool,
}

/// Returns the source for each heading anchor on the poster.
fn collect_heading_sources(
    index: &ProjectIndex,
    poster: &Poster<'_>,
) -> HashMap<String, HeadingSource> {
    let mut sources = HashMap::new();
    let module_path = index.module_file(poster.module);
    if let InterfaceSection::Declared(entries) = &poster.interface {
        for entry in entries {
            let line = match &entry.origin {
                EntryOrigin::Definition(definition) => definition.line,
                _ => entry.line,
            };
            let source = HeadingSource {
                path: module_path.to_owned(),
                line,
                is_entry: true,
            };
            sources.insert(entry.name.to_owned(), source);
        }
    }
    let Some(test_file) = poster.test_file else {
        return sources;
    };
    let test_path = test_file.source.path.as_str();
    let mut insert_test_heading = |anchor: String, line: u32| {
        let source = HeadingSource {
            path: test_path.to_owned(),
            line,
            is_entry: false,
        };
        sources.insert(anchor, source);
    };
    insert_test_heading("demonstrations".to_owned(), 1);
    for chapter in poster.demonstrations.chapters() {
        if let ChapterHeading::TestClass { name, line, .. } = chapter.heading {
            insert_test_heading(format_anchor_name(name).into_owned(), line);
        }
        for demonstration in chapter.demonstrations() {
            let anchor = match demonstration.anchor.class_name {
                Some(class_name) => format!("{class_name}.{}", demonstration.anchor.function_name),
                None => demonstration.anchor.function_name.to_owned(),
            };
            insert_test_heading(format_anchor_name(&anchor).into_owned(), demonstration.line);
        }
    }
    sources
}

/// Adds the kind of each name that the file with `summary` defines or imports to
/// `names`.
///
/// An imported name from outside the project is a class when it starts with an
/// uppercase letter and contains a lowercase letter, as PEP 8 names classes. Another
/// imported name from outside the project has no kind.
pub(crate) fn insert_file_name_kinds(
    names: &mut NameKinds,
    index: &ProjectIndex,
    summary: &FileSummary,
) {
    for definition in &summary.definitions {
        match definition.kind {
            DefinitionKindName::Class => names.insert(&definition.name, NameKind::Class),
            DefinitionKindName::Function => names.insert(&definition.name, NameKind::Function),
            DefinitionKindName::Attribute => {}
        }
    }
    let visible_imports = summary
        .imports
        .iter()
        .filter(|import| import.location != ImportLocation::Chapter);
    for import in visible_imports {
        let bound_name = match &import.binding {
            ImportBinding::Module { bound_name, .. } => {
                names.insert(bound_name, NameKind::Module);
                continue;
            }
            ImportBinding::Name { bound_name, .. } => bound_name,
            ImportBinding::Star { .. } => continue,
        };
        let target = index.resolve_import_binding(&summary.imports, bound_name, 0);
        let kind = match target {
            Some(NameTarget::Module(_)) => Some(NameKind::Module),
            Some(NameTarget::Definition { module, name }) => index
                .find_definition(module, name)
                .and_then(|definition| match definition.kind {
                    DefinitionKindName::Class => Some(NameKind::Class),
                    DefinitionKindName::Function => Some(NameKind::Function),
                    DefinitionKindName::Attribute => None,
                }),
            _ => {
                let is_class_name = bound_name.starts_with(char::is_uppercase)
                    && bound_name.contains(char::is_lowercase);
                is_class_name.then_some(NameKind::Class)
            }
        };
        if let Some(kind) = kind {
            names.insert(bound_name, kind);
        }
    }
}

/// Returns the kind of each name that the source module and the test file for a poster
/// define or import. A name in the test file replaces the same name in the source
/// module.
fn collect_name_kinds(index: &ProjectIndex, poster: &Poster<'_>) -> NameKinds {
    let mut names = NameKinds::default();
    insert_file_name_kinds(&mut names, index, &index.module(poster.module).summary);
    if let Some(test_file) = index.test_file(poster.module) {
        insert_file_name_kinds(&mut names, index, &index.test_summaries[test_file]);
    }
    names
}

/// Returns the module path and the anchor for a link to another poster, or `None` for
/// another link.
///
/// A link to a poster has the destination `<module path>.md`, with an optional anchor.
pub(crate) fn split_poster_link(destination: &str) -> Option<(&str, &str)> {
    let (file, anchor) = destination.split_once('#').unwrap_or((destination, ""));
    let module_path = file.strip_suffix(".md")?;
    let is_module_path = !module_path.is_empty()
        && module_path
            .chars()
            .all(|character| character.is_alphanumeric() || character == '_' || character == '.');
    is_module_path.then_some((module_path, anchor))
}

/// Converts the poster markdown events into HTML events.
pub(crate) struct EventConverter<'a, 'm> {
    /// The source for each heading anchor.
    heading_sources: &'a HashMap<String, HeadingSource>,
    /// The source module path, for the level 1 heading, or `None` for markdown that is
    /// not a poster.
    module_file: Option<&'a str>,
    /// The kinds of the names in the code blocks.
    names: &'a NameKinds,
    /// The storage for the LaTeX parser, which is reused for each formula.
    latex_storage: Storage,
    /// The text of the open code block and its language.
    code_block: Option<(CowStr<'m>, String)>,
}

impl<'m> EventConverter<'_, 'm> {
    /// Writes a formula as MathML.
    fn create_math(&self, latex: &str, display_mode: DisplayMode) -> String {
        let mut output = String::new();
        let parser = pulldown_latex::Parser::new(latex, &self.latex_storage);
        let config = RenderConfig {
            display_mode,
            ..RenderConfig::default()
        };
        // Writing into a `String` never returns an error.
        let _ = push_mathml(&mut output, parser, config);
        output
    }

    /// Returns the start tag for a heading, with the source file and line as data
    /// attributes when the heading has a source.
    fn create_heading_start(&self, level: u8, id: Option<&str>) -> String {
        let mut tag = format!("<h{level}");
        let source = match id {
            Some(id) => {
                tag.push_str(" id=\"");
                // Writing into a `String` never returns an error.
                let _ = write_escaped_html(&mut tag, id);
                tag.push('"');
                self.heading_sources.get(id).cloned()
            }
            None if level == 1 => self.module_file.map(|path| HeadingSource {
                path: path.to_owned(),
                line: 1,
                is_entry: false,
            }),
            None => None,
        };
        if let Some(source) = source {
            if source.is_entry {
                tag.push_str(" class=\"entry\"");
            }
            tag.push_str(" data-file=\"");
            let _ = write_escaped_html(&mut tag, &source.path);
            let _ = write!(tag, "\" data-line=\"{}\"", source.line);
        }
        tag.push('>');
        tag
    }

    /// Converts one markdown event, or returns `None` for an event inside a code block.
    fn convert(&mut self, event: Event<'m>) -> Option<Event<'m>> {
        if let Some((text, _)) = &mut self.code_block {
            match event {
                Event::Text(content) => {
                    let mut joined = text.to_string();
                    joined.push_str(&content);
                    *text = CowStr::from(joined);
                    return None;
                }
                Event::End(TagEnd::CodeBlock) => {
                    let (text, language) = self.code_block.take()?;
                    let mut html = String::from("<pre class=\"code\"><code");
                    if !language.is_empty() {
                        html.push_str(" class=\"language-");
                        let _ = write_escaped_html(&mut html, &language);
                        html.push('"');
                    }
                    html.push('>');
                    let _ = write_highlighted_code(&mut html, &language, &text, self.names);
                    html.push_str("</code></pre>\n");
                    return Some(Event::Html(html.into()));
                }
                // A code block contains only text.
                _ => return None,
            }
        }
        let converted = match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code_block = Some((CowStr::from(""), language));
                return None;
            }
            Event::Start(Tag::Heading { level, id, .. }) => {
                Event::Html(self.create_heading_start(level as u8, id.as_deref()).into())
            }
            Event::End(TagEnd::Heading(level)) => {
                Event::Html(format!("</h{}>\n", level as u8).into())
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => match split_poster_link(&dest_url) {
                Some((module_path, anchor)) => {
                    let mut tag = String::from("<a href=\"/");
                    let _ = write_escaped_html(&mut tag, module_path);
                    if !anchor.is_empty() {
                        tag.push('#');
                        let _ = write_escaped_html(&mut tag, anchor);
                    }
                    tag.push_str("\" data-poster=\"");
                    let _ = write_escaped_html(&mut tag, module_path);
                    tag.push('"');
                    if !title.is_empty() {
                        tag.push_str(" title=\"");
                        let _ = write_escaped_html(&mut tag, &title);
                        tag.push('"');
                    }
                    tag.push('>');
                    Event::InlineHtml(tag.into())
                }
                None => Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                }),
            },
            Event::InlineMath(latex) => {
                Event::InlineHtml(self.create_math(&latex, DisplayMode::Inline).into())
            }
            Event::DisplayMath(latex) => {
                Event::InlineHtml(self.create_math(&latex, DisplayMode::Block).into())
            }
            other => other,
        };
        Some(converted)
    }
}

/// Contains the heading sources for one poster, and renders the poster markdown or a part
/// of it as HTML.
///
/// A part of the poster markdown, such as one block, renders as it does in the whole
/// poster, because the posters contain no link reference definitions.
pub struct PosterRenderer {
    /// The source for each heading anchor.
    heading_sources: HashMap<String, HeadingSource>,
    /// The source module path, for the level 1 heading, or `None` for markdown that is
    /// not a poster.
    module_file: Option<String>,
    /// The kinds of the names in the code blocks.
    pub names: NameKinds,
}

impl PosterRenderer {
    /// Creates the renderer for a poster.
    pub fn new(index: &ProjectIndex, poster: &Poster<'_>) -> PosterRenderer {
        PosterRenderer {
            heading_sources: collect_heading_sources(index, poster),
            module_file: Some(index.module_file(poster.module).to_owned()),
            names: collect_name_kinds(index, poster),
        }
    }

    /// Creates the renderer for markdown that is not a poster, whose headings have no
    /// source.
    pub fn without_sources() -> PosterRenderer {
        PosterRenderer {
            heading_sources: HashMap::new(),
            module_file: None,
            names: NameKinds::default(),
        }
    }

    /// Writes markdown as HTML, with the conversions that `EventConverter` describes.
    pub fn write_html<W: Write>(&self, output: &mut W, markdown: &str) -> fmt::Result {
        let mut converter = EventConverter {
            heading_sources: &self.heading_sources,
            module_file: self.module_file.as_deref(),
            names: &self.names,
            latex_storage: Storage::new(),
            code_block: None,
        };
        let events = Parser::new_ext(markdown, markdown_options())
            .filter_map(|event| converter.convert(event));
        pulldown_cmark::html::write_html_fmt(output, events)
    }
}

/// Writes the poster markdown as an HTML fragment, without the navigation column and the
/// page frame.
pub fn write_poster_html<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    poster: &Poster<'_>,
    markdown: &str,
) -> fmt::Result {
    output.write_str("<article class=\"poster\">\n")?;
    PosterRenderer::new(index, poster).write_html(output, markdown)?;
    output.write_str("</article>\n")
}

/// Returns whether `ancestor` is `module` or a package that contains it.
fn contains_module(index: &ProjectIndex, ancestor: ModuleId, module: ModuleId) -> bool {
    let mut current = Some(module);
    while let Some(candidate) = current {
        if candidate == ancestor {
            return true;
        }
        current = index.module(candidate).parent;
    }
    false
}

/// Writes a summary as escaped plain text for an HTML attribute.
///
/// The text keeps the content of code spans, math and link labels, and drops the markup.
/// A reference link that does not resolve is written as its label.
pub(crate) fn write_plain_summary<W: Write>(output: &mut W, summary: &str) -> fmt::Result {
    let mut accept_link =
        |_: pulldown_cmark::BrokenLink<'_>| Some((CowStr::Borrowed(""), CowStr::Borrowed("")));
    let parser =
        Parser::new_with_broken_link_callback(summary, markdown_options(), Some(&mut accept_link));
    for event in parser {
        match event {
            Event::Text(text)
            | Event::Code(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text) => {
                write_escaped_html(output, &text)?;
            }
            Event::SoftBreak | Event::HardBreak => output.write_char(' ')?,
            _ => {}
        }
    }
    Ok(())
}

/// The change marks for the navigation column on a diff page.
pub struct NavigationChanges<'d> {
    /// The revisions as the user typed them, such as `main...feature`.
    pub range: String,
    /// The change for each changed module in the new revision.
    pub module_changes: HashMap<ModuleId, NavigationChange>,
    /// The removed modules, which have the letter `D`.
    pub removed: Vec<RemovedNavigationEntry<'d>>,
    /// The module path in the old revision for the page of a removed module.
    pub current_removed: Option<&'d str>,
}

/// The change mark for a module that is in the new revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavigationChange {
    /// The change letter: `A`, `M` or `R`.
    pub letter: char,
    /// Whether the poster changed. For a module with the letter `M` or `R`, the name
    /// has the change color if the poster changed, and is gray if only the code changed.
    pub poster_changed: bool,
}

/// A removed module in the navigation column.
pub struct RemovedNavigationEntry<'d> {
    /// The package in the new revision that contained the module in the old revision.
    pub package: ModuleId,
    /// The nearest module before the removed module in the old storyline that is also
    /// in the new revision, or `None` if no module comes before it.
    pub anchor: Option<ModuleId>,
    /// The module name.
    pub name: &'d str,
    /// The module path in the old revision.
    pub path: &'d str,
}

/// Returns the title for a change letter.
fn name_change_letter(letter: char) -> &'static str {
    match letter {
        'A' => "Added",
        'R' => "Moved",
        'D' => "Deleted",
        _ => "Modified",
    }
}

/// Writes a change letter in the navigation tree.
fn write_change_letter<W: Write>(output: &mut W, letter: char) -> fmt::Result {
    let title = name_change_letter(letter);
    write!(
        output,
        "<span class=\"scm\" title=\"{title}\">{letter}</span>"
    )
}

/// Writes the link to a poster in the navigation tree, with its change letter.
fn write_navigation_link<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    module: ModuleId,
    current: Option<ModuleId>,
    changes: Option<&NavigationChanges<'_>>,
) -> fmt::Result {
    output.write_str("<a href=\"/")?;
    write_escaped_html(output, index.module_path(module))?;
    output.write_char('"')?;
    let change = changes.and_then(|changes| changes.module_changes.get(&module));
    let mut classes = Vec::new();
    if current == Some(module) {
        classes.push("current");
    }
    // An added module keeps the default name style.
    match change {
        Some(change) if change.letter == 'A' => {}
        Some(change) if change.poster_changed => classes.push("poster-changed"),
        Some(_) => classes.push("code-changed"),
        None => {}
    }
    if !classes.is_empty() {
        write!(output, " class=\"{}\"", classes.join(" "))?;
    }
    if current == Some(module) {
        output.write_str(" aria-current=\"page\"")?;
    }
    if let Some(summary) = &index.module(module).summary.docstring_summary {
        output.write_str(" title=\"")?;
        write_plain_summary(output, summary)?;
        output.write_char('"')?;
    }
    output.write_char('>')?;
    write_escaped_html(output, index.module_name(module))?;
    output.write_str("</a>")?;
    if let Some(change) = change {
        write_change_letter(output, change.letter)?;
    }
    Ok(())
}

/// Writes the removed modules in `package` that follow `anchor` as navigation tree
/// items.
///
/// With `anchor` set to `None`, the function writes the removed modules that precede all
/// modules in the package.
fn write_removed_modules<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    package: ModuleId,
    anchor: Option<ModuleId>,
    changes: Option<&NavigationChanges<'_>>,
) -> fmt::Result {
    let Some(changes) = changes else {
        return Ok(());
    };
    let contents = index.contents(package);
    for removed in &changes.removed {
        if removed.package != package {
            continue;
        }
        // The anchor of a removed module is in the subtree of the package entry before
        // it, or it is the package or a module before the package.
        let follows = match anchor {
            Some(entry) => removed
                .anchor
                .is_some_and(|module| contains_module(index, entry, module)),
            None => !contents.iter().any(|entry| {
                removed
                    .anchor
                    .is_some_and(|module| contains_module(index, entry.module, module))
            }),
        };
        if !follows {
            continue;
        }
        output.write_str("<li class=\"removed\"><a href=\"/")?;
        write_escaped_html(output, removed.path)?;
        output.write_char('"')?;
        if changes.current_removed == Some(removed.path) {
            output.write_str(" class=\"current\" aria-current=\"page\"")?;
        }
        output.write_str("><del>")?;
        write_escaped_html(output, removed.name)?;
        output.write_str("</del></a>")?;
        write_change_letter(output, 'D')?;
        output.write_str("</li>")?;
    }
    Ok(())
}

/// Writes a package and its modules along the storyline as a navigation tree item.
fn write_navigation_package<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    package: ModuleId,
    current: Option<ModuleId>,
    changes: Option<&NavigationChanges<'_>>,
) -> fmt::Result {
    output.write_str("<li class=\"package\"><details")?;
    let is_open = current.is_none_or(|current| contains_module(index, package, current));
    if is_open {
        output.write_str(" open")?;
    }
    output.write_str("><summary>")?;
    write_navigation_link(output, index, package, current, changes)?;
    output.write_str("</summary><ul>")?;
    write_removed_modules(output, index, package, None, changes)?;
    for entry in index.contents(package) {
        if index.is_package(entry.module) {
            write_navigation_package(output, index, entry.module, current, changes)?;
        } else {
            output.write_str("<li>")?;
            write_navigation_link(output, index, entry.module, current, changes)?;
            output.write_str("</li>")?;
        }
        write_removed_modules(output, index, package, Some(entry.module), changes)?;
    }
    output.write_str("</ul></details></li>")
}

/// Writes the navigation column, which lists the modules in the package tree along the
/// storyline.
///
/// `current` is the module for the page, or `None` for a page without a module in the
/// new revision. On a page without a module, all packages are open.
pub fn write_navigation<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    current: Option<ModuleId>,
    changes: Option<&NavigationChanges<'_>>,
) -> fmt::Result {
    let package_name = index.layout.package.as_str();
    output.write_str("<nav class=\"navigation\" aria-label=\"Modules along the storyline\">\n")?;
    output.write_str(
        "<button class=\"nav-toggle\" aria-expanded=\"false\" aria-controls=\"module-tree\"><span>",
    )?;
    write_escaped_html(output, package_name)?;
    output.write_str("</span><span class=\"toggle-current\"><code>")?;
    let current_name = match (current, changes) {
        (Some(current), _) => index.module_name(current),
        (
            None,
            Some(NavigationChanges {
                current_removed: Some(path),
                ..
            }),
        ) => path.rsplit('.').next().unwrap_or(path),
        (None, _) => "Changes",
    };
    write_escaped_html(output, current_name)?;
    output.write_str("</code></span></button>\n<p class=\"package-name\">")?;
    write_escaped_html(output, package_name)?;
    output.write_str("</p>\n")?;
    if let Some(changes) = changes {
        output.write_str("<p class=\"revision-range\"><a href=\"/\"><code>")?;
        write_escaped_html(output, &changes.range)?;
        output.write_str("</code></a></p>\n")?;
    }
    output.write_str("<ul class=\"tree\" id=\"module-tree\">")?;
    write_navigation_package(output, index, index.top_package(), current, changes)?;
    output.write_str("</ul>\n</nav>\n")
}

/// Writes the start of an HTML page, up to and with the start of the layout.
///
/// `stylesheet` follows the poster stylesheet.
pub fn write_page_start<W: Write>(
    output: &mut W,
    title: &str,
    theme: PageTheme,
    stylesheet: &str,
) -> fmt::Result {
    write!(
        output,
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>",
        theme.attribute()
    )?;
    write_escaped_html(output, title)?;
    write!(
        output,
        " · presmod</title>\n<style>\n{PAGE_STYLESHEET}{stylesheet}</style>\n</head>\n<body>\n<div class=\"layout\">\n"
    )
}

/// Writes the end of an HTML page, after the content in `main`.
pub fn write_page_end<W: Write>(output: &mut W) -> fmt::Result {
    write!(
        output,
        "</main>\n</div>\n{REPORT_BUTTON}\n<script>\n{PAGE_SCRIPT}</script>\n</body>\n</html>\n"
    )
}

/// The button and dialog for `presmod report` in the browser. The button is a small
/// icon that expands to its label on hover.
const REPORT_BUTTON: &str = "<button class=\"report-button\" title=\"Report a problem\">\
     <span aria-hidden=\"true\">⚑</span><span class=\"report-label\">Report a problem</span>\
     </button>\n<dialog class=\"report-dialog\"><form method=\"dialog\">\
     <h2>Report a problem</h2>\
     <p><label>Describe the problem:<br>\
     <textarea name=\"message\" placeholder=\"What did you expect, and what happened?\"></textarea></label></p>\
     <p><label><input type=\"checkbox\" name=\"anonymize\" checked>\
     Anonymize the source files in the archive</label></p>\
     <p><label>Attach screenshots (optional):<br>\
     <input type=\"file\" name=\"file\" accept=\"image/*\" multiple></label></p>\
     <p class=\"report-note\">The archive contains only the files of this page. Check your message and screenshots before sharing.</p>\
     <p class=\"report-error\" role=\"alert\"></p>\
     <div class=\"report-actions\">\
     <button type=\"submit\" class=\"report-download\">Download report</button>\
     <button type=\"button\" class=\"report-cancel\">Cancel</button>\
     </div></form></dialog>\n";

/// Writes the HTML page for a poster, with the navigation column, the stylesheet and the
/// scripts.
pub fn write_page_html<W: Write>(
    output: &mut W,
    index: &ProjectIndex,
    poster: &Poster<'_>,
    markdown: &str,
    theme: PageTheme,
) -> fmt::Result {
    write_page_start(output, index.module_name(poster.module), theme, "")?;
    write_navigation(output, index, Some(poster.module), None)?;
    output.write_str("<main>\n")?;
    write_poster_html(output, index, poster, markdown)?;
    write_page_end(output)
}

/// Writes an HTML page with an error message in place of a poster.
///
/// The page contains the script for the reload, so that the page shows the poster after
/// a change that fixes the error.
pub fn write_error_page_html<W: Write>(output: &mut W, message: &str) -> fmt::Result {
    write!(
        output,
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"auto\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>Error · presmod</title>\n<style>\n{PAGE_STYLESHEET}</style>\n</head>\n<body>\n\
         <main>\n<article class=\"poster\">\n<h1>Error</h1>\n<p>"
    )?;
    write_escaped_html(output, message)?;
    write!(
        output,
        "</p>\n</article>\n</main>\n<script>\n{PAGE_SCRIPT}</script>\n</body>\n</html>\n"
    )
}

#[cfg(test)]
mod tests {
    //! Shows how the poster pages render links, math, code, navigation and summaries.
    use super::{
        EventConverter, NavigationChange, NavigationChanges, PAGE_STYLESHEET, PageTheme,
        PosterRenderer, RemovedNavigationEntry, insert_file_name_kinds, split_poster_link,
        write_error_page_html, write_navigation, write_page_end, write_page_html, write_page_start,
        write_plain_summary, write_poster_html,
    };
    use crate::highlighting::NameKind;
    use crate::highlighting::NameKinds;
    use crate::index::ProjectIndex;
    use crate::markdown::write_poster_markdown;
    use crate::poster_model::Poster;
    use crate::posters::{PosterInputs, create_poster};
    use crate::project_testing::{DEMO_FILES, load_memory_project};
    use crate::rules::Rule;
    use crate::settings::RuleLevels;
    use crate::testing::assert_write_errors_are_returned;
    use crate::violations::ViolationSink;
    use pulldown_cmark::CodeBlockKind;
    use pulldown_cmark::Event;
    use pulldown_cmark::Tag;
    use pulldown_cmark::TagEnd;
    use pulldown_latex::Storage;
    use std::collections::HashMap;

    /// Creates the poster and the poster markdown for a module in a memory project, and
    /// calls `action` with the project index, the poster and the markdown.
    fn with_poster_markdown<Output>(
        files: &[(&str, &str)],
        module_path: &str,
        action: impl FnOnce(&ProjectIndex, &Poster<'_>, &str) -> Output,
    ) -> Output {
        let project = load_memory_project(files);
        let module = project.index.find_module(module_path).unwrap();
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
        let levels = RuleLevels(Rule::ALL.map(Rule::default_level));
        let mut sink = ViolationSink::new(levels, levels);
        let poster = create_poster(&inputs, &mut sink);
        let mut markdown = String::new();
        write_poster_markdown(&mut markdown, &project.index, &poster, &mut sink).unwrap();
        action(&project.index, &poster, &markdown)
    }

    /// Renders the page for a module in a memory project.
    fn render_page(files: &[(&str, &str)], module_path: &str, theme: PageTheme) -> String {
        with_poster_markdown(files, module_path, |index, poster, markdown| {
            let mut page = String::new();
            write_page_html(&mut page, index, poster, markdown, theme).unwrap();
            assert_write_errors_are_returned(|output| {
                write_page_html(output, index, poster, markdown, theme)
            });
            page
        })
    }

    /// `write_error_page_html` returns an error when its output fails to write.
    #[test]
    fn write_errors_in_the_error_page_are_returned() {
        assert_write_errors_are_returned(|output| write_error_page_html(output, "No project."));
    }

    /// `PageTheme::from_parameter` selects the light or dark theme, and any other value selects the system theme.
    #[test]
    fn the_theme_comes_from_the_query_parameter() {
        assert_eq!(PageTheme::from_parameter(Some("light")), PageTheme::Light);
        assert_eq!(PageTheme::from_parameter(Some("dark")), PageTheme::Dark);
        assert_eq!(PageTheme::from_parameter(Some("blue")), PageTheme::Auto);
        assert_eq!(PageTheme::from_parameter(None), PageTheme::Auto);
        assert_eq!(PageTheme::Light.attribute(), "light");
    }

    /// `split_poster_link` splits a link to a poster into its module path and anchor, and returns None for other links.
    #[test]
    fn poster_links_become_page_links() {
        assert_eq!(
            split_poster_link("demo.tokens.md#tokenize"),
            Some(("demo.tokens", "tokenize"))
        );
        assert_eq!(split_poster_link("demo.md"), Some(("demo", "")));
        assert_eq!(split_poster_link("https://example.com/a.md"), None);
        assert_eq!(split_poster_link("#tokenize"), None);
        assert_eq!(split_poster_link(".md"), None);
    }

    /// The page for a module contains its navigation entries, heading sources and highlighted code.
    #[test]
    fn the_page_contains_navigation_entries_and_highlighted_code() {
        let page = render_page(DEMO_FILES, "demo.tokens", PageTheme::Dark);
        assert!(page.contains("<html lang=\"en\" data-theme=\"dark\">"));
        assert!(page.contains("<title>tokens · presmod</title>"));
        assert!(page.contains(
            "<a href=\"/demo.tokens\" class=\"current\" aria-current=\"page\" title=\"Splits text into tokens.\">tokens</a>"
        ));
        assert!(page.contains("<li class=\"package\"><details open><summary><a href=\"/demo\""));
        assert!(page.contains(
            "<h1 data-file=\"src/demo/tokens.py\" data-line=\"1\"><code>tokens</code></h1>"
        ));
        assert!(page.contains(
            "<h3 id=\"tokenize\" class=\"entry\" data-file=\"src/demo/tokens.py\" data-line=\"8\">"
        ));
        assert!(
            page.contains(
                "<h3 id=\"test_words\" data-file=\"tests/test_tokens.py\" data-line=\"8\">"
            )
        );
        assert!(page.contains(
            "<pre class=\"code\"><code class=\"language-python\"><span class=\"kd\">def</span>"
        ));
        assert!(page.contains("new EventSource('/events')"));
    }

    /// The links in a package poster point to the pages of its modules.
    #[test]
    fn package_posters_link_to_module_pages() {
        let page = render_page(DEMO_FILES, "demo", PageTheme::Auto);
        assert!(page.contains("<a href=\"/demo.tokens\" data-poster=\"demo.tokens\">"));
        assert!(page.contains("<a href=\"/demo.tokens#tokenize\" data-poster=\"demo.tokens\">"));
    }

    /// Inline and display math become MathML, and other code blocks are escaped as text.
    #[test]
    fn math_becomes_mathml_and_other_code_is_escaped() {
        let files = [
            ("pyproject.toml", "[project]\nname = \"demo\"\n"),
            (
                "src/demo/__init__.py",
                "r\"\"\"Solves $A x = b$.\n\n$$\nx = A^{-1} b\n$$\n\n```text\n<x>\n```\n\n    indented\n\nSee [the site](https://example.com).\n\"\"\"\n\n__all__ = []\n",
            ),
        ];
        let page = render_page(&files, "demo", PageTheme::Auto);
        assert!(page.contains("<math display=\"inline\">"), "{page}");
        assert!(page.contains("<math display=\"block\">"), "{page}");
        assert!(page.contains(
            "<pre class=\"code\"><code class=\"language-text\">&lt;x&gt;\n</code></pre>"
        ));
        assert!(page.contains("<pre class=\"code\"><code>indented\n</code></pre>"));
        assert!(page.contains("<a href=\"https://example.com\">the site</a>"));
    }

    /// `write_plain_summary` keeps the text of math, code spans and links, and writes a line break as a space.
    #[test]
    fn plain_summaries_keep_the_text_of_math_and_line_breaks() {
        let mut output = String::new();
        write_plain_summary(&mut output, "Solves\n$$x < 1$$ for `x`.").unwrap();
        assert_eq!(output, "Solves x &lt; 1 for x.");
        output.clear();
        write_plain_summary(&mut output, "Uses [the solver].").unwrap();
        assert_eq!(output, "Uses the solver.");
    }

    /// The navigation marks a module with a changed poster differently from a module with only changed code.
    #[test]
    fn changed_module_names_show_whether_the_poster_changed() {
        let project = load_memory_project(DEMO_FILES);
        let index = &project.index;
        let package = index.find_module("demo").unwrap();
        let tokens = index.find_module("demo.tokens").unwrap();
        let module_changes = HashMap::from([
            (
                package,
                NavigationChange {
                    letter: 'A',
                    poster_changed: true,
                },
            ),
            (
                tokens,
                NavigationChange {
                    letter: 'M',
                    poster_changed: false,
                },
            ),
        ]);
        let changes = NavigationChanges {
            range: "HEAD".to_owned(),
            module_changes,
            removed: Vec::new(),
            current_removed: None,
        };
        let mut output = String::new();
        write_navigation(&mut output, index, Some(tokens), Some(&changes)).unwrap();
        assert!(
            output.contains(
                "<a href=\"/demo.tokens\" class=\"current code-changed\" aria-current=\"page\""
            ),
            "{output}"
        );
        assert!(output.contains("<a href=\"/demo\" title="), "{output}");
        let mut output = String::new();
        let mut changes = changes;
        changes
            .module_changes
            .get_mut(&tokens)
            .unwrap()
            .poster_changed = true;
        write_navigation(&mut output, index, None, Some(&changes)).unwrap();
        assert!(
            output.contains("<a href=\"/demo.tokens\" class=\"poster-changed\" title="),
            "{output}"
        );
    }

    /// The navigation lists a subpackage that is not on the path to the page as a closed package item.
    #[test]
    fn closed_subpackages_are_in_the_navigation() {
        let mut files = DEMO_FILES.to_vec();
        files.push(("src/demo/extra/__init__.py", "\"\"\"Extra modules.\"\"\"\n"));
        let page = render_page(&files, "demo.tokens", PageTheme::Auto);
        assert!(page.contains("<li class=\"package\"><details><summary><a href=\"/demo.extra\""));
    }

    /// A poster link keeps its title, and a code block keeps only its text without inline HTML.
    #[test]
    fn poster_links_keep_their_title_and_code_blocks_keep_only_text() {
        let heading_sources = HashMap::new();
        let names = NameKinds::default();
        let mut converter = EventConverter {
            heading_sources: &heading_sources,
            module_file: Some("src/demo/tokens.py"),
            names: &names,
            latex_storage: Storage::new(),
            code_block: None,
        };
        let link = Event::Start(Tag::Link {
            link_type: pulldown_cmark::LinkType::Inline,
            dest_url: "demo.md".into(),
            title: "The package".into(),
            id: "".into(),
        });
        assert_eq!(
            converter.convert(link),
            Some(Event::InlineHtml(
                "<a href=\"/demo\" data-poster=\"demo\" title=\"The package\">".into()
            ))
        );
        let start = Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced("text".into())));
        assert_eq!(converter.convert(start), None);
        assert_eq!(converter.convert(Event::Text("a".into())), None);
        assert_eq!(converter.convert(Event::Html("<b>".into())), None);
        assert_eq!(
            converter.convert(Event::End(TagEnd::CodeBlock)),
            Some(Event::Html(
                "<pre class=\"code\"><code class=\"language-text\">a</code></pre>\n".into()
            ))
        );
    }

    /// `insert_file_name_kinds` records module, class and function kinds for imported names, and leaves other names without a kind.
    #[test]
    fn imported_names_have_the_kind_of_their_target() {
        let mut files = DEMO_FILES.to_vec();
        files.push((
            "src/demo/values.py",
            "LIMIT = 1\n\n\nclass Token:\n    pass\n\n\ndef helper():\n    pass\n",
        ));
        files.push((
            "src/demo/extra.py",
            "import os\nfrom collections import OrderedDict, defaultdict\nfrom demo.tokens import *\nfrom demo.values import LIMIT, Token, helper\nfrom demo import values\n",
        ));
        let project = load_memory_project(&files);
        let module = project.index.find_module("demo.extra").unwrap();
        let mut names = NameKinds::default();
        insert_file_name_kinds(
            &mut names,
            &project.index,
            &project.index.module(module).summary,
        );
        assert_eq!(names.get("os"), Some(NameKind::Module));
        assert_eq!(names.get("values"), Some(NameKind::Module));
        assert_eq!(names.get("OrderedDict"), Some(NameKind::Class));
        assert_eq!(names.get("defaultdict"), None);
        assert_eq!(names.get("Token"), Some(NameKind::Class));
        assert_eq!(names.get("helper"), Some(NameKind::Function));
        assert_eq!(names.get("LIMIT"), None);
        assert_eq!(names.get("tokenize"), None);
    }

    /// A module without a docstring or `__all__` still has a page.
    #[test]
    fn modules_without_a_docstring_or_all_have_a_page() {
        let mut files = DEMO_FILES.to_vec();
        files.push(("src/demo/extra.py", "value = 1\n"));
        let page = render_page(&files, "demo.extra", PageTheme::Auto);
        assert!(
            page.contains("<a href=\"/demo.extra\" class=\"current\" aria-current=\"page\">"),
            "{page}"
        );
    }

    /// A page for a Rust module shows the code blocks with highlighted Rust.
    #[test]
    fn rust_code_blocks_are_highlighted() {
        let files: &[(&str, &str)] = &[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Contains `answer`, which returns a number.\n\n/// Returns 42.\npub fn answer() -> u32 {\n    42\n}\n\n#[cfg(test)]\nmod tests {\n    //! Shows the answer.\n\n    use super::*;\n\n    /// The answer is 42.\n    #[test]\n    fn is_forty_two() {\n        assert_eq!(answer(), 42);\n    }\n}\n",
            ),
        ];
        let page = render_page(files, "demo", PageTheme::Auto);
        assert!(page.contains("<code class=\"language-rust\">"), "{page}");
        assert!(page.contains("<span class=\"kd\">fn</span>"), "{page}");
    }

    /// A `PosterRenderer` adds the source file and line to each heading, and a renderer without sources adds none.
    #[test]
    fn headings_have_sources_only_when_the_renderer_has_a_poster() {
        with_poster_markdown(DEMO_FILES, "demo.tokens", |index, poster, markdown| {
            let mut with_sources = String::new();
            PosterRenderer::new(index, poster)
                .write_html(&mut with_sources, markdown)
                .unwrap();
            assert!(
                with_sources.contains("<h3 id=\"tokenize\" class=\"entry\" data-file=\"src/demo/tokens.py\" data-line=\"8\">"),
                "{with_sources}"
            );
            let mut without_sources = String::new();
            PosterRenderer::without_sources()
                .write_html(&mut without_sources, markdown)
                .unwrap();
            assert!(
                without_sources.contains("<h3 id=\"tokenize\">"),
                "{without_sources}"
            );
            assert!(!without_sources.contains("data-file"), "{without_sources}");
        });
    }

    /// `write_poster_html` writes the poster in an `article` element, without the page frame and the navigation.
    #[test]
    fn poster_fragments_are_articles_without_a_page_frame() {
        with_poster_markdown(DEMO_FILES, "demo.tokens", |index, poster, markdown| {
            let mut fragment = String::new();
            write_poster_html(&mut fragment, index, poster, markdown).unwrap();
            assert!(
                fragment.starts_with("<article class=\"poster\">\n<h1 "),
                "{fragment}"
            );
            assert!(fragment.ends_with("</article>\n"), "{fragment}");
            assert!(!fragment.contains("<nav"), "{fragment}");
            assert!(!fragment.contains("<html"), "{fragment}");
            assert_write_errors_are_returned(|output| {
                write_poster_html(output, index, poster, markdown)
            });
        });
    }

    /// The page start has the theme, the escaped title and the extra stylesheet, and the page end has the script.
    #[test]
    fn page_start_and_page_end_frame_the_content() {
        let mut page = String::new();
        write_page_start(&mut page, "a<b", PageTheme::Light, "p { margin: 0 }\n").unwrap();
        write_page_end(&mut page).unwrap();
        assert!(
            page.starts_with("<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"light\">"),
            "{page}"
        );
        assert!(page.contains("<title>a&lt;b · presmod</title>"), "{page}");
        assert!(
            page.contains(&[PAGE_STYLESHEET, "p { margin: 0 }\n</style>"].concat()),
            "{page}"
        );
        assert!(
            page.contains(
                "<div class=\"layout\">\n</main>\n</div>\n<button class=\"report-button\""
            ),
            "{page}"
        );
        assert!(page.ends_with("</script>\n</body>\n</html>\n"), "{page}");
        assert_write_errors_are_returned(|output| {
            write_page_start(output, "a", PageTheme::Auto, "")
        });
        assert_write_errors_are_returned(write_page_end);
    }

    /// A `RemovedNavigationEntry` is a deleted item in the navigation after its anchor module, or before all modules without an anchor.
    #[test]
    fn removed_modules_are_deleted_items_after_their_anchor() {
        let project = load_memory_project(DEMO_FILES);
        let index = &project.index;
        let package = index.find_module("demo").unwrap();
        let tokens = index.find_module("demo.tokens").unwrap();
        let changes = NavigationChanges {
            range: "HEAD".to_owned(),
            module_changes: HashMap::new(),
            removed: vec![
                RemovedNavigationEntry {
                    package,
                    anchor: Some(tokens),
                    name: "old",
                    path: "demo.old",
                },
                RemovedNavigationEntry {
                    package,
                    anchor: None,
                    name: "first",
                    path: "demo.first",
                },
            ],
            current_removed: Some("demo.old"),
        };
        let mut output = String::new();
        write_navigation(&mut output, index, None, Some(&changes)).unwrap();
        assert!(
            output
                .contains("<ul><li class=\"removed\"><a href=\"/demo.first\"><del>first</del></a>"),
            "{output}"
        );
        assert!(
            output.contains("</a></li><li class=\"removed\"><a href=\"/demo.old\" class=\"current\" aria-current=\"page\"><del>old</del></a><span class=\"scm\" title=\"Deleted\">D</span></li>"),
            "{output}"
        );
        assert!(
            output.contains("<span class=\"toggle-current\"><code>old</code></span>"),
            "{output}"
        );
    }
}
