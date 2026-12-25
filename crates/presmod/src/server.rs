//! Contains `serve_pages`, the HTTP server for `presmod show --serve` and
//! `presmod diff --serve`, and its routes.
//!
//! The server loads the project again for each request, with the cache, so that a page
//! always shows the files on disk. A file watcher sends a server-sent event to each open
//! page when a source file or the project file changes, and the page then reloads. The
//! diff pages for a range that ends in a commit do not depend on the files on disk, so
//! the server then starts no watcher.

use std::convert::Infallible;
use std::future::Future;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anstream::stream::{AsLockedWrite, RawStream};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Multipart};
use axum::extract::{Path as RoutePath, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use futures_util::Stream;
use notify::{EventKind, RecursiveMode, Watcher};
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};

use crate::cache::RenderedKind;
use crate::command_error::CommandError;
use crate::commands::{load_diff, resolve_module};
use crate::diff::RevisionOptions;
use crate::diff_pages::{find_first_page_path, write_diff_page};
use crate::git::RevisionRange;
use crate::html::{PageTheme, write_error_page_html};
use crate::language::{Language, SETTINGS_FILE_NAME};
use crate::poster_output::render_poster;
use crate::project::ProjectError;
use crate::project_loading::{LoadOptions, LoadedProject, TargetBase, load_target_project};
use crate::terminal::StatusWriter;

/// The time without file events after which the watcher reports a change, so that the
/// events from one save cause one reload.
const CHANGE_DELAY: Duration = Duration::from_millis(50);

/// The data that the route handlers share.
#[derive(Clone)]
pub struct ServerState {
    /// The current directory of the command, which is the start for the search for
    /// `pyproject.toml`.
    pub current_directory: PathBuf,
    /// Whether the server uses the cache.
    pub uses_cache: bool,
    /// The lock that lets one request at a time load the project and write the cache.
    pub render_lock: Arc<Mutex<()>>,
    /// The channel that sends a message when a project file changes.
    pub change_sender: broadcast::Sender<()>,
    /// The revisions for the diff pages, or `None` for the posters.
    pub diff: Option<Arc<DiffSource>>,
}

/// The inputs for the diff pages that do not change between requests.
#[derive(Clone, Debug)]
pub struct DiffSource {
    /// The revisions.
    pub range: RevisionRange,
    /// The files and directories whose modules the pages contain, relative to the
    /// current directory.
    pub paths: Vec<PathBuf>,
    /// The path to a coverage report for the new revision.
    pub coverage_path: Option<PathBuf>,
}

impl DiffSource {
    /// Writes the full diff page for a module path, or for the top-level package without
    /// a path.
    fn write_page(
        &self,
        current_directory: &Path,
        uses_cache: bool,
        module_path: Option<&str>,
        theme: PageTheme,
    ) -> Result<String, CommandError> {
        let revisions = RevisionOptions {
            current_directory,
            uses_cache,
            range: &self.range,
            override_file: None,
        };
        let mut loaded = load_diff(revisions, &self.paths, self.coverage_path.as_deref())?;
        let mut page = String::new();
        write_diff_page(&mut page, &mut loaded, &self.range, module_path, theme)?;
        // A cache that cannot be written is no error, as `Cache` describes.
        let _ = loaded.revisions.cache.save();
        Ok(page)
    }
}

/// The query parameters of a poster page.
#[derive(Deserialize)]
pub struct PageQuery {
    /// `light` or `dark`, which selects a theme in place of the system setting.
    theme: Option<String>,
}

/// Creates the router with the routes of the server.
pub fn create_router(state: ServerState) -> Router {
    Router::new()
        .route("/", get(show_top_package))
        .route("/events", get(stream_changes))
        .route(
            "/report",
            post(create_report).layer(DefaultBodyLimit::max(REPORT_BODY_LIMIT)),
        )
        .route("/file/{*path}", get(redirect_file))
        .route("/{module}", get(show_module))
        .with_state(state)
}

/// The largest request body of `POST /report`. It limits the size of the attachments.
const REPORT_BODY_LIMIT: usize = 32 * 1024 * 1024;

/// The fields of the form that the report dialog sends.
struct ReportForm {
    message: String,
    /// The module path of the page, or `None` for the top package.
    target: Option<String>,
    anonymize: bool,
    attachments: Vec<crate::report::ReportAttachment>,
}

