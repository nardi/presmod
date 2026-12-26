//! Contains `ImportSummary`, one name that an import statement binds, and `ImportGraph`
//! and `order_by_dependencies`, which create the storyline from the imports and remove
//! dependencies in import cycles.
//!
//! The storyline needs only the imports, so it is created from the file summaries and
//! does not need the syntax trees. The frontends create the summaries.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

/// The place of an import statement in its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportLocation {
    /// The import runs when Python imports the module.
    ModuleLevel,
    /// The import is in an `if TYPE_CHECKING:` block.
    TypeChecking,
    /// The import is inside a function.
    Function,
    /// The import is in a chapter of a Rust `tests` module. The import rules check it,
    /// but it binds no name in the namespace of the test file.
    Chapter,
}

/// The name that an import binds and the object that it binds the name to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportBinding {
    /// `import a.b` binds `a` to the module `a`, and `import a.b as c` binds `c` to `a.b`.
    Module {
        /// The imported module, such as `a.b`.
        module: String,
        /// The bound name.
        bound_name: String,
        /// The module that the name refers to.
        bound_module: String,
    },
    /// `from m import n as a` binds `a` to the attribute or submodule `n` in `m`.
    Name {
        /// The module after `from`, as an absolute path.
        module: String,
        /// The imported name.
        name: String,
        /// The bound name.
        bound_name: String,
    },
    /// `from m import *` binds the names in the `__all__` of `m`.
    Star {
        /// The module after `from`, as an absolute path.
        module: String,
    },
}

impl ImportBinding {
    /// Returns the bound name, or `None` for a star import.
    pub fn bound_name(&self) -> Option<&str> {
        match self {
            ImportBinding::Module { bound_name, .. } | ImportBinding::Name { bound_name, .. } => {
                Some(bound_name)
            }
            ImportBinding::Star { .. } => None,
        }
    }
}

/// Which file in a logical source module contains an import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModuleFile {
    /// The primary module file, such as `tokens.py` or `_native.pyx`.
    Primary,
    /// The companion file at this position in `SourceModuleFile::companions`, such as a
    /// `.pxd` or `.pyi` file.
    Companion(u16),
}

/// One name that an import statement binds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    /// The bound name and its target.
    pub binding: ImportBinding,
    /// The place of the import statement.
    pub location: ImportLocation,
    /// Whether the interface uses the bound name. `summarize_file` sets this field.
    pub used_by_interface: bool,
    /// Whether the import is a Cython `cimport` or `cython.cimports` statement.
    pub cimport: bool,
    /// Which file in the logical module contains the import.
    pub file: ModuleFile,
    /// The line of the import statement, counted from 1.
    pub line: u32,
}

/// Marks each import whose bound name is in `__all__` or in `declaration_names`.
///
/// An import inside a function is never used by the interface. A star import at module
/// level counts as used, because its names are not known from the file alone.
pub fn mark_interface_imports(
    imports: &mut [ImportSummary],
    all_items: &HashSet<&str>,
    declaration_names: &HashSet<String>,
) {
    for import in imports {
        import.used_by_interface = import.location != ImportLocation::Function
            && match import.binding.bound_name() {
                Some(name) => all_items.contains(name) || declaration_names.contains(name),
                None => true,
            };
    }
}

/// A dependency between two units in a package, from the imports that create it.
#[derive(Clone, Copy, Debug, Default)]
struct DependencyKind {
    /// Whether the interface uses at least one of the imports.
    used_by_interface: bool,
    /// Whether all imports are in `if TYPE_CHECKING:` blocks.
    only_type_checking: bool,
}

/// The dependencies between the units in one package. A unit is a module or a subpackage.
pub struct ImportGraph {
    /// The number of units.
    unit_count: usize,
    /// The dependencies, from the dependent unit to the units that it depends on.
    dependencies: BTreeMap<(usize, usize), DependencyKind>,
}

