//! Measures `presmod check` and `presmod show --print` on a generated Python project, Rust
//! crate, C/C++ project and TypeScript project, and fails when a command is slower than
//! its target.
//!
//! The generated Python project has the size of a typical package. It contains a top-level
//! package with 7 subpackages, 63 private modules and one test file for each module, so
//! 134 Python files with about 800 kB of code. The generated Rust crate has 7 subpackages
//! with 63 public modules. It contains 71 Rust files with about 530 kB of code, and the
//! tests of each module are at the end of its file. The generated C/C++ project has 7
//! packages with 63 modules. Each module has a header, an implementation file and a test
//! file, so the project has 189 files. The generated TypeScript project has 7 directories
//! with 63 modules and one test file next to each module, so 126 files. Each measurement runs the release
//! binary with a warm cache and takes the median time over several runs, so that one slow
//! run does not fail the benchmark.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// The number of subpackages in the generated project.
const SUBPACKAGE_COUNT: usize = 7;

/// The number of modules in each subpackage.
const MODULE_COUNT: usize = 9;

/// The number of functions in each module.
const FUNCTION_COUNT: usize = 9;

/// The number of measured runs for each command.
const RUN_COUNT: usize = 21;

/// The target for the median time of `presmod check`.
const CHECK_TARGET: Duration = Duration::from_millis(100);

/// The target for the median time of `presmod show --print` for one module.
const SHOW_TARGET: Duration = Duration::from_millis(50);

/// Returns the name of a subpackage.
fn create_subpackage_name(subpackage: usize) -> String {
    format!("part_{subpackage}")
}

/// Returns the name of a module without its leading underscore.
fn create_module_name(module: usize) -> String {
    format!("module_{module}")
}

/// Returns the source of one private module.
///
/// Each module imports a function from the previous module in its subpackage, so that the
/// storyline and the references have work to do.
fn create_module_source(subpackage: usize, module: usize) -> String {
    let mut source = String::new();
    let names: Vec<String> = (0..FUNCTION_COUNT)
        .map(|function| format!("compute_{module}_{function}"))
        .collect();
    writeln!(
        source,
        "\"\"\"Computations for step {module} in part {subpackage}.\n\n\
         The functions in this module transform a list of numbers. Each function returns a\n\
         new list and does not change its argument.\n\"\"\"\n"
    )
    .unwrap();
    if module > 0 {
        writeln!(
            source,
            "from ._{} import compute_{}_0\n",
            create_module_name(module - 1),
            module - 1
        )
        .unwrap();
    }
    let quoted: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
    writeln!(
        source,
        "__all__ = [{}, \"Accumulator{module}\"]\n",
        quoted.join(", ")
    )
    .unwrap();
    for (function, name) in names.iter().enumerate() {
        writeln!(
            source,
            "\ndef {name}(values: list[float], scale: float = {function}.0) -> list[float]:\n    \
             \"\"\"Scale each value and add its position.\n\n    \
             The result has the same length as `values`. See [`Accumulator{module}`] for a\n    \
             variant that keeps a running total. The scale is $s = {function}$ by default.\n\n    \
             Args:\n        values: The input numbers.\n        scale: The factor for each value.\n    \
             \"\"\"\n    \
             result = []\n    \
             for index, value in enumerate(values):\n        \
             if value < 0:\n            \
             result.append(-value * scale + index)\n        \
             elif value == 0:\n            \
             result.append(float(index))\n        \
             else:\n            \
             result.append(value * scale + index)\n    \
             return result\n"
        )
        .unwrap();
    }
    let previous = if module > 0 {
        format!("compute_{}_0(self.values)", module - 1)
    } else {
        "list(self.values)".to_string()
    };
    writeln!(
        source,
        "\nclass Accumulator{module}:\n    \
         \"\"\"A running total over the values that `add` received.\n\n    \
         The total starts at zero. Use [`compute_{module}_0`] to scale the values first.\n    \
         \"\"\"\n\n    \
         def __init__(self) -> None:\n        \
         self.values: list[float] = []\n\n    \
         def add(self, value: float) -> None:\n        \
         \"\"\"Add `value` to the total.\"\"\"\n        \
         self.values.append(value)\n\n    \
         def total(self) -> float:\n        \
         \"\"\"Return the sum of the scaled values.\"\"\"\n        \
         return sum({previous})"
    )
    .unwrap();
    source
}