/// Reads the fields of the report form. A field that cannot be read is an error, so that
/// a truncated upload does not produce a report without its attachments.
async fn read_report_form(
    multipart: &mut Multipart,
) -> Result<ReportForm, axum::extract::multipart::MultipartError> {
    let mut form = ReportForm {
        message: String::new(),
        target: None,
        anonymize: true,
        attachments: Vec::new(),
    };
    while let Some(field) = multipart.next_field().await? {
        match field.name().unwrap_or_default() {
            "message" => form.message = field.text().await?,
            "target" => {
                let text = field.text().await?;
                if !text.is_empty() && text != "/" {
                    form.target = Some(text.trim_start_matches('/').replace('/', "."));
                }
            }
            "anonymize" => form.anonymize = field.text().await? != "off",
            "file" => {
                let name = field.file_name().unwrap_or("attachment").to_owned();
                let bytes = field.bytes().await?;
                form.attachments.push(crate::report::ReportAttachment {
                    name,
                    bytes: bytes.to_vec(),
                });
            }
            _ => {}
        }
    }
    Ok(form)
}

/// Loads the project for a page. A path in `target` is relative to the project root.
fn load_page_project(
    state: &ServerState,
    uses_cache: bool,
    target: Option<&str>,
) -> Result<LoadedProject, CommandError> {
    let options = LoadOptions {
        current_directory: &state.current_directory,
        uses_cache,
        override_file: None,
    };
    load_target_project(options, target, TargetBase::ProjectRoot)
}

/// Handles `POST /report`: builds the report archive for the current page and returns it
/// as a download.
async fn create_report(State(state): State<ServerState>, mut multipart: Multipart) -> Response {
    let form = match read_report_form(&mut multipart).await {
        Ok(form) => form,
        Err(error) => {
            return create_error_page(StatusCode::BAD_REQUEST, &error.to_string());
        }
    };
    respond_from_blocking_task(move || {
        // The archive contains only the file of the page that the user is looking at. A
        // page that does not exist is an error, and the top package is the page for `/`.
        let target = form.target.as_deref();
        let loaded = load_page_project(&state, state.uses_cache, target)?;
        let project_root = loaded.project.settings.project_root.clone();
        let module = resolve_module(&loaded, target, &project_root)?;
        let paths = [PathBuf::from(loaded.project.index.module_file(module))];
        let assembled = crate::report::assemble_report(&crate::report::ReportOptions {
            current_directory: &state.current_directory,
            paths: &paths,
            message: &form.message,
            attachments: &form.attachments,
            anonymize: form.anonymize,
            output: None,
        })?;
        let mut bytes = std::io::Cursor::new(Vec::new());
        crate::report::write_archive_to(&mut bytes, &assembled.files)?;
        Ok((
            StatusCode::OK,
            [
                ("content-type", "application/zip"),
                (
                    "content-disposition",
                    "attachment; filename=\"presmod-report.zip\"",
                ),
            ],
            bytes.into_inner(),
        )
            .into_response())
    })
    .await
}

/// Returns the page for the top-level package.
async fn show_top_package(
    State(state): State<ServerState>,
    Query(query): Query<PageQuery>,
) -> Response {
    render_page(state, None, query).await
}

/// Returns the page for a module path, such as `/demo.tokens`.
///
/// For the diff pages, the module path of a removed module is its path in the old
/// revision.
async fn show_module(
    State(state): State<ServerState>,
    RoutePath(module): RoutePath<String>,
    Query(query): Query<PageQuery>,
) -> Response {
    render_page(state, Some(module), query).await
}

