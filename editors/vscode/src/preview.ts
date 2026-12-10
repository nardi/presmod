/** Contains the poster preview, a webview that shows the poster for a Python module. */

import { randomBytes } from "node:crypto";
import * as path from "node:path";
import * as vscode from "vscode";

import type { BinaryLocator } from "./binary.ts";
import { createProjectPath, findProjectRoot } from "./projects.ts";
import { runProcess } from "./runner.ts";

/** The time without a change before the preview renders the poster again. */
const CHANGE_DELAY_MILLISECONDS = 300;

/** The module that a preview shows. */
type PosterSource =
  /** The poster for a source module or test file, which can have unsaved content. */
  | { kind: "file"; root: string; filePath: string }
  /** The poster for a dotted module path, from a link in another poster. */
  | { kind: "module"; root: string; module: string };

/** A message from the webview script. */
type WebviewMessage =
  | { type: "ready" }
  | { type: "openPoster"; module: string; id: string }
  | { type: "openFile"; file: string; line: number };

/** One webview panel that shows a poster. */
class PosterPreview {
  /** Whether the preview keeps its module when the active editor changes. */
  locked = false;
  /** The last rendered HTML, which the webview receives when it is ready. */
  private html = "";
  /** The number of the last render request. An older result is ignored. */
  private request = 0;
  /** The webview panel. */
  readonly panel: vscode.WebviewPanel;
  /** The module that the preview shows. */
  source: PosterSource;
  /** The binary selection. */
  private readonly binaries: BinaryLocator;

  constructor(panel: vscode.WebviewPanel, source: PosterSource, binaries: BinaryLocator) {
    this.panel = panel;
    this.source = source;
    this.binaries = binaries;
    this.updateTitle();
  }

  /** Sets the panel title from the module and the lock state. */
  updateTitle(): void {
    const name =
      this.source.kind === "file" ? path.basename(this.source.filePath, ".py") : this.source.module;
    this.panel.title = `${this.locked ? "[Locked] " : ""}Poster ${name}`;
  }

  /**
   * Renders the poster and sends it to the webview. For a file, the unsaved content of
   * its open document is the input, so that the poster shows the changes as the user
   * types.
   */
  async render(): Promise<void> {
    const request = ++this.request;
    const args = ["show", "--print", "--format", "html", "--quiet"];
    let input: string | undefined;
    if (this.source.kind === "file") {
      const filePath = this.source.filePath;
      const document = vscode.workspace.textDocuments.find((candidate) => candidate.uri.fsPath === filePath);
      if (document !== undefined) {
        args.push("--stdin-filename", filePath);
        input = document.getText();
      } else {
        args.push(filePath);
      }
    } else {
      args.push(this.source.module);
    }
    let html: string;
    try {
      const binary = await this.binaries.locateBinary();
      const result = await runProcess(binary, args, this.source.root, input);
      html = result.status === 0 ? result.stdout : createErrorHtml(result.stderr);
    } catch (error) {
      html = createErrorHtml(String(error));
    }
    if (request === this.request) {
      this.html = html;
      void this.panel.webview.postMessage({ type: "update", html });
    }
  }

  /** Sends the last rendered HTML to a webview that just loaded its script. */
  sendCurrentHtml(): void {
    void this.panel.webview.postMessage({ type: "update", html: this.html });
  }
}

/** Returns the HTML for an error message from `presmod`. */
function createErrorHtml(message: string): string {
  const escaped = message.trim().replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return `<p class="error">${escaped}</p>`;
}

/**
 * Creates and updates the poster previews. A preview that is not locked follows the
 * active Python editor, as the Markdown preview does.
 */
export class PosterPreviews implements vscode.Disposable {
  /** The open previews. */
  private readonly previews = new Set<PosterPreview>();
  /** The preview that was active last, which the lock command toggles. */
  private lastActive: PosterPreview | undefined;
  /** The pending render timer for each document. */
  private readonly timers = new Map<string, NodeJS.Timeout>();
  /** The event subscriptions. */
  private readonly subscriptions: vscode.Disposable[] = [];
  /** The extension context, which contains the path of the webview assets. */
  private readonly context: vscode.ExtensionContext;
  /** The binary selection. */
  private readonly binaries: BinaryLocator;

  constructor(context: vscode.ExtensionContext, binaries: BinaryLocator) {
    this.context = context;
    this.binaries = binaries;
    this.subscriptions.push(
      vscode.window.onDidChangeActiveTextEditor((editor) => this.followEditor(editor)),
      vscode.window.onDidChangeTextEditorSelection((event) => this.scrollToSelection(event.textEditor)),
      vscode.workspace.onDidChangeTextDocument((event) => this.scheduleRender(event.document)),
      vscode.workspace.onDidSaveTextDocument((document) => this.renderProject(document)),
    );
  }

