//! Contains the WebAssembly bindings for the presmod web viewer, which renders the poster
//! of a module of a repository that the browser fetched.
//!
//! The functions that do the work return `Result<_, String>`, so that the unit tests run
//! on the host. The `#[wasm_bindgen]` wrappers convert the errors to `JsValue`.

use presmod::cache::RenderedKind;
use presmod::html::PageTheme;
use presmod::index::to_module_id;
use presmod::language::{CPP_BUILD_FILES, PACKAGE_FILE_NAME, SETTINGS_FILE_NAME};
use presmod::memory::{detect_memory_language, load_memory_project};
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

/// Returns the name of the language, `python`, `rust`, `cpp` or `typescript`, of a project that has the
/// given project files and the given file names in its root. The rule is the one of the
/// command line, so that the viewer and the command line load the same language.
fn language_name(
    pyproject: Option<String>,
    cargo: Option<String>,
    settings_file: Option<String>,
    root_files: &[String],
) -> Result<&'static str, String> {
    let mut files: Vec<(String, String)> = [
        ("pyproject.toml", pyproject),
        ("Cargo.toml", cargo),
        (SETTINGS_FILE_NAME, settings_file),
    ]
    .into_iter()
    .filter_map(|(path, text)| text.map(|text| (path.to_owned(), text)))
    .collect();
    // A build file selects its language by its name alone, so its text is not needed.
    files.extend(
        root_files
            .iter()
            .filter(|name| CPP_BUILD_FILES.contains(&name.as_str()) || *name == PACKAGE_FILE_NAME)
            .map(|name| (name.clone(), String::new())),
    );
    if files.is_empty() {
        return Err(
            "The repository has no pyproject.toml, Cargo.toml, package.json, presmod.toml or C/C++ build file in its root."
                .to_owned(),
        );
    }
    Ok(detect_memory_language(&files).identifier())
}

/// Returns the name of the language, `python`, `rust`, `cpp` or `typescript`, of a project that has the
/// given project files, which are `undefined` or `null` when the repository does not have
/// them, and the names of the files in the root of the repository.
#[wasm_bindgen]
pub fn detect_language(
    pyproject: Option<String>,
    cargo: Option<String>,
    settings_file: Option<String>,
    root_files: Vec<String>,
) -> Result<String, JsValue> {
    language_name(pyproject, cargo, settings_file, &root_files)
        .map(str::to_owned)
        .map_err(JsValue::from)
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
    // Each language has its own separators, such as `::` in Rust.
    let module_path = index
        .language()
        .parse_module_path(target, &index.layout.package, None);
    let module = module_path
        .and_then(|path| index.find_module(&path))
        .or_else(|| index.layout.find_module_file(target).map(to_module_id))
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
    use super::{WasmProject, detect_language, language_name, load_project, render_page};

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
    fn the_language_follows_the_settings_table() {
        let rust = "[workspace.metadata.presmod]\n".to_owned();
        let python = "[build-system]\nrequires = []\n".to_owned();
        let none: [String; 0] = [];
        assert_eq!(
            language_name(Some(python.clone()), Some(rust.clone()), None, &none),
            Ok("rust")
        );
        assert_eq!(language_name(Some(python), None, None, &none), Ok("python"));
        assert!(language_name(None, None, None, &none).is_err());
        assert_eq!(
            detect_language(None, Some(String::new()), None, Vec::new()).unwrap(),
            "rust"
        );
        let build_file = ["CMakeLists.txt".to_owned(), "README.md".to_owned()];
        assert_eq!(language_name(None, None, None, &build_file), Ok("cpp"));
        let table = Some("[cpp]\n".to_owned());
        assert_eq!(language_name(None, None, table, &none), Ok("cpp"));
        let package_file = ["package.json".to_owned()];
        assert_eq!(
            language_name(None, None, None, &package_file),
            Ok("typescript")
        );
    }

    #[test]
    fn a_typescript_project_loads_and_renders_a_poster_page() {
        let files = serde_json::to_string(&vec![
            ("package.json", "{\"name\": \"demo\"}"),
            (
                "src/tokens.ts",
                "/** Contains `tokenize`. */\n\n/** Splits text. */\nexport function tokenize(text: string) {}\n",
            ),
        ])
        .unwrap();
        let project = load_project(&files).unwrap();
        let page = render_page(&project, "demo/tokens", "auto").unwrap();
        assert!(page.contains("Splits text."));
    }

    #[test]
    fn a_cpp_project_loads_and_renders_a_poster_page() {
        let files = serde_json::to_string(&vec![
            ("CMakeLists.txt", "project(demo)\n"),
            ("src/tokens.h", "/// Contains `tokenize`.\n\n/// Splits text.\nint tokenize(int text);\n"),
            (
                "tests/test_tokens.cc",
                "/// Demonstrations for `tokenize`.\n\n/// Words become tokens.\nTEST_CASE(\"words\") { tokenize(1); }\n",
            ),
        ])
        .unwrap();
        let project = load_project(&files).unwrap();
        let page = render_page(&project, "demo::tokens", "auto").unwrap();
        assert!(page.contains("Splits text."));
    }

    #[test]
    fn an_unknown_module_is_an_error() {
        let project = load_project(&demo_files()).unwrap();
        assert!(render_page(&project, "demo.missing", "auto").is_err());
    }
}