/// Returns the source of the test file for one module.
fn create_test_source(subpackage: usize, module: usize) -> String {
    let package = format!("bench.{}", create_subpackage_name(subpackage));
    let mut source = String::new();
    writeln!(
        source,
        "\"\"\"Step {module} in part {subpackage}.\n\n\
         The tests show how the functions scale a list and how the accumulator adds values.\n\
         \"\"\"\n\n\
         from {package} import Accumulator{module}"
    )
    .unwrap();
    for function in 0..FUNCTION_COUNT {
        writeln!(source, "from {package} import compute_{module}_{function}").unwrap();
    }
    for function in 0..FUNCTION_COUNT {
        writeln!(
            source,
            "\n\nclass TestCompute{function}:\n    \
             \"\"\"Scaling with `compute_{module}_{function}`.\n\n    \
             Each case passes a short list and checks each value of the result.\n    \
             \"\"\"\n\n    \
             def test_positive_values(self):\n        \
             \"\"\"A positive value is scaled and moved by its position.\"\"\"\n        \
             result = compute_{module}_{function}([1.0, 2.0, 3.0], scale=2.0)\n        \
             assert result == [2.0, 5.0, 8.0]\n\n    \
             def test_negative_values(self):\n        \
             \"\"\"A negative value changes its sign before it is scaled.\"\"\"\n        \
             result = compute_{module}_{function}([-1.0, -2.0], scale=2.0)\n        \
             assert result == [2.0, 5.0]\n\n    \
             def test_zero(self):\n        \
             \"\"\"A zero becomes its position.\"\"\"\n        \
             assert compute_{module}_{function}([0.0, 0.0]) == [0.0, 1.0]"
        )
        .unwrap();
    }
    writeln!(
        source,
        "\n\nclass TestAccumulator:\n    \
         \"\"\"Running totals with `Accumulator{module}`.\"\"\"\n\n    \
         def test_total(self):\n        \
         \"\"\"The total is the sum of the values.\"\"\"\n        \
         accumulator = Accumulator{module}()\n        \
         accumulator.add(1.0)\n        \
         assert accumulator.total() >= 0.0"
    )
    .unwrap();
    source
}

/// Writes the generated project to `root`.
fn write_project(root: &Path) {
    let package = root.join("src/bench");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        root.join("pyproject.toml"),
        "[project]\nname = \"bench\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let mut top_imports = String::from("\"\"\"A generated package for the benchmark.\"\"\"\n\n");
    let mut top_names = Vec::new();
    for subpackage in 0..SUBPACKAGE_COUNT {
        let subpackage_name = create_subpackage_name(subpackage);
        let directory = package.join(&subpackage_name);
        let test_directory = root.join("tests").join(&subpackage_name);
        fs::create_dir_all(&directory).unwrap();
        fs::create_dir_all(&test_directory).unwrap();
        writeln!(top_imports, "from . import {subpackage_name}").unwrap();
        top_names.push(format!("\"{subpackage_name}\""));
        let mut imports = format!("\"\"\"Part {subpackage} of the computation.\"\"\"\n\n");
        let mut names = Vec::new();
        for module in 0..MODULE_COUNT {
            let module_name = create_module_name(module);
            fs::write(
                directory.join(format!("_{module_name}.py")),
                create_module_source(subpackage, module),
            )
            .unwrap();
            fs::write(
                test_directory.join(format!("test_{module_name}.py")),
                create_test_source(subpackage, module),
            )
            .unwrap();
            writeln!(imports, "from ._{module_name} import *").unwrap();
            names.push(format!("\"Accumulator{module}\""));
            for function in 0..FUNCTION_COUNT {
                names.push(format!("\"compute_{module}_{function}\""));
            }
        }
        writeln!(imports, "\n__all__ = [{}]", names.join(", ")).unwrap();
        fs::write(directory.join("__init__.py"), imports).unwrap();
    }
    writeln!(top_imports, "\n__all__ = [{}]", top_names.join(", ")).unwrap();
    fs::write(package.join("__init__.py"), top_imports).unwrap();
}

/// Appends `line` and a newline to `source`.
fn push_line(source: &mut String, line: &str) {
    source.push_str(line);
    source.push('\n');
}

