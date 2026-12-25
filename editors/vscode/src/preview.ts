/**
 * Contains the poster editor, a custom editor for source files that shows the poster for
 * the module or, in the changes mode, the diff page for the module.
 *
 * Each poster editor has a source file as its resource. Because of this, the editor
 * history, the back and forward commands and the Explorer selection include the posters
 * as they include the editors for the files.
 */

import { randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import * as path from "node:path";
import * as vscode from "vscode";

import type { BinaryLocator } from "./binary.ts";
import { findPageFiles, findPageTitle, findPosterFile } from "./pages.ts";
import {
  createProjectPath,
  findProjectRoot,
  findSourceLanguage,
  isSourceFile,
  isSourceLanguage,
  SOURCE_LANGUAGE_NAMES,
} from "./projects.ts";
import { createDiffArguments, findDiffBase, findModuleFile, listRevisions } from "./revisions.ts";
import { runProcess } from "./runner.ts";
import { findWordPosition } from "./sourcePositions.ts";
import { loadPosterTokenColors, type PosterTokenColors } from "./themes.ts";

/** The view type of the poster editor. */
const POSTER_VIEW_TYPE = "presmod.poster";

/** The time without a change before the poster editor renders the poster again. */
const CHANGE_DELAY_MILLISECONDS = 300;

/** The module that a poster editor shows. */
type PosterSource =
  /** The poster for a source module or test file, which can have unsaved content. */
  | { kind: "file"; root: string; filePath: string }
  /** The poster for a dotted module path without a file, such as a removed module. */
  | { kind: "module"; root: string; module: string };

/** The state that a new poster editor starts with. */
interface PosterState {
  /** Whether the editor keeps its module when the active editor changes. */
  locked: boolean;
  /** Whether the editor shows the diff page in place of the poster. */
  changes: boolean;
  /** The old revision for the diff page, or `undefined` for the `presmod.diffBase` setting. */
  base?: string;
  /**
   * The file that `presmod` renders the poster from, such as the test file for the
   * module, or `undefined` for the resource of the editor.
   */
  sourceFilePath?: string;
  /** The ID of the element to scroll to after the first render. */
  scrollId?: string;
}

/** The poster editor resource for a source file and the file to render the poster from. */
interface PosterTarget {
  /** The module file for the poster, which is the resource of the poster editor. */
  uri: vscode.Uri;
  /** The source file that the user selected, such as the test file for the module. */
  sourceFilePath: string;
}

/** A message from the webview script. */
type WebviewMessage =
  | { type: "ready" }
  | { type: "openPoster"; module: string; id: string }
  | { type: "openFile"; file: string; line: number }
  | { type: "revealWord"; file: string; line: number; words: string[]; index: number };

/** The changes mode of a closed poster editor, which the editor history restores. */
interface ClosedPosterState {
  /** Whether the editor showed the diff page. */
  changes: boolean;
  /** The old revision for the diff page, or `undefined` for the `presmod.diffBase` setting. */
  base?: string;
}

/** Returns the old revision for the changes mode from the `presmod.diffBase` setting. */
function findConfiguredBase(): string {
  return findDiffBase(vscode.workspace.getConfiguration("presmod").get<string>("diffBase", ""));
}

/** One poster editor, which shows a poster or the diff page for a module. */
class PosterPreview {
  /** Whether the editor keeps its module when the active editor changes. */
  locked: boolean;
  /** Whether the editor shows the diff page in place of the poster. */
  changes: boolean;
  /** The old revision for the diff page, or `undefined` for the `presmod.diffBase` setting. */
  base: string | undefined;
  /** The absolute paths of the files in the headings of the last rendered page. */
  pageFiles = new Set<string>();
  /** The last rendered HTML, which the webview receives when it is ready. */
  private html = "";
  /** The module name from the last rendered page, which the title contains. */
  private title: string | undefined;
  /** Whether the webview script has loaded and receives messages. */
  private ready = false;
  /** The ID of the element to scroll to with the next update in the webview. */
  private scrollId: string | undefined;
  /** The colors for the poster code, or `undefined` for the colors in the stylesheet. */
  private tokenColors: PosterTokenColors | undefined;
  /** The number of the last render request. An older result is ignored. */
  private request = 0;
  /** The webview panel. */
  readonly panel: vscode.WebviewPanel;
  /** The source file that is the resource of the editor. */
  readonly uri: vscode.Uri;
  /** The module that the editor shows. */
  source: PosterSource;
  /** The binary selection. */
  private readonly binaries: BinaryLocator;

  constructor(panel: vscode.WebviewPanel, source: PosterSource, binaries: BinaryLocator, state: PosterState, uri: vscode.Uri) {
    this.panel = panel;
    this.source = source;
    this.binaries = binaries;
    this.uri = uri;
    this.locked = state.locked;
    this.changes = state.changes;
    this.base = state.base;
    this.scrollId = state.scrollId;
    this.updateTitle();
  }

  /**
   * Sets the panel title from the module name in the last page, the lock state and the
   * old revision that a command selected. Before the first render, the title contains the
   * file name.
   */
  updateTitle(): void {
    const name = this.title ?? path.basename(this.uri.fsPath, path.extname(this.uri.fsPath));
    const kind = this.changes ? "Changes" : "Poster";
    const base = this.changes && this.base !== undefined ? ` (${this.base})` : "";
    this.panel.title = `${this.locked ? "[Locked] " : ""}${kind} ${name}${base}`;
  }

  /** Scrolls the webview to the element with the ID `id` after the next update. */
  scrollToId(id: string): void {
    this.scrollId = id;
    if (this.ready) {
      this.sendCurrentHtml();
    }
  }

  /**
   * Renders the poster and sends it to the webview. For a file, the unsaved content of
   * its open document is the input, so that the poster shows the changes as the user
   * types.
   */
  async render(): Promise<void> {
    const request = ++this.request;
    let html: string;
    try {
      const binary = await this.binaries.locateBinary();
      const { args, input } = this.changes ? await this.createDiffCommand(binary) : this.createShowCommand();
      const result = await runProcess(binary, args, this.source.root, input);
      html = result.status === 0 ? result.stdout : createErrorHtml(result.stderr);
      if (result.status === 0 && request === this.request) {
        const root = this.source.root;
        this.pageFiles = new Set([...findPageFiles(html)].map((file) => path.join(root, file)));
      }
    } catch (error) {
      html = createErrorHtml(String(error));
    }
    if (request === this.request) {
      this.html = html;
      this.title = findPageTitle(html) ?? this.title;
      this.updateTitle();
      if (this.ready) {
        this.sendCurrentHtml();
      }
    }
  }

  /** Returns the arguments and the standard input for `presmod show`. */
  private createShowCommand(): { args: string[]; input?: string } {
    const args = ["show", "--print", "--format", "html", "--quiet"];
    if (this.source.kind === "module") {
      return { args: [...args, this.source.module] };
    }
    const document = findOpenDocument(this.source.filePath);
    if (document === undefined) {
      return { args: [...args, this.source.filePath] };
    }
    return { args: [...args, "--stdin-filename", this.source.filePath], input: document.getText() };
  }

  /**
   * Returns the arguments and the standard input for `presmod diff`. A dotted module path
   * is converted to the module file through the JSON output, because `presmod diff`
   * selects modules by path.
   */
  private async createDiffCommand(binary: string): Promise<{ args: string[]; input?: string }> {
    const root = this.source.root;
    const base = this.base ?? findConfiguredBase();
    let filePath: string;
    if (this.source.kind === "file") {
      filePath = this.source.filePath;
    } else {
      const json = await runProcess(binary, ["--quiet", "diff", "--print", "--format", "json", base], root);
      const file = json.status === 0 ? findModuleFile(json.stdout, this.source.module) : undefined;
      if (file === undefined) {
        // An unchanged module has the same poster in both revisions.
        return this.createShowCommand();
      }
      filePath = path.join(root, file);
    }
    const document = findOpenDocument(filePath);
    return { args: createDiffArguments(base, filePath, document !== undefined), input: document?.getText() };
  }

  /** Marks the webview as ready and sends the code colors and the last rendered HTML. */
  receiveReady(): void {
    this.ready = true;
    this.sendTokenColors();
    this.sendCurrentHtml();
  }

  /**
   * Sends the last rendered HTML to the webview. The pending scroll target goes with the
   * first rendered page, because the element does not exist before.
   */
  private sendCurrentHtml(): void {
    const scrollId = this.html === "" ? undefined : this.scrollId;
    void this.panel.webview.postMessage({ type: "update", html: this.html, scrollId });
    if (scrollId !== undefined) {
      this.scrollId = undefined;
    }
  }

  /** Sets the colors for the poster code and sends them to the webview. */
  setTokenColors(colors: PosterTokenColors | undefined): void {
    this.tokenColors = colors;
    if (this.ready) {
      this.sendTokenColors();
    }
  }

  /** Sends the colors for the language of the module file to the webview. */
  private sendTokenColors(): void {
    const language = findSourceLanguage(this.uri.fsPath);
    const colors = language === undefined ? undefined : this.tokenColors?.[language];
    void this.panel.webview.postMessage({ type: "tokenColors", colors: colors ?? {} });
  }
}

/** Returns the open document for `filePath`, which can have unsaved content. */
function findOpenDocument(filePath: string): vscode.TextDocument | undefined {
  return vscode.workspace.textDocuments.find((candidate) => candidate.uri.fsPath === filePath);
}

/** Returns the HTML for an error message from `presmod`. */
function createErrorHtml(message: string): string {
  const escaped = message.trim().replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return `<p class="error">${escaped}</p>`;
}

/** Returns whether `tab` is a poster editor for `uri`. */
function isPosterTab(tab: vscode.Tab, uri: vscode.Uri): boolean {
  return (
    tab.input instanceof vscode.TabInputCustom &&
    tab.input.viewType === POSTER_VIEW_TYPE &&
    tab.input.uri.toString() === uri.toString()
  );
}

/**
 * Creates and updates the poster editors. A poster editor that is not locked follows the
 * active source file editor in another editor group, as the Markdown preview does.
 */
export class PosterPreviews implements vscode.CustomReadonlyEditorProvider, vscode.Disposable {
  /** The open poster editors. */
  private readonly previews = new Set<PosterPreview>();
  /** The poster editor that was active last, which the commands change. */
  private lastActive: PosterPreview | undefined;
  /** The state for each poster editor that the extension opens, by resource. */
  private readonly pendingStates = new Map<string, PosterState>();
  /** The changes mode of each closed poster editor, by resource, for the editor history. */
  private readonly closedStates = new Map<string, ClosedPosterState>();
  /** The pending render timer for each document. */
  private readonly timers = new Map<string, NodeJS.Timeout>();
  /** The colors for the poster code in the active color theme. */
  private tokenColors: PosterTokenColors | undefined;
  /** The event subscriptions. */
  private readonly subscriptions: vscode.Disposable[] = [];
  /** The extension context, which contains the path of the webview assets. */
  private readonly context: vscode.ExtensionContext;
  /** The binary selection. */
  private readonly binaries: BinaryLocator;

  constructor(context: vscode.ExtensionContext, binaries: BinaryLocator) {
    this.context = context;
    this.binaries = binaries;
    this.tokenColors = loadPosterTokenColors();
    this.subscriptions.push(
      vscode.window.registerCustomEditorProvider(POSTER_VIEW_TYPE, this, {
        webviewOptions: { retainContextWhenHidden: true },
        supportsMultipleEditorsPerDocument: true,
      }),
      vscode.window.onDidChangeActiveTextEditor((editor) => void this.followEditor(editor)),
      vscode.window.onDidChangeTextEditorSelection((event) => this.scrollToSelection(event.textEditor)),
      vscode.workspace.onDidChangeTextDocument((event) => this.scheduleRender(event.document)),
      vscode.workspace.onDidSaveTextDocument((document) => this.renderProject(document)),
      vscode.window.onDidChangeActiveColorTheme(() => this.updateTokenColors()),
      vscode.workspace.onDidChangeConfiguration((event) => {
        if (event.affectsConfiguration("workbench") || event.affectsConfiguration("editor.tokenColorCustomizations")) {
          this.updateTokenColors();
        }
      }),
    );
  }

  /** Returns a document for the source file at `uri`. The poster editor reads no content from it. */
  openCustomDocument(uri: vscode.Uri): vscode.CustomDocument {
    return { uri, dispose: () => undefined };
  }

  /** Sets up the webview for a new poster editor and renders its poster. */
  resolveCustomEditor(document: vscode.CustomDocument, panel: vscode.WebviewPanel): void {
    const media = vscode.Uri.joinPath(this.context.extensionUri, "media");
    panel.webview.options = { enableScripts: true, localResourceRoots: [media] };
    panel.webview.html = createWebviewHtml(panel.webview, media);
    // The tab shows the logo in the color of the icons in the current theme.
    panel.iconPath = {
      light: vscode.Uri.joinPath(media, "logo-for-light-theme.svg"),
      dark: vscode.Uri.joinPath(media, "logo-for-dark-theme.svg"),
    };
    const key = document.uri.toString();
    const root = findProjectRoot(document.uri.fsPath);
    const state = this.pendingStates.get(key) ?? { locked: false, changes: false, ...this.closedStates.get(key) };
    this.pendingStates.delete(key);
    const source: PosterSource = {
      kind: "file",
      root: root ?? path.dirname(document.uri.fsPath),
      filePath: state.sourceFilePath ?? document.uri.fsPath,
    };
    const preview = new PosterPreview(panel, source, this.binaries, state, document.uri);
    this.previews.add(preview);
    this.lastActive = preview;
    panel.onDidChangeViewState(() => {
      if (panel.active) {
        this.lastActive = preview;
      }
    });
    panel.onDidDispose(() => {
      this.previews.delete(preview);
      this.closedStates.set(key, { changes: preview.changes, base: preview.base });
      if (this.lastActive === preview) {
        this.lastActive = undefined;
      }
    });
    panel.webview.onDidReceiveMessage((message: WebviewMessage) => this.handleMessage(preview, message));
    preview.setTokenColors(this.tokenColors);
    void preview.render();
  }

  /**
   * Opens the poster for the active source file. In the active group, the command opens a
   * new poster editor beside the tab of the file. Beside the active group, a poster editor
   * that is not locked shows the poster in place of its module, as the Markdown preview
   * reuses its preview.
   */
  async openPoster(column: vscode.ViewColumn, changes = false): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (editor === undefined || !isSourceLanguage(editor.document.languageId)) {
      void vscode.window.showInformationMessage(`Open a ${SOURCE_LANGUAGE_NAMES} file to show its poster.`);
      return;
    }
    const root = findProjectRoot(editor.document.uri.fsPath);
    if (root === undefined) {
      void vscode.window.showErrorMessage("The file is not in a directory with a `pyproject.toml` or `Cargo.toml` file.");
      return;
    }
    const target = await this.resolvePosterTarget(root, editor.document.uri.fsPath);
    const state: PosterState = { locked: false, changes, sourceFilePath: target.sourceFilePath };
    if (column === vscode.ViewColumn.Active) {
      await this.openPosterEditor(target.uri, column, state, false, false);
    } else {
      await this.showInPoster(target.uri, column, state);
    }
  }

  /**
   * Returns the poster editor resource for the source file `filePath`. For a test file,
   * the resource is the module file for the poster that contains the tests.
   */
  private async resolvePosterTarget(root: string, filePath: string): Promise<PosterTarget> {
    const posterFile = await this.findPosterFile(root, [filePath]);
    return { uri: vscode.Uri.file(posterFile ?? filePath), sourceFilePath: filePath };
  }

  /**
   * Shows the poster for `uri` in the poster editor that is not locked, or in a new
   * poster editor in `column` when all poster editors are locked.
   */
  private async showInPoster(uri: vscode.Uri, column: vscode.ViewColumn, state: PosterState): Promise<void> {
    const existing = [...this.previews].find((preview) => !preview.locked && preview.panel.viewColumn !== undefined);
    if (existing !== undefined) {
      await this.replacePoster(existing, uri, state, true);
      return;
    }
    await this.openPosterEditor(uri, column, state, column === vscode.ViewColumn.Beside);
  }

  /**
   * Opens a poster editor for `uri` in `column` with `state`. When a poster editor for
   * `uri` is already open in the group, the group shows it with the new state. A preview
   * editor has a tab that the next preview editor in the group replaces.
   */
  private async openPosterEditor(
    uri: vscode.Uri,
    column: vscode.ViewColumn,
    state: PosterState,
    preserveFocus: boolean,
    preview = true,
  ): Promise<void> {
    const key = uri.toString();
    this.pendingStates.set(key, state);
    await vscode.commands.executeCommand("vscode.openWith", uri, POSTER_VIEW_TYPE, {
      viewColumn: column,
      preserveFocus,
      preview,
    });
    if (this.pendingStates.delete(key)) {
      // The group already contained a poster editor for `uri`, so no editor consumed the
      // state.
      const existing = [...this.previews].find((candidate) => candidate.uri.toString() === key && candidate.panel.visible);
      if (existing !== undefined) {
        this.applyState(existing, state);
      }
    }
  }

  /**
   * Sets the state of an open poster editor and renders it again when the mode, the old
   * revision or the source file changed.
   */
  private applyState(preview: PosterPreview, state: PosterState): void {
    preview.locked = state.locked;
    const filePath = state.sourceFilePath ?? preview.uri.fsPath;
    const sourceChanged = preview.source.kind !== "file" || preview.source.filePath !== filePath;
    if (preview.changes !== state.changes || preview.base !== state.base || sourceChanged) {
      preview.changes = state.changes;
      preview.base = state.base;
      preview.source = { kind: "file", root: preview.source.root, filePath };
      void preview.render();
    }
    preview.updateTitle();
    if (state.scrollId !== undefined) {
      preview.scrollToId(state.scrollId);
    }
  }

  /**
   * Opens the poster editor for `uri` in the group of `preview` and closes `preview`, so
   * that the group contains one poster editor that is not locked.
   */
  private async replacePoster(preview: PosterPreview, uri: vscode.Uri, state: PosterState, preserveFocus: boolean): Promise<void> {
    const column = preview.panel.viewColumn ?? vscode.ViewColumn.Beside;
    if (preview.uri.toString() === uri.toString()) {
      this.applyState(preview, state);
      preview.panel.reveal(column, preserveFocus);
      return;
    }
    await this.openPosterEditor(uri, column, state, preserveFocus);
    // A pinned tab stays open after the new editor opens.
    const group = vscode.window.tabGroups.all.find((candidate) => candidate.viewColumn === column);
    const oldTab = group?.tabs.find((tab) => isPosterTab(tab, preview.uri));
    if (oldTab !== undefined && this.previews.has(preview)) {
      await vscode.window.tabGroups.close(oldTab, true);
    }
  }

  /**
   * Switches the poster editor that was active last between the poster and the diff page.
   * Without a poster editor, the command opens one in the changes mode beside the editor.
   */
  togglePosterChanges(): void {
    const preview = this.lastActive;
    if (preview === undefined) {
      void this.openPoster(vscode.ViewColumn.Beside, true);
      return;
    }
    preview.changes = !preview.changes;
    preview.updateTitle();
    void preview.render();
  }

  /**
   * Opens the diff page for a source file beside the active group. The file is the
   * resource argument, such as a file in the Source Control view, or else the file of the
   * active editor. Without a source file, the diff page is for the top-level package of a
   * project. With `selectRevision` set, the user selects the old revision.
   */
  async showPosterChanges(resource?: unknown, selectRevision = false): Promise<void> {
    const uri = findResourceUri(resource) ?? findActiveSourceFile();
    if (uri !== undefined && !isSourceFile(uri.fsPath)) {
      void vscode.window.showInformationMessage(`presmod shows the poster changes for ${SOURCE_LANGUAGE_NAMES} files only.`);
      return;
    }
    const root = uri === undefined ? await this.selectProjectRoot() : findProjectRoot(uri.fsPath);
    if (root === undefined) {
      if (uri !== undefined) {
        void vscode.window.showErrorMessage("The file is not in a directory with a `pyproject.toml` or `Cargo.toml` file.");
      }
      return;
    }
    let base: string | undefined;
    if (selectRevision) {
      base = await pickRevision(root);
      if (base === undefined) {
        return;
      }
    }
    let target: PosterTarget | undefined;
    if (uri === undefined) {
      const file = await this.findPosterFile(root, []);
      target = file === undefined ? undefined : { uri: vscode.Uri.file(file), sourceFilePath: file };
    } else {
      target = await this.resolvePosterTarget(root, uri.fsPath);
    }
    if (target === undefined) {
      void vscode.window.showErrorMessage("presmod found no top-level package in the project.");
      return;
    }
    const state: PosterState = { locked: false, changes: true, base, sourceFilePath: target.sourceFilePath };
    await this.showInPoster(target.uri, vscode.ViewColumn.Beside, state);
  }

  /** Opens the poster for the top-level package of a project in a new tab in the active group. */
  async openProjectPoster(): Promise<void> {
    const root = await this.selectProjectRoot();
    if (root === undefined) {
      return;
    }
    const file = await this.findPosterFile(root, []);
    if (file === undefined) {
      void vscode.window.showErrorMessage("presmod found no top-level package in the project.");
      return;
    }
    await this.openPosterEditor(vscode.Uri.file(file), vscode.ViewColumn.Active, { locked: false, changes: false }, false, false);
  }

  /**
   * Returns the project root for the file of the active editor. Without such a root, the
   * user selects one of the directories with a `pyproject.toml`, `Cargo.toml` or
   * `package.json` file in the workspace.
   * Returns `undefined` when the workspace has no project or the user cancels.
   */
  private async selectProjectRoot(): Promise<string | undefined> {
    const input = vscode.window.tabGroups.activeTabGroup.activeTab?.input;
    const activeUri =
      input instanceof vscode.TabInputText || input instanceof vscode.TabInputCustom ? input.uri : undefined;
    const activeRoot = activeUri?.scheme === "file" ? findProjectRoot(activeUri.fsPath) : undefined;
    if (activeRoot !== undefined) {
      return activeRoot;
    }
    const files = await vscode.workspace.findFiles(
      "**/{pyproject.toml,Cargo.toml,package.json}",
      "**/{node_modules,.git,.venv,venv,.tox,target}/**",
    );
    const roots = [...new Set(files.map((file) => path.dirname(file.fsPath)))].sort();
    if (roots.length === 0) {
      void vscode.window.showErrorMessage("The workspace contains no `pyproject.toml`, `Cargo.toml` or `package.json` file.");
      return undefined;
    }
    if (roots.length === 1) {
      return roots[0];
    }
    const items = roots.map((root) => ({
      label: path.basename(root),
      description: vscode.workspace.asRelativePath(vscode.Uri.file(root), true),
      root,
    }));
    const selected = await vscode.window.showQuickPick(items, { placeHolder: "Select a project" });
    return selected?.root;
  }

  /** Locks or unlocks the poster editor that was active last. */
  togglePosterLocking(): void {
    const preview = this.lastActive;
    if (preview === undefined) {
      return;
    }
    preview.locked = !preview.locked;
    preview.updateTitle();
  }

  /**
   * Returns the module file for the poster that `presmod show` renders with the module
   * arguments `modules`, or `undefined` when the poster has no module file.
   */
  private async findPosterFile(root: string, modules: string[]): Promise<string | undefined> {
    try {
      const binary = await this.binaries.locateBinary();
      const result = await runProcess(binary, ["show", "--print", "--format", "html", "--quiet", ...modules], root);
      const file = result.status === 0 ? findPosterFile(result.stdout) : undefined;
      return file === undefined ? undefined : path.join(root, file);
    } catch {
      return undefined;
    }
  }

  /** Handles a message from the webview script of `preview`. */
  private async handleMessage(preview: PosterPreview, message: WebviewMessage): Promise<void> {
    if (message.type === "ready") {
      preview.receiveReady();
    } else if (message.type === "openPoster") {
      await this.openLinkedPoster(preview, message.module, message.id);
    } else if (message.type === "openFile") {
      await openFileAtLine(path.join(preview.source.root, message.file), message.line);
    } else if (message.type === "revealWord") {
      const filePath = path.join(preview.source.root, message.file);
      await revealWord(filePath, message.line, message.words, message.index);
    }
  }

  /**
   * Opens the poster for the module of a link in a poster editor, in the same group. The
   * new editor has the state of `preview`. A poster editor that is not locked is closed,
   * and a locked poster editor stays open. A module without a file, such as a module that
   * a diff page shows as removed, opens in `preview` itself.
   */
  private async openLinkedPoster(preview: PosterPreview, module: string, id: string): Promise<void> {
    const file = await this.findPosterFile(preview.source.root, [module]);
    const state: PosterState = { locked: preview.locked, changes: preview.changes, base: preview.base, scrollId: id };
    const column = preview.panel.viewColumn;
    if (file === undefined || column === undefined) {
      preview.source = { kind: "module", root: preview.source.root, module };
      preview.scrollToId(id);
      await preview.render();
      return;
    }
    if (preview.locked) {
      await this.openPosterEditor(vscode.Uri.file(file), column, state, false);
    } else {
      await this.replacePoster(preview, vscode.Uri.file(file), state, false);
    }
  }

  /**
   * Shows the poster for the new active editor in each poster editor that is not locked
   * and visible in another group. Each group keeps one such poster editor.
   *
   * A poster editor whose page contains the file of the editor, such as the test file
   * for the module, keeps its page and its scroll position. It renders the page again
   * from the file of the editor, so that the page shows the unsaved changes in it.
   */
  private async followEditor(editor: vscode.TextEditor | undefined): Promise<void> {
    if (editor === undefined || !isSourceLanguage(editor.document.languageId) || editor.document.uri.scheme !== "file") {
      return;
    }
    const filePath = editor.document.uri.fsPath;
    const root = findProjectRoot(filePath);
    if (root === undefined) {
      return;
    }
    const followers = [...this.previews].filter(
      (preview) => !preview.locked && preview.panel.visible && preview.panel.viewColumn !== editor.viewColumn,
    );
    const columns = new Set<vscode.ViewColumn>();
    let target: PosterTarget | undefined;
    for (const preview of followers) {
      const column = preview.panel.viewColumn;
      if (column === undefined || columns.has(column)) {
        continue;
      }
      columns.add(column);
      if (preview.source.root === root && (preview.uri.fsPath === filePath || preview.pageFiles.has(filePath))) {
        if (preview.source.kind !== "file" || preview.source.filePath !== filePath) {
          preview.source = { kind: "file", root, filePath };
          void preview.render();
        }
        continue;
      }
      target ??= await this.resolvePosterTarget(root, filePath);
      const state: PosterState = {
        locked: false,
        changes: preview.changes,
        base: preview.base,
        sourceFilePath: target.sourceFilePath,
      };
      await this.replacePoster(preview, target.uri, state, true);
    }
  }

  /** Scrolls each poster editor to the heading for the cursor line in `editor`. */
  private scrollToSelection(editor: vscode.TextEditor): void {
    if (!isSourceLanguage(editor.document.languageId)) {
      return;
    }
    const filePath = editor.document.uri.fsPath;
    for (const preview of this.previews) {
      void preview.panel.webview.postMessage({
        type: "scrollToLine",
        file: createProjectPath(preview.source.root, filePath),
        line: editor.selection.active.line + 1,
      });
    }
  }

  /** Renders the poster editors for `document` again after the change delay. */
  private scheduleRender(document: vscode.TextDocument): void {
    if (!isSourceLanguage(document.languageId) || document.uri.scheme !== "file") {
      return;
    }
    const filePath = document.uri.fsPath;
    const affected = [...this.previews].filter(
      (preview) => preview.source.kind === "file" && preview.source.filePath === filePath,
    );
    if (affected.length === 0) {
      return;
    }
    const key = document.uri.toString();
    clearTimeout(this.timers.get(key));
    this.timers.set(
      key,
      setTimeout(() => {
        this.timers.delete(key);
        affected.forEach((preview) => void preview.render());
      }, CHANGE_DELAY_MILLISECONDS),
    );
  }

  /**
   * Renders each poster editor in the project of a saved file again, because a change in
   * one file can change the poster for another module.
   */
  private renderProject(document: vscode.TextDocument): void {
    const root = findProjectRoot(document.uri.fsPath);
    for (const preview of this.previews) {
      if (preview.source.root === root) {
        void preview.render();
      }
    }
  }

  /** Reads the colors for the poster code again and sends them to each poster editor. */
  private updateTokenColors(): void {
    this.tokenColors = loadPosterTokenColors();
    this.previews.forEach((preview) => preview.setTokenColors(this.tokenColors));
  }

  dispose(): void {
    this.timers.forEach((timer) => clearTimeout(timer));
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }
}

