/** Contains the diagnostics for the rule violations that `presmod check` reports. */

import * as path from "node:path";
import * as vscode from "vscode";

import type { BinaryLocator } from "./binary.ts";
import { findProjectRoot, isProjectFile, isSourceLanguage } from "./projects.ts";
import { runProcess } from "./runner.ts";
import { groupViolationsByPath, parseViolations, type LocatedViolation } from "./violations.ts";

/** The time without a change before the check for an edited file starts. */
const CHANGE_DELAY_MILLISECONDS = 300;

/**
 * Runs `presmod check` and shows the rule violations as diagnostics.
 *
 * A check of a workspace folder replaces the diagnostics for all files in the folder. A
 * check of one edited file replaces only the diagnostics for that file.
 */
export class ViolationDiagnostics implements vscode.Disposable {
  /** The diagnostics for all files. */
  private readonly collection = vscode.languages.createDiagnosticCollection("presmod");
  /** The files with diagnostics from the last check of each workspace folder. */
  private readonly folderFiles = new Map<string, vscode.Uri[]>();
  /** The pending timer for each edited document. */
  private readonly timers = new Map<string, NodeJS.Timeout>();
  /**
   * The number of the last check request for each folder and each document. A result for
   * an older request is ignored, so that a slow check cannot replace a newer result.
   */
  private readonly requests = new Map<string, number>();
  /** The event subscriptions. */
  private readonly subscriptions: vscode.Disposable[] = [];
  /** The binary selection. */
  private readonly binaries: BinaryLocator;
  /** The output channel for the error messages from failed checks. */
  private readonly output: vscode.OutputChannel;

  constructor(binaries: BinaryLocator, output: vscode.OutputChannel) {
    this.binaries = binaries;
    this.output = output;
    this.subscriptions.push(
      this.collection,
      vscode.workspace.onDidSaveTextDocument((document) => this.handleSave(document)),
      vscode.workspace.onDidChangeTextDocument((event) => this.scheduleDocumentCheck(event.document)),
      vscode.workspace.onDidChangeWorkspaceFolders((event) => {
        event.removed.forEach((folder) => this.clearFolder(folder));
        event.added.forEach((folder) => void this.checkFolder(folder));
      }),
    );
    for (const folder of vscode.workspace.workspaceFolders ?? []) {
      void this.checkFolder(folder);
    }
  }

  /** Checks the workspace folder again after a source file or a project file is saved. */
  private handleSave(document: vscode.TextDocument): void {
    const isSource = isSourceLanguage(document.languageId);
    const isSettings = isProjectFile(document.uri.fsPath);
    const folder = vscode.workspace.getWorkspaceFolder(document.uri);
    if ((isSource || isSettings) && folder !== undefined) {
      void this.checkFolder(folder);
    }
  }

  /** Starts a check of the unsaved content of `document` after the change delay. */
  private scheduleDocumentCheck(document: vscode.TextDocument): void {
    if (!isSourceLanguage(document.languageId) || document.uri.scheme !== "file") {
      return;
    }
    const key = document.uri.toString();
    clearTimeout(this.timers.get(key));
    this.timers.set(
      key,
      setTimeout(() => {
        this.timers.delete(key);
        void this.checkDocument(document);
      }, CHANGE_DELAY_MILLISECONDS),
    );
  }

  /** Returns the number for a new request with `key`. */
  private startRequest(key: string): number {
    const request = (this.requests.get(key) ?? 0) + 1;
    this.requests.set(key, request);
    return request;
  }

  /** Runs `presmod check` in a workspace folder and replaces its diagnostics. */
  async checkFolder(folder: vscode.WorkspaceFolder): Promise<void> {
    const key = `folder:${folder.uri.toString()}`;
    const request = this.startRequest(key);
    const directory = folder.uri.fsPath;
    const violations = await this.runCheck(["check", "--output-format", "json", "--quiet"], directory);
    if (violations === undefined || this.requests.get(key) !== request) {
      return;
    }
    this.clearFolder(folder);
    const files: vscode.Uri[] = [];
    for (const [relativePath, group] of violations) {
      const uri = vscode.Uri.file(path.resolve(directory, relativePath));
      this.collection.set(uri, group.map(createDiagnostic));
      files.push(uri);
    }
    this.folderFiles.set(folder.uri.toString(), files);
  }

