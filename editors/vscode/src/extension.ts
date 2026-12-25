/**
 * Contains the entry point for the presmod extension. The extension shows module posters
 * and their changes next to the editor and reports rule violations in the Problems panel.
 * It runs the `presmod` binary and contains no analysis code.
 */

import * as vscode from "vscode";

import { BinaryLocator } from "./binary.ts";
import { RuleExplanationActions, ViolationDiagnostics } from "./diagnostics.ts";
import { PosterPreviews } from "./preview.ts";
import { findProjectRoot } from "./projects.ts";
import { runProcess } from "./runner.ts";

/** Registers the commands, the poster previews and the diagnostics. */
export function activate(context: vscode.ExtensionContext): void {
  const output = vscode.window.createOutputChannel("presmod");
  const binaries = new BinaryLocator(context);
  const previews = new PosterPreviews(context, binaries);
  context.subscriptions.push(
    output,
    previews,
    new ViolationDiagnostics(binaries, output),
    vscode.languages.registerCodeActionsProvider([{ language: "python" }, { language: "cython" }, { language: "rust" }, { language: "c" }, { language: "cpp" }, { language: "typescript" }, { language: "typescriptreact" }, { language: "javascript" }, { language: "javascriptreact" }], new RuleExplanationActions(), {
      providedCodeActionKinds: RuleExplanationActions.providedCodeActionKinds,
    }),
    vscode.commands.registerCommand("presmod.openPoster", () => previews.openPoster(vscode.ViewColumn.Active)),
    vscode.commands.registerCommand("presmod.openPosterToSide", () => previews.openPoster(vscode.ViewColumn.Beside)),
    vscode.commands.registerCommand("presmod.togglePosterLocking", () => previews.togglePosterLocking()),
    vscode.commands.registerCommand("presmod.togglePosterChanges", () => previews.togglePosterChanges()),
    vscode.commands.registerCommand("presmod.showPosterChanges", (resource?: unknown) =>
      previews.showPosterChanges(resource),
    ),
    vscode.commands.registerCommand("presmod.showPosterChangesWithRevision", (resource?: unknown) =>
      previews.showPosterChanges(resource, true),
    ),
    vscode.commands.registerCommand("presmod.openProjectPoster", () => previews.openProjectPoster()),
    vscode.commands.registerCommand("presmod.explainRule", (code: string, uri: vscode.Uri) =>
      showRuleExplanation(binaries, code, uri),
    ),
    vscode.commands.registerCommand("presmod.reportProblem", () => reportProblem(binaries)),
  );
}

/** Runs `presmod report` for the active editor and saves the anonymized archive. */
async function reportProblem(binaries: BinaryLocator): Promise<void> {
  const editor = vscode.window.activeTextEditor;
  if (editor === undefined) {
    return;
  }
  const root = findProjectRoot(editor.document.uri.fsPath);
  if (root === undefined) {
    void vscode.window.showErrorMessage("Cannot write the report: the file is not in a presmod project.");
    return;
  }
  const relative = vscode.workspace.asRelativePath(editor.document.uri.fsPath, false);
  const message = await vscode.window.showInputBox({
    title: "Report a problem",
    prompt: "Describe the problem (stored as README.md in the archive)",
    placeHolder: "What did you expect, and what happened?",
  });
  if (message === undefined) {
    return;
  }
  const anonymize = await vscode.window.showQuickPick(["Anonymize the source files", "Do not anonymize"], {
    title: "Report a problem",
    placeHolder: "Anonymization is recommended for private codebases",
  });
  if (anonymize === undefined) {
    return;
  }
  const attachments = await vscode.window.showOpenDialog({
    title: "Attach screenshots (optional)",
    canSelectFiles: true,
    canSelectMany: true,
    filters: { Images: ["png", "jpg", "jpeg", "gif", "webp"] },
    openLabel: "Attach",
  });
  const defaultUri = vscode.Uri.file(`${root}/presmod-report.zip`);
  const target = await vscode.window.showSaveDialog({ defaultUri, title: "Save the report archive" });
  if (target === undefined) {
    return;
  }
  const args = ["report", relative, "--output", target.fsPath, `--message=${message}`];
  if (anonymize !== "Anonymize the source files") {
    args.push("--no-anonymize");
  }
  for (const attachment of attachments ?? []) {
    args.push("--attach", attachment.fsPath);
  }
  try {
    await runProcess(await binaries.locateBinary(), args, root);
    void vscode.window.showInformationMessage(`Saved the report archive at ${target.fsPath}`);
  } catch (error) {
    void vscode.window.showErrorMessage(`Cannot write the report: ${String(error)}`);
  }
}

/** Runs `presmod explain` for a rule and shows the result in a Markdown preview. */
async function showRuleExplanation(binaries: BinaryLocator, code: string, uri: vscode.Uri): Promise<void> {
  const root = findProjectRoot(uri.fsPath);
  if (root === undefined) {
    return;
  }
  try {
    const result = await runProcess(await binaries.locateBinary(), ["explain", code], root);
    const document = await vscode.workspace.openTextDocument({ language: "markdown", content: result.stdout });
    await vscode.commands.executeCommand("markdown.showPreview", document.uri);
  } catch (error) {
    void vscode.window.showErrorMessage(`Cannot explain ${code}: ${String(error)}`);
  }
}

export function deactivate(): void {}