/** Opens the file at `filePath` with the cursor at the 1-based `line`. */
async function openFileAtLine(filePath: string, line: number): Promise<void> {
  const lineIndex = Math.max(line - 1, 0);
  await openFileAtRange(filePath, new vscode.Range(lineIndex, 0, lineIndex, 0));
}

/**
 * Opens the file at `filePath` with `selection` selected, in the group that shows the
 * file or else in the first group.
 */
async function openFileAtRange(filePath: string, selection: vscode.Range): Promise<void> {
  const uri = vscode.Uri.file(filePath);
  const editorColumn = vscode.window.visibleTextEditors.find(
    (editor) => editor.document.uri.fsPath === uri.fsPath,
  )?.viewColumn;
  await vscode.window.showTextDocument(uri, { viewColumn: editorColumn ?? vscode.ViewColumn.One, selection });
}

/**
 * Opens the file at `filePath` with the word `words[index]` selected. The words are the
 * words of a block on the poster, and `line` is the 1-based line of the heading above
 * the block. Without a match in the file, the cursor is at the heading line.
 */
async function revealWord(filePath: string, line: number, words: string[], index: number): Promise<void> {
  let text = findOpenDocument(filePath)?.getText();
  if (text === undefined) {
    try {
      text = await readFile(filePath, "utf8");
    } catch {
      text = undefined;
    }
  }
  const position = text === undefined ? undefined : findWordPosition(text, Math.max(line - 1, 0), words, index);
  if (position === undefined) {
    await openFileAtLine(filePath, line);
    return;
  }
  const end = position.column + words[index].length;
  await openFileAtRange(filePath, new vscode.Range(position.line, position.column, position.line, end));
}

