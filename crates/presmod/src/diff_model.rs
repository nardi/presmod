//! Contains `PosterContent`, the content of a poster as text, and `Change`, the difference
//! between the old and the new value of an item.
//!
//! The comparison of two posters, the code changes and the diff renderers all use these
//! types. They are in their own module, so that none of these modules imports another one
//! only for the types.

use std::collections::HashMap;

/// A difference between the old and the new value of one item or text.
#[derive(Clone, Debug, PartialEq)]
pub enum Change<T> {
    /// The item is in both revisions with the same content. The value is the new one.
    Unchanged(T),
    /// The item is only in the new revision.
    Added(T),
    /// The item is only in the old revision.
    Removed(T),
    /// The item is in both revisions with a different content.
    Changed { old: T, new: T },
}

impl<T> Change<T> {
    /// Returns the value in the new revision, or the old value for a removed item.
    pub fn latest(&self) -> &T {
        match self {
            Change::Unchanged(value) | Change::Added(value) | Change::Removed(value) => value,
            Change::Changed { new, .. } => new,
        }
    }

    /// Returns whether the item is unchanged.
    pub fn is_unchanged(&self) -> bool {
        matches!(self, Change::Unchanged(_))
    }
}

/// The order of the matched items in a list, such as `__all__`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderChange {
    /// The matched items have the same order in both revisions.
    Unchanged,
    /// The matched items have a different order. The list contains the keys of all
    /// items in the new order.
    Changed(Vec<String>),
}

/// The kind of declaration that an interface entry shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclarationKind {
    /// The signature of a function.
    Signature,
    /// The declaration of a class, an attribute or a type alias.
    Declaration,
    /// The import of a name from another module.
    Import,
}

/// An entry in the public interface, as `presmod diff` compares it.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryContent {
    /// The name in `__all__`.
    pub name: String,
    /// The kind of declaration.
    pub kind: DeclarationKind,
    /// The declaration as Python code, with a line break after each line.
    pub declaration: String,
    /// The cleaned docstring, or an empty text.
    pub docstring: String,
}

/// The test class of a chapter, or the absence of one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChapterIdentity {
    /// The test functions outside a class.
    Untitled,
    /// A test class.
    TestClass { name: String },
}

/// A chapter, as `presmod diff` compares it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChapterContent {
    /// The test class, or `ChapterIdentity::Untitled`.
    pub identity: ChapterIdentity,
    /// The chapter number on the poster.
    pub number: String,
    /// The title, which is empty for `ChapterIdentity::Untitled`.
    pub title: String,
    /// The cleaned introduction, or an empty text.
    pub introduction: String,
}

/// A demonstration, as `presmod diff` compares it.
#[derive(Clone, Debug, PartialEq)]
pub struct DemonstrationContent {
    /// The qualified test name, such as `TestEdgeCases.test_empty_input`.
    pub name: String,
    /// The demonstration number on the poster.
    pub number: String,
    /// The title.
    pub title: String,
    /// The cleaned docstring paragraphs that are not the title, or an empty text.
    pub description: String,
    /// The cleaned docstring, or an empty text, which the rename detection compares.
    pub docstring: String,
    /// The body without the docstring and the indentation.
    pub body: String,
}

/// The parts of a poster that `presmod diff` compares, as text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PosterContent {
    /// The cleaned module docstring, or an empty text.
    pub overview: String,
    /// The entries in `__all__` order.
    pub entries: Vec<EntryContent>,
    /// The cleaned test file docstring, or an empty text.
    pub introduction: String,
    /// The chapters in source order.
    pub chapters: Vec<ChapterContent>,
    /// The demonstrations in source order.
    pub demonstrations: Vec<DemonstrationContent>,
    /// The code in the test file outside the demonstrations, as one text.
    pub helper_code: String,
    /// The indexes in the demonstration order of the demonstrations that refer to each
    /// defined name in `__all__`.
    pub references: HashMap<String, Vec<u16>>,
}

/// A change to a demonstration, with the old test name for a renamed test.
#[derive(Clone, Debug, PartialEq)]
pub struct DemonstrationChange {
    /// The qualified test name in the old revision, if it differs from the new name.
    pub renamed_from: Option<String>,
    /// The change to the content.
    pub change: Change<DemonstrationContent>,
}

#[cfg(test)]
mod tests {
    //! Shows how a change gives access to its latest value and how poster content is compared.
    use super::{
        Change, ChapterContent, ChapterIdentity, DeclarationKind, DemonstrationChange,
        DemonstrationContent, EntryContent, OrderChange, PosterContent,
    };
    use crate::diff::PosterDiff;

