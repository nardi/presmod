//! Contains `find_identified_items`, which finds the definitions of a module that the
//! demonstrations and the setup code of a test file use.
//!
//! The frontends that do not resolve names in a test file share this comparison, so the
//! module is not in the package of one frontend.

use std::collections::HashMap;

use crate::index::{ModuleId, ProjectIndex};
use crate::poster_model::{DemonstrationsSection, ItemUse};

/// Returns where the demonstrations section uses each item in `module`.
///
/// A demonstration uses an item when its body contains an identifier with the name of
/// the item. The same holds for the items in the code blocks between the demonstrations,
/// such as helper functions and constants. The comparison does not resolve the
/// identifier, so a local variable with the name of an item counts as a use.
pub fn find_identified_items<'i>(
    index: &'i ProjectIndex,
    module: ModuleId,
    section: &DemonstrationsSection<'_>,
) -> HashMap<&'i str, ItemUse> {
    let definitions = &index.module(module).summary.definitions;
    let mut demonstrated: HashMap<&'i str, ItemUse> = HashMap::new();
    for (position, demonstration) in section.demonstrations().enumerate() {
        let position = u16::try_from(position).unwrap_or(u16::MAX);
        for definition in definitions {
            if demonstration.identifiers.contains(&definition.name) {
                demonstrated
                    .entry(&definition.name)
                    .or_default()
                    .demonstrations
                    .push(position);
            }
        }
    }
    if let DemonstrationsSection::TestFile {
        setup_identifiers, ..
    } = section
    {
        for definition in definitions {
            if setup_identifiers.contains(&definition.name) {
                demonstrated
                    .entry(&definition.name)
                    .or_default()
                    .in_setup_code = true;
            }
        }
    }
    demonstrated
}

#[cfg(test)]
mod tests {
    //! Shows which uses of an item `find_identified_items` finds in a test file.
    use super::find_identified_items;
    use crate::frontend::create_demonstrations_section;
    use crate::poster_model::{ItemUse, PosterTestFile};
    use crate::project_testing::load_memory_project;
    use crate::rules::{Rule, RuleLevel};
    use crate::settings::RuleLevels;
    use crate::violations::ViolationSink;

    /// An identifier in a demonstration and an identifier in a helper are separate uses, and
    /// an item without a use has no entry.
    #[test]
    fn uses_are_found_in_demonstrations_and_in_setup_code() {
        let project = load_memory_project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            (
                "src/lib.rs",
                "//! Shapes.\n\npub fn area() {}\npub fn sides() {}\npub fn unused() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    fn helper() {\n        sides();\n    }\n\n    #[test]\n    fn first() {\n        helper();\n    }\n\n    #[test]\n    fn second() {\n        area();\n    }\n}\n",
            ),
        ]);
        let module = project.index.find_module("demo").unwrap();
        let test_file = project.index.test_file(module).unwrap();
        let levels = RuleLevels([RuleLevel::Off; Rule::COUNT]);
        let mut sink = ViolationSink::new(levels, levels);
        let section = create_demonstrations_section(
            PosterTestFile {
                index: test_file,
                source: project.test_source(test_file).unwrap(),
            },
            &mut sink,
        );
        let uses = find_identified_items(&project.index, module, &section);
        assert_eq!(
            uses["area"],
            ItemUse {
                demonstrations: vec![1],
                in_setup_code: false
            }
        );
        assert_eq!(
            uses["sides"],
            ItemUse {
                demonstrations: Vec::new(),
                in_setup_code: true
            }
        );
        assert!(!uses.contains_key("unused"));
    }
}