/// An import from one unit in a package to another.
#[derive(Clone, Copy, Debug)]
pub struct UnitImport {
    /// The unit that contains the import.
    pub dependent: usize,
    /// The unit that the import refers to.
    pub dependency: usize,
    /// The place of the import statement.
    pub location: ImportLocation,
    /// Whether the interface uses the import.
    pub used_by_interface: bool,
}

/// A position in the order that `order_by_dependencies` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderedUnit {
    /// A unit with its own position.
    Single(usize),
    /// Units in an import cycle that remains after the removal steps, in name order.
    Cycle(Vec<usize>),
}

impl ImportGraph {
    /// Creates the graph from the imports between units.
    pub fn new(unit_count: usize, imports: impl IntoIterator<Item = UnitImport>) -> ImportGraph {
        let mut dependencies: BTreeMap<(usize, usize), DependencyKind> = BTreeMap::new();
        for import in imports {
            if import.dependent == import.dependency {
                continue;
            }
            let type_checking = import.location == ImportLocation::TypeChecking;
            dependencies
                .entry((import.dependent, import.dependency))
                .and_modify(|kind| {
                    kind.used_by_interface |= import.used_by_interface;
                    kind.only_type_checking &= type_checking;
                })
                .or_insert(DependencyKind {
                    used_by_interface: import.used_by_interface,
                    only_type_checking: type_checking,
                });
        }
        ImportGraph {
            unit_count,
            dependencies,
        }
    }

    /// Returns the strongly connected components with more than one unit.
    fn find_cycles(&self) -> Vec<Vec<usize>> {
        let mut successors = vec![Vec::new(); self.unit_count];
        for (dependent, dependency) in self.dependencies.keys() {
            successors[*dependent].push(*dependency);
        }
        find_strongly_connected_components(&successors)
            .into_iter()
            .filter(|component| component.len() > 1)
            .collect()
    }

    /// Removes the dependencies inside cycles for which `removable` returns true.
    fn remove_cycle_dependencies(&mut self, removable: impl Fn(DependencyKind) -> bool) {
        let mut component_of = vec![usize::MAX; self.unit_count];
        for (index, component) in self.find_cycles().into_iter().enumerate() {
            for unit in component {
                component_of[unit] = index;
            }
        }
        self.dependencies.retain(|(dependent, dependency), kind| {
            let in_cycle = component_of[*dependent] != usize::MAX
                && component_of[*dependent] == component_of[*dependency];
            !(in_cycle && removable(*kind))
        });
    }
}

/// Returns the units in topological order, with the dependencies before the dependents.
///
/// The function first removes dependencies inside import cycles, in the two steps that
/// the convention describes. A cycle that remains takes one position. When several
/// positions can come next, the one with the smallest `names` entry comes first.
pub fn order_by_dependencies(mut graph: ImportGraph, names: &[&str]) -> Vec<OrderedUnit> {
    graph.remove_cycle_dependencies(|kind| !kind.used_by_interface);
    graph.remove_cycle_dependencies(|kind| kind.only_type_checking);
    let cycles = graph.find_cycles();
    // Each unit belongs to one group: its own, or the group of its cycle.
    let mut group_of: Vec<usize> = (0..graph.unit_count).collect();
    let mut groups: Vec<OrderedUnit> = (0..graph.unit_count).map(OrderedUnit::Single).collect();
    for mut cycle in cycles {
        cycle.sort_by_key(|unit| names[*unit]);
        let group = cycle[0];
        for unit in &cycle {
            group_of[*unit] = group;
        }
        groups[group] = OrderedUnit::Cycle(cycle);
    }
    let mut remaining_dependencies = vec![0usize; graph.unit_count];
    let mut dependents: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); graph.unit_count];
    for (dependent, dependency) in graph.dependencies.keys() {
        let (dependent, dependency) = (group_of[*dependent], group_of[*dependency]);
        if dependent != dependency && dependents[dependency].insert(dependent) {
            remaining_dependencies[dependent] += 1;
        }
    }
    let mut ready: BTreeSet<(&str, usize)> = (0..graph.unit_count)
        .filter(|unit| group_of[*unit] == *unit && remaining_dependencies[*unit] == 0)
        .map(|unit| (names[unit], unit))
        .collect();
    let mut order = Vec::with_capacity(graph.unit_count);
    while let Some((_, group)) = ready.pop_first() {
        for dependent in &dependents[group] {
            remaining_dependencies[*dependent] -= 1;
            if remaining_dependencies[*dependent] == 0 {
                ready.insert((names[*dependent], *dependent));
            }
        }
        order.push(std::mem::replace(
            &mut groups[group],
            OrderedUnit::Single(group),
        ));
    }
    order
}