/// Returns the source of `lib.rs` for the generated Rust crate.
fn create_rust_lib_source() -> String {
    let mut source = String::from(
        "//! A generated crate for the benchmark.\n//!\n//! It contains one module for each part of the computation.\n\n",
    );
    for subpackage in 0..SUBPACKAGE_COUNT {
        push_line(
            &mut source,
            &format!("pub mod {};", create_subpackage_name(subpackage)),
        );
    }
    source
}

/// Returns the source of the module file `part_N.rs` for one subpackage.
fn create_rust_part_source(subpackage: usize) -> String {
    let mut source = format!(
        "//! Part {subpackage} of the computation.\n//!\n//! Each module in this part contains one step of the computation.\n\n"
    );
    for module in 0..MODULE_COUNT {
        push_line(
            &mut source,
            &format!("pub mod {};", create_module_name(module)),
        );
    }
    source
}

/// Appends one public function to `source`.
///
/// The last function of a module after the first calls the function that the previous module
/// defines, so that the import is used.
fn push_rust_function(source: &mut String, module: usize, function: usize) {
    let name = format!("compute_{module}_{function}");
    if module > 0 && function + 1 == FUNCTION_COUNT {
        push_line(
            source,
            "/// Adds one to each value that the previous step computes.",
        );
        push_line(
            source,
            &format!("pub fn {name}(values: &[f64]) -> Vec<f64> {{"),
        );
        push_line(
            source,
            &format!(
                "    compute_{}_0(values).iter().map(|value| value + 1.0).collect()",
                module - 1
            ),
        );
        push_line(source, "}");
        return;
    }
    push_line(source, "/// Scales each value and adds its position.");
    push_line(
        source,
        &format!("pub fn {name}(values: &[f64]) -> Vec<f64> {{"),
    );
    push_line(source, &format!("    let scale = {function}.0;"));
    push_line(
        source,
        "    let mut result = Vec::with_capacity(values.len());",
    );
    push_line(
        source,
        "    for (index, value) in values.iter().enumerate() {",
    );
    push_line(source, "        let position = index as f64;");
    push_line(source, "        if *value < 0.0 {");
    push_line(
        source,
        "            result.push(-*value * scale + position);",
    );
    push_line(source, "        } else if *value == 0.0 {");
    push_line(source, "            result.push(position);");
    push_line(source, "        } else {");
    push_line(
        source,
        "            result.push(*value * scale + position);",
    );
    push_line(source, "        }");
    push_line(source, "    }");
    push_line(source, "    result");
    push_line(source, "}");
}

/// Appends the test chapter for one public function to `source`.
fn push_rust_test_chapter(source: &mut String, module: usize, function: usize) {
    let name = format!("compute_{module}_{function}");
    push_line(source, "");
    push_line(source, &format!("    /// Tests for `{name}`."));
    push_line(source, &format!("    mod {name}_tests {{"));
    push_line(source, "        use super::*;");
    push_line(source, "");
    push_line(
        source,
        "        /// The result has the length of the input.",
    );
    push_line(source, "        #[test]");
    push_line(source, "        fn keeps_length() {");
    push_line(
        source,
        &format!("            assert_eq!({name}(&[-1.0, 0.0, 2.0]).len(), 3);"),
    );
    push_line(source, "        }");
    push_line(source, "");
    push_line(source, "        /// An empty input gives an empty result.");
    push_line(source, "        #[test]");
    push_line(source, "        fn handles_empty_input() {");
    push_line(
        source,
        &format!("            assert!({name}(&[]).is_empty());"),
    );
    push_line(source, "        }");
    push_line(source, "    }");
}

