/**
 * Contains `loadPosterTokenColors`, which reads the active color theme from the theme
 * file in its extension and returns the colors for the poster code in each language.
 */

import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

import {
  createPosterTokenColors,
  parseJsonc,
  readThemeTokenColors,
  readTokenColorCustomizations,
  type ThemeTokenColors,
} from "./tokenColors.ts";
import { SOURCE_LANGUAGE_IDS, type SourceLanguage } from "./projects.ts";

/** A theme in the `contributes.themes` list in the manifest for an extension. */
interface ThemeContribution {
  /** The theme ID, which the setting `workbench.colorTheme` contains. */
  id?: string;
  /** The theme label, which older settings contain in place of the ID. */
  label?: string;
  /** The path of the theme file, relative to the extension. */
  path?: string;
}

/**
 * Returns the name of the active color theme. With `window.autoDetectColorScheme`, the
 * name comes from the setting for the preferred theme of the active kind.
 */
function findActiveThemeName(): string | undefined {
  const window = vscode.workspace.getConfiguration("window");
  const workbench = vscode.workspace.getConfiguration("workbench");
  if (window.get<boolean>("autoDetectColorScheme", false)) {
    const kind = vscode.window.activeColorTheme.kind;
    const setting =
      kind === vscode.ColorThemeKind.Light
        ? "preferredLightColorTheme"
        : kind === vscode.ColorThemeKind.Dark
          ? "preferredDarkColorTheme"
          : kind === vscode.ColorThemeKind.HighContrastLight
            ? "preferredHighContrastLightColorTheme"
            : "preferredHighContrastColorTheme";
    return workbench.get<string>(setting);
  }
  return workbench.get<string>("colorTheme");
}

/** Returns the path of the theme file for the theme `name`, or `undefined`. */
function findThemeFile(name: string): string | undefined {
  for (const extension of vscode.extensions.all) {
    const themes = (extension.packageJSON as { contributes?: { themes?: ThemeContribution[] } }).contributes?.themes;
    const theme = themes?.find((candidate) => (candidate.id ?? candidate.label) === name || candidate.label === name);
    if (theme?.path !== undefined) {
      return path.join(extension.extensionPath, theme.path);
    }
  }
  return undefined;
}

/** Reads the theme file at `file` and the theme files that it includes. */
function readThemeFile(file: string): ThemeTokenColors {
  const theme = parseJsonc(fs.readFileSync(file, "utf8"));
  return readThemeTokenColors(theme, (include) => readThemeFile(path.join(path.dirname(file), include)));
}

/** The values of the CSS variables for the poster code colors, for each language. */
export type PosterTokenColors = Partial<Record<SourceLanguage, Record<string, string>>>;

/**
 * Returns the values of the CSS variables for the poster code colors in the active color
 * theme, or `undefined` when the theme file cannot be read. The rules in
 * `editor.tokenColorCustomizations` apply as well.
 */
export function loadPosterTokenColors(): PosterTokenColors | undefined {
  const name = findActiveThemeName();
  const file = name === undefined ? undefined : findThemeFile(name);
  if (name === undefined || file === undefined) {
    return undefined;
  }
  try {
    const theme = readThemeFile(file);
    const customizations = vscode.workspace.getConfiguration("editor").get("tokenColorCustomizations");
    const rules = readTokenColorCustomizations(customizations, name);
    const colors: PosterTokenColors = {};
    for (const language of SOURCE_LANGUAGE_IDS) {
      colors[language] = createPosterTokenColors(theme, language, rules);
    }
    return colors;
  } catch {
    return undefined;
  }
}