/// Returns the strongly connected components of a graph, with Tarjan's algorithm.
fn find_strongly_connected_components(successors: &[Vec<usize>]) -> Vec<Vec<usize>> {
    /// The state of Tarjan's algorithm.
    struct Search<'g> {
        successors: &'g [Vec<usize>],
        indexes: Vec<usize>,
        low_links: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        next_index: usize,
        components: Vec<Vec<usize>>,
    }

    impl Search<'_> {
        /// Visits `unit` and the units that it can reach.
        fn visit(&mut self, unit: usize) {
            self.indexes[unit] = self.next_index;
            self.low_links[unit] = self.next_index;
            self.next_index += 1;
            self.stack.push(unit);
            self.on_stack[unit] = true;
            for &successor in &self.successors[unit] {
                if self.indexes[successor] == usize::MAX {
                    self.visit(successor);
                    self.low_links[unit] = self.low_links[unit].min(self.low_links[successor]);
                } else if self.on_stack[successor] {
                    self.low_links[unit] = self.low_links[unit].min(self.indexes[successor]);
                }
            }
            if self.low_links[unit] == self.indexes[unit] {
                let mut component = Vec::new();
                while let Some(member) = self.stack.pop() {
                    self.on_stack[member] = false;
                    component.push(member);
                    if member == unit {
                        break;
                    }
                }
                self.components.push(component);
            }
        }
    }

    let count = successors.len();
    let mut search = Search {
        successors,
        indexes: vec![usize::MAX; count],
        low_links: vec![0; count],
        on_stack: vec![false; count],
        stack: Vec::new(),
        next_index: 0,
        components: Vec::new(),
    };
    for unit in 0..count {
        if search.indexes[unit] == usize::MAX {
            search.visit(unit);
        }
    }
    search.components
}

#[cfg(test)]
mod tests {
    //! Shows how imports are bound, located, and ordered by their dependencies.
    use super::{
        ImportBinding, ImportGraph, ImportLocation, ImportSummary, ModuleFile, OrderedUnit,
        UnitImport, mark_interface_imports, order_by_dependencies,
    };
    use std::collections::HashSet;

    fn unit_import(
        dependent: usize,
        dependency: usize,
        location: ImportLocation,
        used_by_interface: bool,
    ) -> UnitImport {
        UnitImport {
            dependent,
            dependency,
            location,
            used_by_interface,
        }
    }

    /// Returns an import of `name` from `module` at `location`.
    fn name_import(name: &str, location: ImportLocation) -> ImportSummary {
        ImportSummary {
            binding: ImportBinding::Name {
                module: "m".to_owned(),
                name: name.to_owned(),
                bound_name: name.to_owned(),
            },
            location,
            used_by_interface: false,
            cimport: false,
            file: ModuleFile::Primary,
            line: 1,
        }
    }