/// Returns the source of one Rust module file.
///
/// Each module after the first imports a function from the previous module.
fn create_rust_module_source(subpackage: usize, module: usize) -> String {
    let mut source = String::new();
    push_line(
        &mut source,
        &format!("//! Computations for step {module} in part {subpackage}."),
    );
    push_line(&mut source, "//!");
    push_line(
        &mut source,
        "//! The functions in this module transform a slice of numbers. Each function returns a",
    );
    push_line(
        &mut source,
        "//! new vector and does not change its argument.",
    );
    push_line(&mut source, "");
    if module > 0 {
        push_line(
            &mut source,
            &format!(
                "use crate::{}::{}::compute_{}_0;",
                create_subpackage_name(subpackage),
                create_module_name(module - 1),
                module - 1
            ),
        );
        push_line(&mut source, "");
    }
    for function in 0..FUNCTION_COUNT {
        push_rust_function(&mut source, module, function);
        push_line(&mut source, "");
    }
    push_line(&mut source, "#[cfg(test)]");
    push_line(&mut source, "mod tests {");
    push_line(
        &mut source,
        &format!("    //! Tests for the functions in `module_{module}`."),
    );
    push_line(&mut source, "");
    push_line(&mut source, "    use super::*;");
    for function in 0..FUNCTION_COUNT {
        push_rust_test_chapter(&mut source, module, function);
    }
    push_line(&mut source, "}");
    source
}

/// Writes the generated Rust crate to `root`.
fn write_rust_project(root: &Path) {
    let source_directory = root.join("src");
    fs::create_dir_all(&source_directory).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"bench\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(source_directory.join("lib.rs"), create_rust_lib_source()).unwrap();
    for subpackage in 0..SUBPACKAGE_COUNT {
        let subpackage_name = create_subpackage_name(subpackage);
        let directory = source_directory.join(&subpackage_name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            source_directory.join(format!("{subpackage_name}.rs")),
            create_rust_part_source(subpackage),
        )
        .unwrap();
        for module in 0..MODULE_COUNT {
            fs::write(
                directory.join(format!("{}.rs", create_module_name(module))),
                create_rust_module_source(subpackage, module),
            )
            .unwrap();
        }
    }
}

/// Returns the header of one module of the generated C/C++ project.
fn create_cpp_header_source(subpackage: usize, module: usize) -> String {
    let mut source = format!(
        "// Computations for step {module} in part {subpackage}.\n//\n\
         // The functions in this module transform a list of numbers. Each function returns a\n\
         // new list and does not change its argument.\n\n#pragma once\n\n#include <vector>\n\n"
    );
    if module > 0 {
        push_line(
            &mut source,
            &format!("#include \"{}.h\"\n", create_module_name(module - 1)),
        );
    }
    push_line(
        &mut source,
        &format!("namespace bench::part_{subpackage} {{\n"),
    );
    for function in 0..FUNCTION_COUNT {
        let name = format!("compute_{module}_{function}");
        push_line(
            &mut source,
            &format!(
                "// Returns the numbers in `values`, each multiplied by {factor} and then\n\
                 // increased by the position of the function in the module.\n\
                 std::vector<double> {name}(const std::vector<double>& values);\n",
                factor = function + 2
            ),
        );
    }
    push_line(&mut source, "}  // namespace");
    source
}

/// Returns the implementation file of one module of the generated C/C++ project.
fn create_cpp_implementation_source(subpackage: usize, module: usize) -> String {
    let mut source = format!(
        "#include \"{}.h\"\n\nnamespace bench::part_{subpackage} {{\n\n",
        create_module_name(module)
    );
    for function in 0..FUNCTION_COUNT {
        let name = format!("compute_{module}_{function}");
        push_line(
            &mut source,
            &format!(
                "std::vector<double> {name}(const std::vector<double>& values) {{\n\
                 \x20   std::vector<double> result;\n\
                 \x20   result.reserve(values.size());\n\
                 \x20   for (double value : values) {{\n\
                 \x20       result.push_back(value * {factor} + {function});\n\
                 \x20   }}\n\
                 \x20   return result;\n\
                 }}\n",
                factor = function + 2
            ),
        );
    }
    push_line(&mut source, "}  // namespace");
    source
}

/// Returns the test file of one module of the generated C/C++ project.
fn create_cpp_test_source(subpackage: usize, module: usize) -> String {
    let mut source = format!(
        "// Tests for step {module} in part {subpackage}.\n//\n\
         // Each test calls one function of the module with a short list of numbers.\n\n\
         #include <cassert>\n\n#include \"{}.h\"\n\nusing namespace bench::part_{subpackage};\n\n",
        create_module_name(module)
    );
    for function in 0..FUNCTION_COUNT {
        let name = format!("compute_{module}_{function}");
        push_line(
            &mut source,
            &format!(
                "// Shows that `{name}` keeps the length of the list.\n\
                 void test_{name}_keeps_length() {{\n\
                 \x20   std::vector<double> values = {{1.0, 2.0, 3.0}};\n\
                 \x20   assert({name}(values).size() == values.size());\n\
                 }}\n"
            ),
        );
    }
    source
}