/** Returns the URI of a resource from a command argument, such as a Source Control resource. */
function findResourceUri(resource: unknown): vscode.Uri | undefined {
  if (resource instanceof vscode.Uri) {
    return resource;
  }
  if (typeof resource === "object" && resource !== null && "resourceUri" in resource) {
    const uri = (resource as vscode.SourceControlResourceState).resourceUri;
    return uri instanceof vscode.Uri ? uri : undefined;
  }
  return undefined;
}

/**
 * Returns the file of the active editor when it is a source file, also for a poster
 * editor, or `undefined` for another editor.
 */
function findActiveSourceFile(): vscode.Uri | undefined {
  const input = vscode.window.tabGroups.activeTabGroup.activeTab?.input;
  const uri = input instanceof vscode.TabInputText || input instanceof vscode.TabInputCustom ? input.uri : undefined;
  return uri !== undefined && uri.scheme === "file" && isSourceFile(uri.fsPath) ? uri : undefined;
}

/**
 * Asks the user for the old revision for the poster changes. The list contains `HEAD`,
 * the branches, the tags and the recent commits, and the user can also type a revision.
 * Returns `undefined` when the user cancels.
 */
async function pickRevision(root: string): Promise<string | undefined> {
  let choices = [{ revision: "HEAD", description: "Last commit" }];
  try {
    choices = await listRevisions(root);
  } catch {
    // Outside a Git repository, the list contains only `HEAD` and `presmod` reports the error.
  }
  const quickPick = vscode.window.createQuickPick();
  quickPick.title = "Poster changes";
  quickPick.placeholder = "Select or type the old revision";
  quickPick.items = choices.map((choice) => ({ label: choice.revision, description: choice.description }));
  return new Promise((resolve) => {
    quickPick.onDidAccept(() => {
      const revision = quickPick.selectedItems[0]?.label ?? quickPick.value.trim();
      resolve(revision === "" ? undefined : revision);
      quickPick.hide();
    });
    quickPick.onDidHide(() => {
      resolve(undefined);
      quickPick.dispose();
    });
    quickPick.show();
  });
}

/**
 * Returns the webview document. The poster is inserted by the script, so that an update
 * keeps the scroll position.
 */
function createWebviewHtml(webview: vscode.Webview, media: vscode.Uri): string {
  const nonce = randomBytes(16).toString("base64");
  const stylesheet = webview.asWebviewUri(vscode.Uri.joinPath(media, "preview.css"));
  const diffStylesheet = webview.asWebviewUri(vscode.Uri.joinPath(media, "diff.css"));
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "preview.js"));
  const policy = [
    "default-src 'none'",
    `style-src ${webview.cspSource}`,
    `img-src ${webview.cspSource} https: data:`,
    `script-src 'nonce-${nonce}'`,
  ].join("; ");
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${policy}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="${stylesheet}">
<link rel="stylesheet" href="${diffStylesheet}">
</head>
<body>
<div id="poster"></div>
<script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}
