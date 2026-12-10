//! Measures `presmod check` and `presmod show --print` on a generated project and fails
//! when a command is slower than its target.
//!
//! The generated project has the size of a typical package. It contains a top-level
//! package with 7 subpackages, 63 private modules and one test file for each module, so
//! 134 Python files with about 800 kB of code. Each measurement runs the release binary
//! with a warm cache and takes the median time over several runs, so that one slow run
//! does not fail the benchmark.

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

fn main() -> ExitCode {
    let directory = tempfile::tempdir().unwrap();
    write_project(directory.path());
    let check_median = measure_median(directory.path(), &["check", "--quiet"]);
    let show_median = measure_median(
        directory.path(),
        &["show", "--print", "--quiet", "bench.part_3._module_4"],
    );
    let check_met = report_result("presmod check", check_median, CHECK_TARGET);
    let show_met = report_result("presmod show --print", show_median, SHOW_TARGET);
    if check_met && show_met {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
