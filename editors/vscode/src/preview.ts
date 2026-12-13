/**
 * Contains the poster editor, a custom editor for Python files that shows the poster for
 * the module or, in the changes mode, the diff page for the module.
 *
 * Each poster editor has a Python file as its resource. Because of this, the editor
 * history, the back and forward commands and the Explorer selection include the posters
 * as they include the editors for the files.
 */

import { randomBytes } from "node:crypto";
import * as path from "node:path";
import * as vscode from "vscode";

import type { BinaryLocator } from "./binary.ts";
import { findPageTitle, findPosterFile } from "./pages.ts";
import { createProjectPath, findProjectRoot } from "./projects.ts";
import { createDiffArguments, findDiffBase, findModuleFile } from "./revisions.ts";
import { runProcess } from "./runner.ts";
import { loadPosterTokenColors } from "./themes.ts";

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
  /** The ID of the element to scroll to after the first render. */
  scrollId?: string;
}

/** A message from the webview script. */
type WebviewMessage =
  | { type: "ready" }
  | { type: "openPoster"; module: string; id: string }
  | { type: "openFile"; file: string; line: number };

/** Returns the old revision for the changes mode from the `presmod.diffBase` setting. */
function findConfiguredBase(root: string): Promise<string> {
  const configuredBase = vscode.workspace.getConfiguration("presmod").get<string>("diffBase", "");
  return findDiffBase(root, configuredBase);
}

