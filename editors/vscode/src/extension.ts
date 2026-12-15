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
    vscode.languages.registerCodeActionsProvider([{ language: "python" }, { language: "cython" }, { language: "rust" }], new RuleExplanationActions(), {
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
  );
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