/// Writes the generated C/C++ project to `root`.
fn write_cpp_project(root: &Path) {
    fs::write(root.join("CMakeLists.txt"), "project(bench)\n").unwrap();
    for subpackage in 0..SUBPACKAGE_COUNT {
        let name = create_subpackage_name(subpackage);
        let source_directory = root.join("src").join(&name);
        let test_directory = root.join("tests").join(&name);
        fs::create_dir_all(&source_directory).unwrap();
        fs::create_dir_all(&test_directory).unwrap();
        for module in 0..MODULE_COUNT {
            let module_name = create_module_name(module);
            fs::write(
                source_directory.join(format!("{module_name}.h")),
                create_cpp_header_source(subpackage, module),
            )
            .unwrap();
            fs::write(
                source_directory.join(format!("{module_name}.cc")),
                create_cpp_implementation_source(subpackage, module),
            )
            .unwrap();
            fs::write(
                test_directory.join(format!("test_{module_name}.cc")),
                create_cpp_test_source(subpackage, module),
            )
            .unwrap();
        }
    }
}

/// Returns the source of one module of the generated TypeScript project.
///
/// Each module after the first imports a function from the previous module.
fn create_typescript_module_source(subpackage: usize, module: usize) -> String {
    let mut source = format!(
        "/**\n * Computations for step {module} in part {subpackage}.\n *\n\
         \x20* The functions in this module transform a list of numbers. Each function returns a\n\
         \x20* new list and does not change its argument.\n */\n\n"
    );
    if module > 0 {
        push_line(
            &mut source,
            &format!(
                "import {{ compute_{}_0 }} from \"./{}\";\n",
                module - 1,
                create_module_name(module - 1)
            ),
        );
    }
    for function in 0..FUNCTION_COUNT {
        let input = if module > 0 && function + 1 == FUNCTION_COUNT {
            format!("compute_{}_0(values)", module - 1)
        } else {
            "values".to_string()
        };
        push_line(
            &mut source,
            &format!(
                "/** Scales each value and adds its position. */\n\
                 export function compute_{module}_{function}(values: number[], scale = {function}): number[] {{\n\
                 \x20 const result: number[] = [];\n\
                 \x20 for (const [index, value] of {input}.entries()) {{\n\
                 \x20   if (value < 0) {{\n\
                 \x20     result.push(-value * scale + index);\n\
                 \x20   }} else if (value === 0) {{\n\
                 \x20     result.push(index);\n\
                 \x20   }} else {{\n\
                 \x20     result.push(value * scale + index);\n\
                 \x20   }}\n\
                 \x20 }}\n\
                 \x20 return result;\n\
                 }}\n"
            ),
        );
    }
    source
}

/// Returns the test file of one module of the generated TypeScript project.
fn create_typescript_test_source(subpackage: usize, module: usize) -> String {
    let names: Vec<String> = (0..FUNCTION_COUNT)
        .map(|function| format!("compute_{module}_{function}"))
        .collect();
    let mut source = format!(
        "/** Step {module} in part {subpackage}. */\n\n\
         import {{ describe, expect, test }} from \"vitest\";\n\
         import {{ {} }} from \"./{}\";\n",
        names.join(", "),
        create_module_name(module)
    );
    for name in names {
        push_line(
            &mut source,
            &format!(
                "/** Scaling with `{name}`. */\n\
                 describe(\"{name}\", () => {{\n\
                 \x20 /** The result has the length of the input. */\n\
                 \x20 test(\"keeps length\", () => {{\n\
                 \x20   expect({name}([-1, 0, 2])).toHaveLength(3);\n\
                 \x20 }});\n\n\
                 \x20 /** An empty input gives an empty result. */\n\
                 \x20 test(\"empty input\", () => {{\n\
                 \x20   expect({name}([])).toEqual([]);\n\
                 \x20 }});\n\
                 }});\n"
            ),
        );
    }
    source
}