/** One poster editor, which shows a poster or the diff page for a module. */
class PosterPreview {
  /** Whether the editor keeps its module when the active editor changes. */
  locked: boolean;
  /** Whether the editor shows the diff page in place of the poster. */
  changes: boolean;
  /** The last rendered HTML, which the webview receives when it is ready. */
  private html = "";
  /** The module name from the last rendered page, which the title contains. */
  private title: string | undefined;
  /** Whether the webview script has loaded and receives messages. */
  private ready = false;
  /** The ID of the element to scroll to with the next update in the webview. */
  private scrollId: string | undefined;
  /** The colors for the poster code, or `undefined` for the colors in the stylesheet. */
  private tokenColors: Record<string, string> | undefined;
  /** The number of the last render request. An older result is ignored. */
  private request = 0;
  /** The webview panel. */
  readonly panel: vscode.WebviewPanel;
  /** The Python file that is the resource of the editor. */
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
    this.scrollId = state.scrollId;
    this.updateTitle();
  }

  /**
   * Sets the panel title from the module name in the last page and the lock state. Before
   * the first render, the title contains the file name.
   */
  updateTitle(): void {
    const name =
      this.title ?? (this.source.kind === "file" ? path.basename(this.source.filePath, ".py") : this.source.module);
    const kind = this.changes ? "Changes" : "Poster";
    this.panel.title = `${this.locked ? "[Locked] " : ""}${kind} ${name}`;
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
    const base = await findConfiguredBase(root);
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
    void this.panel.webview.postMessage({ type: "tokenColors", colors: this.tokenColors ?? {} });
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
  setTokenColors(colors: Record<string, string> | undefined): void {
    this.tokenColors = colors;
    if (this.ready) {
      void this.panel.webview.postMessage({ type: "tokenColors", colors: colors ?? {} });
    }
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
 * active Python editor in another editor group, as the Markdown preview does.
 */
export class PosterPreviews implements vscode.CustomReadonlyEditorProvider, vscode.Disposable {
  /** The open poster editors. */
  private readonly previews = new Set<PosterPreview>();
  /** The poster editor that was active last, which the commands change. */
  private lastActive: PosterPreview | undefined;
  /** The state for each poster editor that the extension opens, by resource. */
  private readonly pendingStates = new Map<string, PosterState>();
  /** The changes mode of each closed poster editor, by resource, for the editor history. */
  private readonly closedChanges = new Map<string, boolean>();
  /** The pending render timer for each document. */
  private readonly timers = new Map<string, NodeJS.Timeout>();
  /** The colors for the poster code in the active color theme. */
  private tokenColors: Record<string, string> | undefined;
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

  /** Returns a document for the Python file at `uri`. The poster editor reads no content from it. */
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
    const state = this.pendingStates.get(key) ?? { locked: false, changes: this.closedChanges.get(key) ?? false };
    this.pendingStates.delete(key);
    const source: PosterSource = { kind: "file", root: root ?? path.dirname(document.uri.fsPath), filePath: document.uri.fsPath };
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
      this.closedChanges.set(key, preview.changes);
      if (this.lastActive === preview) {
        this.lastActive = undefined;
      }
    });
    panel.webview.onDidReceiveMessage((message: WebviewMessage) => this.handleMessage(preview, message));
    preview.setTokenColors(this.tokenColors);
    void preview.render();
  }

  /**
   * Opens the poster for the active Python file in `column`. A poster editor that is not
   * locked shows the poster in place of its module, as the Markdown preview reuses its
   * preview.
   */
  async openPoster(column: vscode.ViewColumn, changes = false): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (editor === undefined || editor.document.languageId !== "python") {
      void vscode.window.showInformationMessage("Open a Python file to show its poster.");
      return;
    }
    if (findProjectRoot(editor.document.uri.fsPath) === undefined) {
      void vscode.window.showErrorMessage("The file is not in a directory with a `pyproject.toml` file.");
      return;
    }
    await this.showInPoster(editor.document.uri, column, changes);
  }

  /**
   * Shows the poster for `uri` in the poster editor that is not locked, or in a new
   * poster editor in `column` when all poster editors are locked.
   */
  private async showInPoster(uri: vscode.Uri, column: vscode.ViewColumn, changes: boolean): Promise<void> {
    const existing = [...this.previews].find((preview) => !preview.locked);
    if (existing !== undefined && existing.panel.viewColumn !== undefined) {
      await this.replacePoster(existing, uri, { locked: false, changes }, true);
      return;
    }
    await this.openPosterEditor(uri, column, { locked: false, changes }, column === vscode.ViewColumn.Beside);
  }

  /**
   * Opens a poster editor for `uri` in `column` with `state`. When a poster editor for
   * `uri` is already open in the group, the group shows it with the new state.
   */
  private async openPosterEditor(
    uri: vscode.Uri,
    column: vscode.ViewColumn,
    state: PosterState,
    preserveFocus: boolean,
  ): Promise<void> {
    const key = uri.toString();
    this.pendingStates.set(key, state);
    await vscode.commands.executeCommand("vscode.openWith", uri, POSTER_VIEW_TYPE, {
      viewColumn: column,
      preserveFocus,
      preview: true,
    });
    if (this.pendingStates.delete(key)) {
      // The group already contained a poster editor for `uri`, so no editor consumed the
      // state.
      const existing = [...this.previews].find((preview) => preview.uri.toString() === key && preview.panel.visible);
      if (existing !== undefined) {
        this.applyState(existing, state);
      }
    }
  }

  /** Sets the state of an open poster editor and renders it again when the mode changed. */
  private applyState(preview: PosterPreview, state: PosterState): void {
    preview.locked = state.locked;
    if (preview.changes !== state.changes) {
      preview.changes = state.changes;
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
   * Opens the diff page for the top-level package of the project of the active editor in
   * the poster editor.
   */
  async showPosterChanges(): Promise<void> {
    const filePath =
      vscode.window.activeTextEditor?.document.uri.fsPath ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const root =
      filePath === undefined
        ? undefined
        : (findProjectRoot(filePath) ?? findProjectRoot(path.join(filePath, "pyproject.toml")));
    if (root === undefined) {
      void vscode.window.showErrorMessage("Open a file in a directory with a `pyproject.toml` file.");
      return;
    }
    const file = await this.findPosterFile(root, []);
    if (file === undefined) {
      void vscode.window.showErrorMessage("presmod found no top-level package in the project.");
      return;
    }
    await this.showInPoster(vscode.Uri.file(file), vscode.ViewColumn.Beside, true);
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
    const state: PosterState = { locked: preview.locked, changes: preview.changes, scrollId: id };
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
   */
  private async followEditor(editor: vscode.TextEditor | undefined): Promise<void> {
    if (editor === undefined || editor.document.languageId !== "python" || editor.document.uri.scheme !== "file") {
      return;
    }
    if (findProjectRoot(editor.document.uri.fsPath) === undefined) {
      return;
    }
    const followers = [...this.previews].filter(
      (preview) => !preview.locked && preview.panel.visible && preview.panel.viewColumn !== editor.viewColumn,
    );
    const columns = new Set<vscode.ViewColumn>();
    for (const preview of followers) {
      const column = preview.panel.viewColumn;
      if (column === undefined || columns.has(column)) {
        continue;
      }
      columns.add(column);
      await this.replacePoster(preview, editor.document.uri, { locked: false, changes: preview.changes }, true);
    }
  }

  /** Scrolls each poster editor to the heading for the cursor line in `editor`. */
  private scrollToSelection(editor: vscode.TextEditor): void {
    if (editor.document.languageId !== "python") {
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
    if (document.languageId !== "python" || document.uri.scheme !== "file") {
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
  const uri = vscode.Uri.file(filePath);
  const lineIndex = Math.max(line - 1, 0);
  const editorColumn = vscode.window.visibleTextEditors.find(
    (editor) => editor.document.uri.fsPath === uri.fsPath,
  )?.viewColumn;
  await vscode.window.showTextDocument(uri, {
    viewColumn: editorColumn ?? vscode.ViewColumn.One,
    selection: new vscode.Range(lineIndex, 0, lineIndex, 0),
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