  /** Runs `presmod check` on the unsaved content of `document` and replaces its diagnostics. */
  private async checkDocument(document: vscode.TextDocument): Promise<void> {
    const filePath = document.uri.fsPath;
    const root = findProjectRoot(filePath);
    if (root === undefined) {
      return;
    }
    const key = `document:${document.uri.toString()}`;
    const request = this.startRequest(key);
    const args = ["check", "--output-format", "json", "--quiet", "--stdin-filename", filePath];
    const violations = await this.runCheck(args, root, document.getText());
    if (violations === undefined || this.requests.get(key) !== request) {
      return;
    }
    const diagnostics: vscode.Diagnostic[] = [];
    for (const [relativePath, group] of violations) {
      if (path.resolve(root, relativePath) === path.resolve(filePath)) {
        diagnostics.push(...group.map(createDiagnostic));
      }
    }
    this.collection.set(document.uri, diagnostics);
  }

  /**
   * Runs a check and returns the violations by path, or `undefined` when the check
   * failed. The output channel receives the error message for a failed check.
   */
  private async runCheck(args: string[], directory: string, input?: string): Promise<Map<string, LocatedViolation[]> | undefined> {
    try {
      const binary = await this.binaries.locateBinary();
      const result = await runProcess(binary, args, directory, input);
      // Status 0 means no violations and status 1 means violations. Any other status
      // is an error, for example a directory without `pyproject.toml` or `Cargo.toml`.
      if (result.status !== 0 && result.status !== 1) {
        this.output.appendLine(`presmod ${args.join(" ")} in ${directory}: ${result.stderr.trim()}`);
        return undefined;
      }
      return groupViolationsByPath(parseViolations(result.stdout));
    } catch (error) {
      this.output.appendLine(`presmod ${args.join(" ")} in ${directory}: ${String(error)}`);
      return undefined;
    }
  }

  /** Removes the diagnostics from the last check of a workspace folder. */
  private clearFolder(folder: vscode.WorkspaceFolder): void {
    for (const uri of this.folderFiles.get(folder.uri.toString()) ?? []) {
      this.collection.delete(uri);
    }
    this.folderFiles.delete(folder.uri.toString());
  }

  dispose(): void {
    this.timers.forEach((timer) => clearTimeout(timer));
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }
}

/** Creates a diagnostic for a rule violation on the full line. */
function createDiagnostic(violation: LocatedViolation): vscode.Diagnostic {
  const line = violation.zeroBasedLine;
  const range = new vscode.Range(line, 0, line, Number.MAX_SAFE_INTEGER);
  const severity = violation.severity === "error" ? vscode.DiagnosticSeverity.Error : vscode.DiagnosticSeverity.Warning;
  const diagnostic = new vscode.Diagnostic(range, violation.message, severity);
  diagnostic.code = violation.code;
  diagnostic.source = "presmod";
  return diagnostic;
}

/** Offers a code action that shows the explanation for the rule of a diagnostic. */
export class RuleExplanationActions implements vscode.CodeActionProvider {
  static readonly providedCodeActionKinds = [vscode.CodeActionKind.QuickFix];

  provideCodeActions(document: vscode.TextDocument, _range: vscode.Range, context: vscode.CodeActionContext): vscode.CodeAction[] {
    const codes = new Set<string>();
    for (const diagnostic of context.diagnostics) {
      if (diagnostic.source === "presmod" && typeof diagnostic.code === "string") {
        codes.add(diagnostic.code);
      }
    }
    return [...codes].map((code) => {
      const action = new vscode.CodeAction(`Explain ${code}`, vscode.CodeActionKind.QuickFix);
      action.command = {
        command: "presmod.explainRule",
        title: `Explain ${code}`,
        arguments: [code, document.uri],
      };
      return action;
    });
  }
}