/// Returns the response for a command error, with status 404 for a target that is not
/// found and status 500 for other errors.
fn create_error_response(error: &CommandError) -> Response {
    let status = match error {
        CommandError::Project(ProjectError::Layout(_)) => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    create_error_page(status, &error.to_string())
}

/// Returns the error page with `message` and the status `status`.
fn create_error_page(status: StatusCode, message: &str) -> Response {
    let mut page = String::new();
    // Writing into a `String` never returns an error.
    let _ = write_error_page_html(&mut page, message);
    (status, Html(page)).into_response()
}

/// Runs `task` in a blocking task and returns its response, or the error response for
/// its error.
pub(crate) async fn respond_from_blocking_task(
    task: impl FnOnce() -> Result<Response, CommandError> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(task).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => create_error_response(&error),
        // The task panicked. The panic message is already on standard error.
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Renders the page for a target.
async fn render_page(state: ServerState, target: Option<String>, query: PageQuery) -> Response {
    let theme = PageTheme::from_parameter(query.theme.as_deref());
    respond_from_blocking_task(move || {
        let _guard = state
            .render_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(diff) = &state.diff {
            let directory = &state.current_directory;
            let page = diff.write_page(directory, state.uses_cache, target.as_deref(), theme)?;
            return Ok(Html(page).into_response());
        }
        let mut loaded = load_page_project(&state, state.uses_cache, target.as_deref())?;
        let project_root = loaded.project.settings.project_root.clone();
        let module = resolve_module(&loaded, target.as_deref(), &project_root)?;
        let page = render_poster(&mut loaded, module, RenderedKind::Page, theme)?;
        // A cache that cannot be written is no error, as `Cache` describes.
        let _ = loaded.cache.save();
        Ok(Html(page).into_response())
    })
    .await
}

/// Redirects a file path, relative to the project root, to the page for its module.
async fn redirect_file(
    State(state): State<ServerState>,
    RoutePath(path): RoutePath<String>,
) -> Response {
    respond_from_blocking_task(move || {
        let loaded = load_page_project(&state, false, Some(&path))?;
        let project_root = loaded.project.settings.project_root.clone();
        let module = resolve_module(&loaded, Some(&path), &project_root)?;
        let location = format!("/{}", loaded.project.index.module_path(module));
        Ok(Redirect::to(&location).into_response())
    })
    .await
}

/// Sends a server-sent event to the page for each project change.
async fn stream_changes(
    State(state): State<ServerState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.change_sender.subscribe();
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        // A receiver that lags behind has missed changes, which also need a reload.
        match receiver.recv().await {
            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                Some((Ok(Event::default().data("change")), receiver))
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// Returns whether a file event changes a poster: a change to a source file or to the
/// project file of `language`, outside the cache directory.
pub(crate) fn is_project_change(
    event: &notify::Event,
    language: Language,
    cache_directory: &Path,
) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.iter().any(|path| {
        let is_input = path.extension().is_some_and(|extension| {
            language
                .source_extensions()
                .contains(&extension.to_str().unwrap_or_default())
        }) || path
            .file_name()
            .is_some_and(|name| name == language.project_file_name() || name == SETTINGS_FILE_NAME);
        is_input && !path.starts_with(cache_directory)
    })
}

/// Sends one message on `change_sender` for each group of file events that arrive
/// within `CHANGE_DELAY` of each other.
pub(crate) async fn forward_changes(
    mut event_receiver: mpsc::UnboundedReceiver<()>,
    change_sender: broadcast::Sender<()>,
) {
    while event_receiver.recv().await.is_some() {
        while let Ok(Some(())) = tokio::time::timeout(CHANGE_DELAY, event_receiver.recv()).await {}
        // A send without open pages has no receivers, which is no error.
        let _ = change_sender.send(());
    }
}

/// Starts a file watcher for the project directory, which sends a message on
/// `event_sender` for each file event that changes a poster.
pub(crate) fn start_watcher(
    project_root: &Path,
    language: Language,
    cache_directory: PathBuf,
    event_sender: mpsc::UnboundedSender<()>,
) -> notify::Result<notify::RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        if result.is_ok_and(|event| is_project_change(&event, language, &cache_directory)) {
            // The receiver is closed only when the server stops.
            let _ = event_sender.send(());
        }
    })?;
    watcher.watch(project_root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// Returns the watcher from `result`, or writes a warning for its error.
pub(crate) fn keep_watcher<T, S: RawStream + AsLockedWrite>(
    result: notify::Result<T>,
    status: &mut StatusWriter<S>,
) -> Option<T> {
    result
        .inspect_err(|error| {
            let _ = status.write_warning(format_args!(
                "Cannot watch the project files, so the pages do not reload: {error}."
            ));
        })
        .ok()
}

/// A function that opens a URL in the default browser, such as `open::that_detached`.
pub type BrowserOpener = fn(String) -> io::Result<()>;

/// The pages that the server returns.
pub enum ServedPages {
    /// The posters, with the target for the first page.
    Posters { target: Option<String> },
    /// The diff pages. The first page is the page for the top-level package, or for the
    /// module that the paths select.
    Diff(DiffSource),
}

/// The options for `presmod show --serve` and `presmod diff --serve`.
pub struct ServeOptions {
    /// The current directory.
    pub current_directory: PathBuf,
    /// Whether the server uses the cache.
    pub uses_cache: bool,
    /// The pages.
    pub pages: ServedPages,
    /// The port, or `None` for a port that the operating system selects.
    pub port: Option<u16>,
    /// The function that opens the first page in the default browser, or `None` for no
    /// browser.
    pub browser_opener: Option<BrowserOpener>,
}

/// Runs the server until `shutdown` completes.
///
/// The function checks the project and the target, or the revisions, before it starts
/// the server. It writes the address of the first page as one line to `output` and a
/// status line to `status`. A file watcher that cannot start causes a warning, and the
/// pages then do not reload.
pub fn serve_pages<W: Write, S: RawStream + AsLockedWrite>(
    output: &mut W,
    status: &mut StatusWriter<S>,
    options: ServeOptions,
    shutdown: impl Future<Output = ()>,
) -> Result<(), CommandError> {
    let current_directory = &options.current_directory;
    let (first_path, project_settings, watches, diff) = match options.pages {
        ServedPages::Posters { target } => {
            let loaded = load_target_project(
                LoadOptions {
                    current_directory,
                    uses_cache: options.uses_cache,
                    override_file: None,
                },
                target.as_deref(),
                TargetBase::CurrentDirectory,
            )?;
            let module = resolve_module(&loaded, target.as_deref(), current_directory)?;
            let module_path = loaded.project.index.module_path(module).to_owned();
            (module_path, loaded.project.settings, true, None)
        }
        ServedPages::Diff(source) => {
            let revisions = RevisionOptions {
                current_directory,
                uses_cache: options.uses_cache,
                range: &source.range,
                override_file: None,
            };
            let loaded = load_diff(revisions, &source.paths, source.coverage_path.as_deref())?;
            let first_path = find_first_page_path(&loaded);
            let settings = loaded.revisions.new.project.settings;
            let watches = source.range.ends_in_working_tree();
            (first_path, settings, watches, Some(Arc::new(source)))
        }
    };
    let project_root = project_settings.project_root;
    let cache_directory = project_settings.cache_dir;
    let language = project_settings.language;
    let pages_name = if diff.is_some() {
        "diff pages"
    } else {
        "posters"
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(CommandError::Server)?;
    runtime.block_on(async move {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port.unwrap_or(0)));
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(CommandError::Server)?;
        let port = listener.local_addr().map_err(CommandError::Server)?.port();
        let url = format!("http://127.0.0.1:{port}/{first_path}");
        writeln!(output, "{url}")
            .and_then(|()| output.flush())
            .map_err(CommandError::Output)?;
        let message = format_args!("{pages_name} at {url}. Press Ctrl+C to stop.");
        let _ = status.write_status("Serving", message);
        let (change_sender, _) = broadcast::channel(16);
        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        let watcher = watches.then(|| start_watcher(&project_root, language, cache_directory, event_sender));
        let _watcher = watcher.and_then(|result| keep_watcher(result, status));
        tokio::spawn(forward_changes(event_receiver, change_sender.clone()));
        let router = create_router(ServerState {
            current_directory: options.current_directory,
            uses_cache: options.uses_cache,
            render_lock: Arc::new(Mutex::new(())),
            change_sender,
            diff,
        });
        if let Some(Err(error)) = options.browser_opener.map(|opener| opener(url.clone())) {
            let _ = status.write_warning(format_args!("Cannot open the browser: {error}."));
        }
        tokio::select! {
            result = axum::serve(listener, router).into_future() => result.map_err(CommandError::Server),
            () = shutdown => Ok(()),
        }
    })
}

#[cfg(test)]
mod tests {
    //! Shows how the server routes requests, watches project files and reports errors.
    use super::{
        BrowserOpener, DiffSource, PageQuery, ServeOptions, ServedPages, ServerState,
        create_router, forward_changes, is_project_change, keep_watcher,
        respond_from_blocking_task, serve_pages, start_watcher,
    };
    use crate::command_error::CommandError;
    use crate::git::RevisionRange;
    use crate::git_testing::{create_repository, run_git, write_files};
    use crate::language::Language;
    use crate::project_testing::{DEMO_FILES, WORKSPACE_FILES, write_project_directory};
    use crate::terminal::StatusWriter;
    use anstream::{AutoStream, ColorChoice};
    use axum::body::{Body, to_bytes};
    use axum::extract::Query;
    use axum::http::Request;
    use axum::http::StatusCode;
    use futures_util::StreamExt;
    use notify::EventKind;
    use std::io;
    use std::net::Ipv4Addr;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::Mutex;
    use tokio::sync::broadcast;
    use tokio::sync::mpsc;
    use tower::ServiceExt;

    fn create_state(directory: &Path) -> ServerState {
        ServerState {
            current_directory: directory.to_path_buf(),
            uses_cache: true,
            render_lock: Arc::new(Mutex::new(())),
            change_sender: broadcast::channel(16).0,
            diff: None,
        }
    }

    fn status_writer() -> StatusWriter<Vec<u8>> {
        StatusWriter {
            stream: AutoStream::new(Vec::new(), ColorChoice::Never),
            is_quiet: false,
        }
    }

    async fn request(state: &ServerState, uri: &str) -> (StatusCode, String, Option<String>) {
        let response = create_router(state.clone())
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let location = response
            .headers()
            .get("location")
            .map(|value| value.to_str().unwrap().to_owned());
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap(), location)
    }

    /// The routes return the pages, redirect a source file to its module page, and return 404 for unknown targets.
    #[tokio::test]
    async fn routes_return_pages_redirects_and_errors() {
        let directory = write_project_directory(DEMO_FILES);
        let state = create_state(directory.path());
        let (status, body, _) = request(&state, "/").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("Turns text into a syntax tree."));
        let (status, body, _) = request(&state, "/demo.tokens?theme=dark").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("Splits text into tokens."));
        let (status, _, _) = request(&state, "/demo.missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, location) = request(&state, "/file/src/demo/parse.py").await;
        assert!(status.is_redirection());
        assert_eq!(location.as_deref(), Some("/demo.parse"));
        let (status, _, _) = request(&state, "/file/src/demo/missing.py").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// In the root of a workspace, the first name of the module path selects the member.
    ///
    /// The page without a module path is an error that lists the members.
    #[tokio::test]
    async fn a_workspace_serves_the_modules_of_each_member() {
        let directory = write_project_directory(WORKSPACE_FILES);
        let state = create_state(directory.path());
        let (status, body, _) = request(&state, "/first.tokens").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("Splits text."));
        let (status, _, _) = request(&state, "/second_crate").await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, location) = request(&state, "/file/crates/second/src/lib.rs").await;
        assert_eq!(location.as_deref(), Some("/second_crate"));
        let (status, body, _) = request(&state, "/").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.contains("crates/second"), "{body}");
    }

    /// `POST /report` returns a zip archive with the anonymized files of the target page.
    #[tokio::test]
    async fn post_report_returns_a_zip_archive() {
        let directory = write_project_directory(DEMO_FILES);
        let state = create_state(directory.path());
        let boundary = "----presmodtestboundary";
        let body = format!(
            "--{boundary}\r\ncontent-disposition: form-data; name=\"message\"\r\n\r\nThe poster is wrong.\r\n\
             --{boundary}\r\ncontent-disposition: form-data; name=\"target\"\r\n\r\ndemo.tokens\r\n\
             --{boundary}\r\ncontent-disposition: form-data; name=\"anonymize\"\r\n\r\non\r\n\
             --{boundary}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"note.txt\"\r\n\
             content-type: text/plain\r\n\r\nattached text\r\n\
             --{boundary}\r\ncontent-disposition: form-data; name=\"unknown\"\r\n\r\nignored\r\n\
             --{boundary}--\r\n"
        );
        let response = create_router(state.clone())
            .oneshot(
                Request::post("/report")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "application/zip"
        );
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        // The entries are read from the archive, because the file contents are compressed.
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
        let mut names: Vec<String> = archive.file_names().map(str::to_owned).collect();
        names.sort();
        assert!(names.contains(&"README.md".to_owned()), "{names:?}");
        assert!(names.contains(&"manifest.json".to_owned()), "{names:?}");
        assert!(
            names.contains(&"attachments/note.txt".to_owned()),
            "{names:?}"
        );
        let inputs: Vec<&String> = names
            .iter()
            .filter(|name| name.starts_with("input/"))
            .collect();
        assert_eq!(inputs.len(), 1, "only the file of the page: {names:?}");
        let mut input = String::new();
        std::io::Read::read_to_string(&mut archive.by_name(inputs[0]).unwrap(), &mut input)
            .unwrap();
        assert!(
            !input.contains("Tokenizes"),
            "the archive is anonymized: {input}"
        );
    }

    /// Posts a multipart body that contains the fields `fields` and returns the status.
    async fn post_report(state: &ServerState, fields: &[(&str, &str)]) -> StatusCode {
        let boundary = "----presmodtestboundary";
        let mut body = String::new();
        for (name, value) in fields {
            body.push_str(&format!(
                "--{boundary}\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            ));
        }
        body.push_str(&format!("--{boundary}--\r\n"));
        create_router(state.clone())
            .oneshot(
                Request::post("/report")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    /// A page that does not exist is an error, and the page for `/` is the top package.
    #[tokio::test]
    async fn post_report_resolves_the_page_of_the_target() {
        let directory = write_project_directory(DEMO_FILES);
        let state = create_state(directory.path());
        assert_eq!(
            post_report(&state, &[("target", "/demo.missing")]).await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            post_report(&state, &[("target", "/")]).await,
            StatusCode::OK
        );
    }

    /// A multipart body that ends early is a bad request.
    #[tokio::test]
    async fn post_report_with_a_truncated_body_is_an_error() {
        let directory = write_project_directory(DEMO_FILES);
        let state = create_state(directory.path());
        let boundary = "----presmodtestboundary";
        let response = create_router(state)
            .oneshot(
                Request::post("/report")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(format!(
                        "--{boundary}\r\ncontent-disposition: form-data; name=\"message\"\r\n\r\ntext"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    /// `POST /report` outside a project returns an error page.
    #[tokio::test]
    async fn post_report_outside_a_project_is_an_error() {
        let directory = write_project_directory(&[]);
        let state = create_state(directory.path());
        let boundary = "----presmodtestboundary";
        let body = format!(
            "--{boundary}\r\ncontent-disposition: form-data; name=\"message\"\r\n\r\nHi\r\n--{boundary}--\r\n"
        );
        let response = create_router(state.clone())
            .oneshot(
                Request::post("/report")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    /// `POST /report` with a body that is not multipart form data returns an error page.
    #[tokio::test]
    async fn post_report_with_a_plain_body_is_an_error() {
        let directory = write_project_directory(DEMO_FILES);
        let state = create_state(directory.path());
        let response = create_router(state.clone())
            .oneshot(
                Request::post("/report")
                    .header("content-type", "text/plain")
                    .body(Body::from("not multipart"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    /// The poster pages contain the report button.
    #[tokio::test]
    async fn pages_contain_the_report_button() {
        let directory = write_project_directory(DEMO_FILES);
        let state = create_state(directory.path());
        let (status, body, _) = request(&state, "/").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("report-button"), "{body}");
        assert!(body.contains("fetch('/report'"), "{body}");
        assert!(body.contains("<dialog class=\"report-dialog\">"), "{body}");
    }

    /// A directory without a project file returns a server error for the pages and the file routes.
    #[tokio::test]
    async fn a_directory_without_a_project_returns_a_server_error() {
        let directory = tempfile::tempdir().unwrap();
        let state = create_state(directory.path());
        let (status, body, _) = request(&state, "/").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(body.contains("pyproject.toml"));
        let (status, _, _) = request(&state, "/file/a.py").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    /// A blocking task that panics makes `respond_from_blocking_task` return a server error.
    #[tokio::test]
    async fn a_task_that_panics_returns_a_server_error() {
        let response = respond_from_blocking_task(|| panic!("The task fails.")).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    /// The event stream sends a data event for each change and ends when the change channel closes.
    #[tokio::test]
    async fn the_event_stream_sends_changes_until_the_channel_closes() {
        let directory = tempfile::tempdir().unwrap();
        let state = create_state(directory.path());
        let response = create_router(state.clone())
            .oneshot(Request::get("/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut stream = response.into_body().into_data_stream();
        state.change_sender.send(()).unwrap();
        let frame = stream.next().await.unwrap().unwrap();
        assert_eq!(&frame[..], b"data: change\n\n");
        drop(state);
        assert!(stream.next().await.is_none());
    }

    /// `is_project_change` returns true for modified source files and the project file of the language, but not for other or cached files.
    #[test]
    fn project_changes_are_source_files_and_the_project_file() {
        let cache_directory = Path::new("/project/.presmod_cache");
        let event = |kind: EventKind, path: &str| notify::Event::new(kind).add_path(path.into());
        let modify = EventKind::Modify(notify::event::ModifyKind::Any);
        let access = EventKind::Access(notify::event::AccessKind::Any);
        assert!(is_project_change(
            &event(modify, "/project/a.py"),
            Language::Python,
            cache_directory
        ));
        assert!(is_project_change(
            &event(modify, "/project/pyproject.toml"),
            Language::Python,
            cache_directory
        ));
        assert!(!is_project_change(
            &event(modify, "/project/a.txt"),
            Language::Python,
            cache_directory
        ));
        assert!(!is_project_change(
            &event(access, "/project/a.py"),
            Language::Python,
            cache_directory
        ));
        assert!(!is_project_change(
            &event(modify, "/project/.presmod_cache/a.py"),
            Language::Python,
            cache_directory
        ));
        assert!(is_project_change(
            &event(modify, "/project/src/a.rs"),
            Language::Rust,
            cache_directory
        ));
        assert!(is_project_change(
            &event(modify, "/project/Cargo.toml"),
            Language::Rust,
            cache_directory
        ));
        assert!(!is_project_change(
            &event(modify, "/project/src/a.py"),
            Language::Rust,
            cache_directory
        ));
        assert!(is_project_change(
            &event(modify, "/project/presmod.toml"),
            Language::Rust,
            cache_directory
        ));
    }

    /// Two file events that arrive together make `forward_changes` send one change message.
    #[tokio::test]
    async fn file_events_close_together_send_one_change() {
        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        let (change_sender, mut change_receiver) = broadcast::channel(16);
        event_sender.send(()).unwrap();
        event_sender.send(()).unwrap();
        drop(event_sender);
        forward_changes(event_receiver, change_sender).await;
        assert!(change_receiver.recv().await.is_ok());
        assert!(matches!(
            change_receiver.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
    }

    /// The watcher sends a message when a source file is written in the project directory.
    #[test]
    fn the_watcher_sends_a_message_for_a_changed_module() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let _watcher = start_watcher(root, Language::Python, root.join("cache"), sender).unwrap();
        std::fs::write(root.join("a.py"), "").unwrap();
        assert_eq!(receiver.blocking_recv(), Some(()));
    }

    /// `keep_watcher` returns None and writes a warning for a watcher that cannot start.
    #[test]
    fn a_watcher_that_cannot_start_causes_a_warning() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing");
        let result = start_watcher(
            &missing,
            Language::Python,
            missing.join("cache"),
            mpsc::unbounded_channel().0,
        );
        let mut status = status_writer();
        assert!(keep_watcher(result, &mut status).is_none());
        let warning = String::from_utf8(status.stream.into_inner()).unwrap();
        assert!(warning.contains("Cannot watch the project files"));
        assert_eq!(keep_watcher(Ok(1), &mut status_writer()), Some(1));
    }

    fn serve(
        directory: &Path,
        target: Option<&str>,
        port: Option<u16>,
    ) -> (Result<(), CommandError>, String, String) {
        let mut output = Vec::new();
        let mut status = status_writer();
        let options = ServeOptions {
            current_directory: directory.to_path_buf(),
            uses_cache: false,
            pages: ServedPages::Posters {
                target: target.map(str::to_owned),
            },
            port,
            browser_opener: Some(|_| Err(io::Error::other("No browser is available"))),
        };
        let result = serve_pages(&mut output, &mut status, options, std::future::ready(()));
        let status = String::from_utf8(status.stream.into_inner()).unwrap();
        (result, String::from_utf8(output).unwrap(), status)
    }

    /// Creates a git repository with `DEMO_FILES` and a package in a commit, and with an
    /// added, a moved, a changed and three removed modules staged in the working tree.
    fn create_diff_directory() -> tempfile::TempDir {
        let mut files = DEMO_FILES.to_vec();
        files.push(("src/demo/sub/__init__.py", "\"\"\"A package.\"\"\"\n"));
        files.push(("src/demo/sub/old.py", "\"\"\"An old module.\"\"\"\n"));
        files.push(("src/demo/gone.py", "\"\"\"A removed module.\"\"\"\n"));
        files.push(("src/demo/kept/__init__.py", "\"\"\"A kept package.\"\"\"\n"));
        files.push((
            "src/demo/kept/dropped.py",
            "\"\"\"A removed module.\"\"\"\n",
        ));
        let directory = create_repository(&files);
        let root = directory.path();
        std::fs::remove_dir_all(root.join("src/demo/sub")).unwrap();
        std::fs::remove_file(root.join("src/demo/gone.py")).unwrap();
        std::fs::remove_file(root.join("src/demo/kept/dropped.py")).unwrap();
        std::fs::rename(
            root.join("src/demo/parse.py"),
            root.join("src/demo/parser.py"),
        )
        .unwrap();
        let tokens = DEMO_FILES[2]
            .1
            .replace("at whitespace", "at each whitespace run");
        write_files(
            root,
            &[
                ("src/demo/tokens.py", &tokens),
                ("src/demo/added.py", "\"\"\"An added module.\"\"\"\n"),
            ],
        );
        // A rename is detected only when the new file is staged.
        run_git(root, &["add", "-A"]);
        directory
    }

    /// The diff pages mark each changed module, and show a removed module under the nearest package that remains.
    #[tokio::test]
    async fn diff_routes_return_the_diff_pages() {
        let directory = create_diff_directory();
        let mut state = create_state(directory.path());
        state.diff = Some(Arc::new(DiffSource {
            range: RevisionRange::parse(None),
            paths: Vec::new(),
            coverage_path: None,
        }));
        let (status, package, _) = request(&state, "/").await;
        assert_eq!(status, StatusCode::OK);
        for letter in ["Added\">A", "Moved\">R", "Modified\">M", "Deleted\">D"] {
            assert!(package.contains(letter), "{package}");
        }
        // A module in a removed package appears in the nearest package that remains.
        assert!(package.contains("<del>old</del>"), "{package}");
        assert!(package.contains("<del>dropped</del>"), "{package}");
        let (_, tokens, _) = request(&state, "/demo.tokens?theme=dark").await;
        assert!(tokens.contains("<ins>each</ins>"), "{tokens}");
        let (_, gone, _) = request(&state, "/demo.gone").await;
        assert!(
            gone.contains("aria-current=\"page\"><del>gone</del>"),
            "{gone}"
        );
        assert!(gone.contains("<title>gone · presmod</title>"), "{gone}");
        let (status, _, _) = request(&state, "/demo.missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// The diff server writes the top-level package address or the address of the module page for the given path.
    #[test]
    fn the_diff_server_writes_the_package_address() {
        let directory = create_diff_directory();
        let cases = [
            (None, Vec::new(), "/\n"),
            (Some("HEAD..HEAD"), Vec::new(), "/\n"),
            (
                None,
                vec![PathBuf::from("src/demo/tokens.py")],
                "/demo.tokens\n",
            ),
            (
                None,
                vec![PathBuf::from("src/demo/gone.py")],
                "/demo.gone\n",
            ),
        ];
        for (range, paths, url_end) in cases {
            let mut output = Vec::new();
            let mut status = status_writer();
            let options = ServeOptions {
                current_directory: directory.path().to_path_buf(),
                uses_cache: false,
                pages: ServedPages::Diff(DiffSource {
                    range: RevisionRange::parse(range),
                    paths,
                    coverage_path: None,
                }),
                port: None,
                browser_opener: None,
            };
            let result = serve_pages(&mut output, &mut status, options, std::future::ready(()));
            assert!(result.is_ok());
            let output = String::from_utf8(output).unwrap();
            assert!(output.ends_with(url_end), "{output}");
            let status = String::from_utf8(status.stream.into_inner()).unwrap();
            assert!(status.contains("diff pages at"), "{status}");
        }
    }

    /// The server writes the first page address, reports when no browser opens, and stops at shutdown.
    #[test]
    fn the_server_writes_its_address_and_stops_at_shutdown() {
        let directory = write_project_directory(DEMO_FILES);
        let (result, output, status) = serve(directory.path(), Some("demo.tokens"), None);
        assert!(result.is_ok());
        assert!(output.starts_with("http://127.0.0.1:"));
        assert!(output.ends_with("/demo.tokens\n"));
        assert!(status.contains("Cannot open the browser: No browser is available."));
    }

    /// The server returns an error for a bad target, a port in use, or a directory without a project.
    #[test]
    fn the_server_stops_with_an_error_for_a_bad_target_or_port() {
        let directory = write_project_directory(DEMO_FILES);
        let (result, _, _) = serve(directory.path(), Some("demo.missing"), None);
        assert!(matches!(result, Err(CommandError::Project(_))));
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (result, _, _) = serve(directory.path(), None, Some(port));
        assert!(matches!(result, Err(CommandError::Server(_))));
        let empty_directory = tempfile::tempdir().unwrap();
        let (result, _, _) = serve(empty_directory.path(), None, None);
        assert!(matches!(result, Err(CommandError::Settings(_))));
    }

    /// A `PageQuery` has the theme from the `theme` parameter of the address, or no theme without it.
    #[test]
    fn a_page_query_has_the_theme_parameter() {
        let query = Query::<PageQuery>::try_from_uri(&"/demo.tokens?theme=dark".parse().unwrap());
        assert_eq!(query.unwrap().0.theme.as_deref(), Some("dark"));
        let query = Query::<PageQuery>::try_from_uri(&"/demo.tokens".parse().unwrap());
        assert_eq!(query.unwrap().0.theme, None);
        let query = Query::<PageQuery>::try_from_uri(&"/demo.tokens?other=1".parse().unwrap());
        assert_eq!(query.unwrap().0.theme, None);
    }

    /// The server calls a `BrowserOpener` with the address of the first page.
    #[test]
    fn the_browser_opener_receives_the_first_page_address() {
        /// The addresses that `record_address` received.
        static OPENED_ADDRESSES: Mutex<Vec<String>> = Mutex::new(Vec::new());

        fn record_address(address: String) -> io::Result<()> {
            OPENED_ADDRESSES.lock().unwrap().push(address);
            Ok(())
        }

        let directory = write_project_directory(DEMO_FILES);
        let mut output = Vec::new();
        let options = ServeOptions {
            current_directory: directory.path().to_path_buf(),
            uses_cache: false,
            pages: ServedPages::Posters {
                target: Some("demo.tokens".to_owned()),
            },
            port: None,
            browser_opener: Some(record_address as BrowserOpener),
        };
        let result = serve_pages(
            &mut output,
            &mut status_writer(),
            options,
            std::future::ready(()),
        );
        assert!(result.is_ok());
        let output = String::from_utf8(output).unwrap();
        assert_eq!(*OPENED_ADDRESSES.lock().unwrap(), [output.trim_end()]);
    }
}