/// Writes the generated TypeScript project to `root`.
fn write_typescript_project(root: &Path) {
    fs::write(root.join("package.json"), "{\"name\": \"bench\"}\n").unwrap();
    for subpackage in 0..SUBPACKAGE_COUNT {
        let directory = root.join("src").join(create_subpackage_name(subpackage));
        fs::create_dir_all(&directory).unwrap();
        for module in 0..MODULE_COUNT {
            let module_name = create_module_name(module);
            fs::write(
                directory.join(format!("{module_name}.ts")),
                create_typescript_module_source(subpackage, module),
            )
            .unwrap();
            fs::write(
                directory.join(format!("{module_name}.test.ts")),
                create_typescript_test_source(subpackage, module),
            )
            .unwrap();
        }
    }
}

/// Runs `presmod` with `arguments` in `root` and returns the time that the run took.
fn measure_run(root: &Path, arguments: &[&str]) -> Duration {
    let start = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_presmod"))
        .args(arguments)
        .current_dir(root)
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    // A check with rule violations exits with status 1, which is a valid result here.
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "`presmod {}` failed: {}",
        arguments.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    elapsed
}

/// Returns the median time over `RUN_COUNT` runs, after one run that fills the cache.
fn measure_median(root: &Path, arguments: &[&str]) -> Duration {
    measure_run(root, arguments);
    let mut times: Vec<Duration> = (0..RUN_COUNT)
        .map(|_| measure_run(root, arguments))
        .collect();
    times.sort();
    times[RUN_COUNT / 2]
}

/// Compares a median time with its target, prints the result and returns whether the
/// target is met.
fn report_result(command: &str, median: Duration, target: Duration) -> bool {
    let met = median <= target;
    let verdict = if met { "ok" } else { "too slow" };
    println!(
        "{command}: median {:.1} ms, target {} ms, {verdict}",
        median.as_secs_f64() * 1000.0,
        target.as_millis()
    );
    met
}

/// Returns the total size in bytes of the files in `directory`, including subdirectories.
fn measure_directory_size(directory: &Path) -> u64 {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                measure_directory_size(&path)
            } else {
                fs::metadata(&path).unwrap().len()
            }
        })
        .sum()
}

/// Measures `presmod check` and `presmod show --print` on the project in `root` and returns
/// whether both targets are met.
///
/// The results are labeled with `language`.
fn measure_project(language: &str, root: &Path, module_path: &str) -> bool {
    // The first line of the output of a check names the number of files that it read,
    // which shows that the generated project has the expected size.
    let size = measure_directory_size(root) / 1000;
    let output = Command::new(env!("CARGO_BIN_EXE_presmod"))
        .arg("check")
        .current_dir(root)
        .output()
        .unwrap();
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let summary = text
        .lines()
        .find(|line| line.contains("Checked"))
        .unwrap_or("no summary");
    println!(
        "{language} project: {}, {} kB of code",
        summary.trim(),
        size
    );
    let check_median = measure_median(root, &["check", "--quiet"]);
    let show_median = measure_median(root, &["show", "--print", "--quiet", module_path]);
    let check_met = report_result(
        &format!("{language} presmod check"),
        check_median,
        CHECK_TARGET,
    );
    let show_met = report_result(
        &format!("{language} presmod show --print"),
        show_median,
        SHOW_TARGET,
    );
    check_met && show_met
}

fn main() -> ExitCode {
    let python_directory = tempfile::tempdir().unwrap();
    write_project(python_directory.path());
    let rust_directory = tempfile::tempdir().unwrap();
    write_rust_project(rust_directory.path());
    let cpp_directory = tempfile::tempdir().unwrap();
    write_cpp_project(cpp_directory.path());
    let typescript_directory = tempfile::tempdir().unwrap();
    write_typescript_project(typescript_directory.path());
    let python_met = measure_project("Python", python_directory.path(), "bench.part_3._module_4");
    let rust_met = measure_project("Rust", rust_directory.path(), "bench.part_3.module_4");
    let cpp_met = measure_project("C/C++", cpp_directory.path(), "bench::part_3::module_4");
    let typescript_met = measure_project(
        "TypeScript",
        typescript_directory.path(),
        "bench/part_3/module_4",
    );
    if python_met && rust_met && cpp_met && typescript_met {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
