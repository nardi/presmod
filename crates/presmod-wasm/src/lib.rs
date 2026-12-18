//! Contains the WebAssembly bindings for the presmod web viewer, which renders the poster
//! of a module of a repository that the browser fetched.
//!
//! The functions that do the work return `Result<_, String>`, so that the unit tests run
//! on the host. The `#[wasm_bindgen]` wrappers convert the errors to `JsValue`.

use presmod::cache::RenderedKind;
use presmod::html::PageTheme;
use presmod::index::to_module_id;
use presmod::memory::load_memory_project;
use presmod::poster_output::write_poster_output;
use presmod::project::Project;
use wasm_bindgen::prelude::*;

/// A project loaded from file contents in memory, with every module parsed.
#[wasm_bindgen]
pub struct WasmProject {
    /// The loaded project.
    project: Project,
}

/// Loads a project from a JSON array of `[path, content]` pairs, with the paths relative
/// to the project root and the project file among them.
fn load_project(files_json: &str) -> Result<Project, String> {
    let files: Vec<(String, String)> =
        serde_json::from_str(files_json).map_err(|error| format!("Invalid file list: {error}."))?;
    load_memory_project(&files).map_err(|error| format!("Cannot load the project: {error}."))
}

/// Returns the modules of the project as a JSON array of objects with the keys
/// `module_path`, `file` and `is_package`, in storyline order.
fn module_list(project: &Project) -> String {
    let index = &project.index;
    let modules: Vec<serde_json::Value> = index
        .module_ids()
        .map(|module| {
            serde_json::json!({
                "module_path": index.module_path(module),
                "file": index.module_file(module),
                "is_package": index.is_package(module),
            })
        })
        .collect();
    serde_json::to_string(&modules).unwrap_or_else(|_| "[]".to_owned())
}

/// Returns the HTML page for the poster of the module with the dotted module path or the
/// file path `target`, with `theme` as `auto`, `light` or `dark`.
fn render_page(project: &Project, target: &str, theme: &str) -> Result<String, String> {
    let index = &project.index;
    // A Rust module path can use `::` as the separator.
    let target = target.replace("::", ".");
    let module = index
        .find_module(&target)
        .or_else(|| index.layout.find_module_file(&target).map(to_module_id))
        .ok_or_else(|| format!("No module `{target}` in the project."))?;
    write_poster_output(
        project,
        module,
        RenderedKind::Page,
        PageTheme::from_parameter(Some(theme)),
    )
    .map_err(|error| format!("Cannot render the poster: {error}."))
}

#[wasm_bindgen]
impl WasmProject {
    /// Loads a project from a JSON array of `[path, content]` pairs, with the paths
    /// relative to the project root and the project file among them.
    #[wasm_bindgen(constructor)]
    pub fn load(files_json: &str) -> Result<WasmProject, JsValue> {
        load_project(files_json)
            .map(|project| WasmProject { project })
            .map_err(JsValue::from)
    }

    /// Returns the modules of the project as a JSON array of objects with the keys
    /// `module_path`, `file` and `is_package`, in storyline order.
    pub fn module_list(&self) -> String {
        module_list(&self.project)
    }

    /// Returns the HTML page for the poster of the module with the dotted module path or
    /// the file path `target`, with `theme` as `auto`, `light` or `dark`.
    pub fn render_page(&mut self, target: &str, theme: &str) -> Result<String, JsValue> {
        render_page(&self.project, target, theme).map_err(JsValue::from)
    }
}

#[cfg(test)]
mod tests {
    use super::{WasmProject, load_project, render_page};

    fn demo_files() -> String {
        serde_json::to_string(&vec![
            ("pyproject.toml", "[project]\nname = \"demo\"\n"),
            ("src/demo/__init__.py", "\"\"\"Demo.\"\"\"\n\n__all__ = [\"tokenize\"]\n"),
            (
                "src/demo/tokens.py",
                "\"\"\"Splits text into tokens.\"\"\"\n\n__all__ = [\"tokenize\"]\n\n\ndef tokenize(text: str) -> list[str]:\n    \"\"\"Split `text` at whitespace.\"\"\"\n    return text.split()\n",
            ),
            (
                "tests/test_tokens.py",
                "\"\"\"Demonstrations for `tokenize`.\"\"\"\n\nfrom demo.tokens import tokenize\n\n\ndef test_words():\n    \"\"\"Words become tokens.\"\"\"\n    assert tokenize(\"a b\") == [\"a\", \"b\"]\n",
            ),
        ])
        .unwrap()
    }

    #[test]
    fn a_project_loads_and_renders_a_poster_page() {
        let mut project = WasmProject::load(&demo_files()).unwrap();
        let modules = project.module_list();
        assert!(modules.contains("demo.tokens"), "{modules}");
        let page = project.render_page("demo.tokens", "auto").unwrap();
        assert!(page.contains("Splits text into tokens."));
        assert!(page.contains("<nav"));
    }

    #[test]
    fn an_unknown_module_is_an_error() {
        let project = load_project(&demo_files()).unwrap();
        assert!(render_page(&project, "demo.missing", "auto").is_err());
    }
}