    /// The imports that the interface uses are marked, and the other imports are not.
    #[test]
    fn interface_imports_are_marked() {
        let mut found = vec![
            name_import("b", ImportLocation::ModuleLevel),
            name_import("c", ImportLocation::ModuleLevel),
            name_import("d", ImportLocation::ModuleLevel),
            ImportSummary {
                binding: ImportBinding::Star {
                    module: "e".to_owned(),
                },
                location: ImportLocation::ModuleLevel,
                used_by_interface: false,
                cimport: false,
                file: ModuleFile::Primary,
                line: 2,
            },
            name_import("b", ImportLocation::Function),
        ];
        assert_eq!(found[0].file, ModuleFile::Primary);
        assert_ne!(ModuleFile::Primary, ModuleFile::Companion(0));
        let all_items = HashSet::from(["b"]);
        let declaration_names = HashSet::from(["c".to_owned()]);
        mark_interface_imports(&mut found, &all_items, &declaration_names);
        let used: Vec<bool> = found
            .iter()
            .map(|import| import.used_by_interface)
            .collect();
        assert_eq!(used, [true, true, false, true, false]);
    }

    /// A unit comes after the units that it imports.
    #[test]
    fn dependencies_come_before_dependents() {
        // `parse` imports `tokens`, and `evaluate` imports `parse`.
        let graph = ImportGraph::new(
            3,
            [
                unit_import(1, 0, ImportLocation::ModuleLevel, true),
                unit_import(2, 1, ImportLocation::ModuleLevel, false),
                unit_import(2, 2, ImportLocation::ModuleLevel, false),
            ],
        );
        let order = order_by_dependencies(graph, &["tokens", "parse", "evaluate"]);
        assert_eq!(
            order,
            [
                OrderedUnit::Single(0),
                OrderedUnit::Single(1),
                OrderedUnit::Single(2)
            ]
        );
    }

    /// Units without dependencies between them are ordered by name.
    #[test]
    fn independent_units_are_in_name_order() {
        let graph = ImportGraph::new(3, []);
        let order = order_by_dependencies(graph, &["c", "_a", "b"]);
        assert_eq!(
            order,
            [
                OrderedUnit::Single(1),
                OrderedUnit::Single(2),
                OrderedUnit::Single(0)
            ]
        );
    }

    /// An import that the interface does not use is removed first, which breaks a cycle.
    #[test]
    fn the_first_step_removes_imports_that_the_interface_does_not_use() {
        // `_profile` (0) imports `_context` (1) only for methods, and `_context` imports
        // `_profile` for its annotations.
        let graph = ImportGraph::new(
            2,
            [
                unit_import(0, 1, ImportLocation::ModuleLevel, false),
                unit_import(1, 0, ImportLocation::TypeChecking, true),
            ],
        );
        let order = order_by_dependencies(graph, &["_profile", "_context"]);
        assert_eq!(order, [OrderedUnit::Single(0), OrderedUnit::Single(1)]);
    }

    /// Type checking imports are removed when the remaining imports still form a cycle.
    #[test]
    fn the_second_step_removes_type_checking_imports() {
        let graph = ImportGraph::new(
            2,
            [
                unit_import(0, 1, ImportLocation::ModuleLevel, true),
                unit_import(1, 0, ImportLocation::TypeChecking, true),
                unit_import(1, 0, ImportLocation::TypeChecking, false),
            ],
        );
        let order = order_by_dependencies(graph, &["a", "b"]);
        assert_eq!(order, [OrderedUnit::Single(1), OrderedUnit::Single(0)]);
    }

    /// A cycle that remains is placed as one unit in the order.
    #[test]
    fn a_remaining_cycle_takes_one_position() {
        let graph = ImportGraph::new(
            4,
            [
                unit_import(0, 1, ImportLocation::ModuleLevel, true),
                unit_import(1, 0, ImportLocation::ModuleLevel, true),
                unit_import(1, 0, ImportLocation::TypeChecking, true),
                unit_import(0, 2, ImportLocation::ModuleLevel, false),
                unit_import(3, 1, ImportLocation::ModuleLevel, false),
            ],
        );
        let order = order_by_dependencies(graph, &["y", "x", "z", "a"]);
        assert_eq!(
            order,
            [
                OrderedUnit::Single(2),
                OrderedUnit::Cycle(vec![1, 0]),
                OrderedUnit::Single(3)
            ]
        );
    }
}