    /// The latest value of a change is the new value, or the old value for a removed item.
    #[test]
    fn the_latest_value_is_the_new_value_if_there_is_one() {
        assert_eq!(Change::Unchanged(1).latest(), &1);
        assert_eq!(Change::Added(2).latest(), &2);
        assert_eq!(Change::Removed(3).latest(), &3);
        assert_eq!(Change::Changed { old: 4, new: 5 }.latest(), &5);
        assert!(Change::Unchanged(1).is_unchanged());
        assert!(!Change::Added(1).is_unchanged());
    }

    /// Returns an entry that has the name and the kind, and the same text otherwise.
    fn create_entry(name: &str, kind: DeclarationKind) -> EntryContent {
        EntryContent {
            name: name.to_owned(),
            kind,
            declaration: format!("def {name}(): ...\n"),
            docstring: String::new(),
        }
    }

    /// Returns a demonstration that has the name, and the same text otherwise.
    fn create_demonstration(name: &str) -> DemonstrationContent {
        DemonstrationContent {
            name: name.to_owned(),
            number: "1.1".to_owned(),
            title: "Words become tokens.".to_owned(),
            description: String::new(),
            docstring: "Words become tokens.".to_owned(),
            body: "assert True\n".to_owned(),
        }
    }

    /// Entries in a different order are unchanged, and the order change lists the new order.
    #[test]
    fn swapped_entries_have_an_order_change_and_no_content_change() {
        let entries = vec![
            create_entry("first", DeclarationKind::Signature),
            create_entry("second", DeclarationKind::Import),
        ];
        let swapped: Vec<EntryContent> = entries.iter().rev().cloned().collect();
        let old = PosterContent {
            entries,
            ..PosterContent::default()
        };
        let new = PosterContent {
            entries: swapped,
            ..PosterContent::default()
        };
        let diff = PosterDiff::new(old.clone(), new);
        assert!(diff.entries.iter().all(Change::is_unchanged));
        assert_eq!(
            diff.entry_order,
            OrderChange::Changed(vec!["second".to_owned(), "first".to_owned()])
        );
        let same = PosterDiff::new(old.clone(), old);
        assert_eq!(same.entry_order, OrderChange::Unchanged);
    }

    /// An entry keeps its declaration kind when its declaration text changes.
    #[test]
    fn a_changed_entry_has_the_declaration_kind_of_the_new_entry() {
        let old = create_entry("run", DeclarationKind::Declaration);
        let mut new = create_entry("run", DeclarationKind::Signature);
        new.declaration = "def run(text): ...\n".to_owned();
        let diff = PosterDiff::new(
            PosterContent {
                entries: vec![old],
                ..PosterContent::default()
            },
            PosterContent {
                entries: vec![new],
                ..PosterContent::default()
            },
        );
        assert!(matches!(
            &diff.entries[0],
            Change::Changed { old, new }
                if old.kind == DeclarationKind::Declaration
                    && new.kind == DeclarationKind::Signature
                    && old.declaration != new.declaration
        ));
    }

    /// Chapters match by identity, so a changed title of a test class is a change of that chapter only.
    #[test]
    fn chapters_match_by_their_identity() {
        let untitled = ChapterContent {
            identity: ChapterIdentity::Untitled,
            number: "1".to_owned(),
            title: String::new(),
            introduction: String::new(),
        };
        let test_class = ChapterContent {
            identity: ChapterIdentity::TestClass {
                name: "TestEdgeCases".to_owned(),
            },
            number: "2".to_owned(),
            title: "Edge cases".to_owned(),
            introduction: String::new(),
        };
        let renamed_class = ChapterContent {
            title: "Unusual input".to_owned(),
            ..test_class.clone()
        };
        let diff = PosterDiff::new(
            PosterContent {
                chapters: vec![untitled.clone(), test_class],
                ..PosterContent::default()
            },
            PosterContent {
                chapters: vec![untitled.clone(), renamed_class.clone()],
                ..PosterContent::default()
            },
        );
        assert_eq!(diff.chapters[0], Change::Unchanged(untitled));
        assert!(matches!(
            &diff.chapters[1],
            Change::Changed { new, .. } if *new == renamed_class
        ));
    }

    /// A test with a new name and the same docstring and body is a renamed demonstration.
    #[test]
    fn a_renamed_demonstration_keeps_its_old_name() {
        let diff = PosterDiff::new(
            PosterContent {
                demonstrations: vec![create_demonstration("test_words")],
                ..PosterContent::default()
            },
            PosterContent {
                demonstrations: vec![create_demonstration("test_tokens")],
                ..PosterContent::default()
            },
        );
        let expected = DemonstrationChange {
            renamed_from: Some("test_words".to_owned()),
            change: Change::Unchanged(create_demonstration("test_tokens")),
        };
        assert_eq!(diff.demonstrations, vec![expected]);
        assert!(!diff.is_empty());
    }
}