  /**
   * Opens the poster for the active Python file in `column`. An unlocked preview is
   * reused, as the Markdown preview reuses its preview.
   */
  openPoster(column: vscode.ViewColumn): void {
    const editor = vscode.window.activeTextEditor;
    if (editor === undefined || editor.document.languageId !== "python") {
      void vscode.window.showInformationMessage("Open a Python file to show its poster.");
      return;
    }
    const source = createFileSource(editor.document.uri.fsPath);
    if (source === undefined) {
      void vscode.window.showErrorMessage("The file is not in a directory with a `pyproject.toml` file.");
      return;
    }
    const existing = [...this.previews].find((preview) => !preview.locked);
    if (existing !== undefined) {
      existing.source = source;
      existing.updateTitle();
      existing.panel.reveal(column, true);
      void existing.render();
      return;
    }
    this.createPreview(source, column);
  }

  /** Locks or unlocks the preview that was active last. */
  togglePosterLocking(): void {
    const preview = this.lastActive;
    if (preview === undefined) {
      return;
    }
    preview.locked = !preview.locked;
    preview.updateTitle();
  }

  /** Creates a webview panel for a new preview. */
  private createPreview(source: PosterSource, column: vscode.ViewColumn): void {
    const media = vscode.Uri.joinPath(this.context.extensionUri, "media");
    const panel = vscode.window.createWebviewPanel(
      "presmod.poster",
      "Poster",
      { viewColumn: column, preserveFocus: true },
      { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [media] },
    );
    const preview = new PosterPreview(panel, source, this.binaries);
    panel.webview.html = createWebviewHtml(panel.webview, media);
    this.previews.add(preview);
    this.lastActive = preview;
    panel.onDidChangeViewState(() => {
      if (panel.active) {
        this.lastActive = preview;
      }
    });
    panel.onDidDispose(() => {
      this.previews.delete(preview);
      if (this.lastActive === preview) {
        this.lastActive = undefined;
      }
    });
    panel.webview.onDidReceiveMessage((message: WebviewMessage) => this.handleMessage(preview, message));
    void preview.render();
  }

  /** Handles a message from the webview script of `preview`. */
  private async handleMessage(preview: PosterPreview, message: WebviewMessage): Promise<void> {
    if (message.type === "ready") {
      preview.sendCurrentHtml();
    } else if (message.type === "openPoster") {
      preview.source = { kind: "module", root: preview.source.root, module: message.module };
      preview.updateTitle();
      await preview.render();
      void preview.panel.webview.postMessage({ type: "scrollToId", id: message.id });
    } else if (message.type === "openFile") {
      const uri = vscode.Uri.file(path.join(preview.source.root, message.file));
      const line = Math.max(message.line - 1, 0);
      const editorColumn = vscode.window.visibleTextEditors.find(
        (editor) => editor.document.uri.fsPath === uri.fsPath,
      )?.viewColumn;
      await vscode.window.showTextDocument(uri, {
        viewColumn: editorColumn ?? vscode.ViewColumn.One,
        selection: new vscode.Range(line, 0, line, 0),
      });
    }
  }

  /** Shows the poster for the new active editor in each unlocked preview. */
  private followEditor(editor: vscode.TextEditor | undefined): void {
    if (editor === undefined || editor.document.languageId !== "python" || editor.document.uri.scheme !== "file") {
      return;
    }
    const source = createFileSource(editor.document.uri.fsPath);
    if (source === undefined) {
      return;
    }
    for (const preview of this.previews) {
      if (!preview.locked) {
        preview.source = source;
        preview.updateTitle();
        void preview.render();
      }
    }
  }

  /** Scrolls each preview to the heading for the cursor line in `editor`. */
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

  /** Renders the previews for `document` again after the change delay. */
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
   * Renders each preview in the project of a saved file again, because a change in one
   * file can change the poster for another module.
   */
  private renderProject(document: vscode.TextDocument): void {
    const root = findProjectRoot(document.uri.fsPath);
    for (const preview of this.previews) {
      if (preview.source.root === root) {
        void preview.render();
      }
    }
  }

  dispose(): void {
    this.timers.forEach((timer) => clearTimeout(timer));
    this.subscriptions.forEach((subscription) => subscription.dispose());
    this.previews.forEach((preview) => preview.panel.dispose());
  }
}

/** Returns the poster source for a Python file, or `undefined` outside a project. */
function createFileSource(filePath: string): PosterSource | undefined {
  const root = findProjectRoot(filePath);
  return root === undefined ? undefined : { kind: "file", root, filePath };
}

/**
 * Returns the webview document. The poster is inserted by the script, so that an update
 * keeps the scroll position.
 */
function createWebviewHtml(webview: vscode.Webview, media: vscode.Uri): string {
  const nonce = randomBytes(16).toString("base64");
  const stylesheet = webview.asWebviewUri(vscode.Uri.joinPath(media, "preview.css"));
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
</head>
<body>
<div id="poster"></div>
<script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}
