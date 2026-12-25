/**
 * Contains the selection of the poster code colors from the token colors of a color
 * theme.
 *
 * A webview has the workbench colors of the theme as CSS variables, but not its token
 * colors. The extension reads the theme file and selects a color for each token class in
 * the poster code, so that the code has the colors of the editor. The module has no
 * dependency on the `vscode` API, so that the tests can import it.
 */

import type { SourceLanguage } from "./projects.ts";

/** The settings of a token color rule. */
export interface TokenColorSettings {
  /** The text color. */
  foreground?: string;
  /** The font style, such as `italic`. */
  fontStyle?: string;
}

/** A token color rule in a color theme or in `editor.tokenColorCustomizations`. */
export interface TokenColorRule {
  /** The scope selectors, as one comma-separated string or as a list. */
  scope?: string | string[];
  /** The settings for the tokens that the selectors match. */
  settings: TokenColorSettings;
}

/** The token colors of a color theme, merged with the themes that it includes. */
export interface ThemeTokenColors {
  /** The token color rules, in the order of priority from low to high. */
  rules: TokenColorRule[];
  /** The colors for semantic token types, such as `variable`. */
  semanticColors: Record<string, string | TokenColorSettings>;
  /** The workbench colors, such as `editor.foreground`. */
  colors: Record<string, string>;
}

/** The scopes and the semantic token type for one token class in the poster code. */
interface PosterTokenScope {
  /** The CSS variable in the webview for the color. */
  variable: string;
  /** The TextMate scope that the grammar for the language gives to such a token. */
  scope: string;
  /** The semantic token type that the language server gives to such a token. */
  semanticType?: string;
}

/** The scope that the TextMate grammar of each language gives to a whole file. */
const ROOT_SCOPES: Record<SourceLanguage, string> = {
  python: "source.python",
  rust: "source.rust",
  cpp: "source.cpp",
  typescript: "source.ts",
};

/**
 * The scope for each token class in the poster code, for each language. The scopes are
 * the scopes of the VS Code grammar for the language, or the TextMate scopes that VS Code
 * uses for the semantic tokens when the theme has no color for the semantic token type.
 * A token class that the code in a language does not contain has no entry.
 */
const POSTER_TOKEN_SCOPES: Record<SourceLanguage, PosterTokenScope[]> = {
  python: [
    { variable: "--control", scope: "keyword.control.flow.python" },
    { variable: "--import", scope: "keyword.control.import.python" },
    { variable: "--declaration", scope: "storage.type.function.python" },
    { variable: "--constant", scope: "constant.language.python" },
    { variable: "--operator-word", scope: "keyword.operator.logical.python" },
    { variable: "--operator", scope: "keyword.operator.python" },
    { variable: "--punctuation", scope: "punctuation.separator.python" },
    { variable: "--string", scope: "string.quoted.single.python" },
    { variable: "--comment", scope: "comment.line.number-sign.python" },
    { variable: "--number", scope: "constant.numeric.dec.python" },
    { variable: "--function", scope: "entity.name.function.python", semanticType: "function" },
    { variable: "--decorator", scope: "entity.name.function.decorator.python", semanticType: "decorator" },
    { variable: "--class", scope: "entity.name.type.class.python", semanticType: "class" },
    { variable: "--builtin", scope: "support.function.builtin.python" },
    { variable: "--self", scope: "variable.language.special.self.python" },
    { variable: "--module", scope: "entity.name.namespace.python", semanticType: "namespace" },
    { variable: "--variable", scope: "variable.other.readwrite.python", semanticType: "variable" },
  ],
  cpp: [
    { variable: "--control", scope: "keyword.control.cpp" },
    { variable: "--directive", scope: "keyword.control.directive.cpp" },
    { variable: "--declaration", scope: "storage.type.class.cpp" },
    { variable: "--constant", scope: "constant.language.cpp" },
    { variable: "--operator", scope: "keyword.operator.cpp" },
    { variable: "--punctuation", scope: "punctuation.terminator.statement.cpp" },
    { variable: "--string", scope: "string.quoted.double.cpp" },
    { variable: "--comment", scope: "comment.line.double-slash.cpp" },
    { variable: "--number", scope: "constant.numeric.decimal.cpp" },
    { variable: "--function", scope: "entity.name.function.cpp", semanticType: "function" },
    { variable: "--class", scope: "entity.name.type.cpp", semanticType: "class" },
    { variable: "--primitive-type", scope: "storage.type.built-in.primitive.cpp" },
    { variable: "--self", scope: "variable.language.this.cpp" },
    { variable: "--module", scope: "entity.name.namespace.cpp", semanticType: "namespace" },
    { variable: "--variable", scope: "variable.other.cpp", semanticType: "variable" },
  ],
  rust: [
    { variable: "--control", scope: "keyword.control.rust" },
    { variable: "--import", scope: "keyword.other.rust" },
    { variable: "--declaration", scope: "keyword.other.fn.rust" },
    { variable: "--constant", scope: "constant.language.bool.rust" },
    { variable: "--operator", scope: "keyword.operator.math.rust" },
    { variable: "--punctuation", scope: "punctuation.comma.rust" },
    { variable: "--string", scope: "string.quoted.double.rust" },
    { variable: "--comment", scope: "comment.line.double-slash.rust" },
    { variable: "--number", scope: "constant.numeric.decimal.rust" },
    { variable: "--function", scope: "entity.name.function.rust", semanticType: "function" },
    { variable: "--decorator", scope: "meta.attribute.rust" },
    { variable: "--class", scope: "entity.name.type.rust" },
    { variable: "--primitive-type", scope: "storage.type.primitive.rust" },
    { variable: "--self", scope: "variable.language.self.rust" },
    { variable: "--module", scope: "entity.name.namespace.rust", semanticType: "namespace" },
    { variable: "--variable", scope: "variable.other.rust", semanticType: "variable" },
  ],
  typescript: [
    { variable: "--control", scope: "keyword.control.flow.ts" },
    { variable: "--import", scope: "keyword.control.import.ts" },
    { variable: "--declaration", scope: "storage.type.ts" },
    { variable: "--constant", scope: "constant.language.boolean.true.ts" },
    { variable: "--operator", scope: "keyword.operator.assignment.ts" },
    { variable: "--punctuation", scope: "punctuation.terminator.statement.ts" },
    { variable: "--string", scope: "string.quoted.double.ts" },
    { variable: "--comment", scope: "comment.line.double-slash.ts" },
    { variable: "--number", scope: "constant.numeric.decimal.ts" },
    { variable: "--function", scope: "entity.name.function.ts", semanticType: "function" },
    { variable: "--class", scope: "entity.name.type.class.ts", semanticType: "class" },
    { variable: "--primitive-type", scope: "support.type.primitive.ts" },
    { variable: "--self", scope: "variable.language.this.ts" },
    { variable: "--module", scope: "entity.name.type.module.ts", semanticType: "namespace" },
    { variable: "--variable", scope: "variable.other.readwrite.ts", semanticType: "variable" },
  ],
};

/** The rules that the shorthand keys in `editor.tokenColorCustomizations` stand for. */
const CUSTOMIZATION_SCOPES: Record<string, string[]> = {
  comments: ["comment", "punctuation.definition.comment"],
  strings: ["string", "meta.embedded.assembly"],
  keywords: ["keyword - keyword.operator", "keyword.control", "storage", "storage.type"],
  numbers: ["constant.numeric"],
  types: ["entity.name.type", "entity.name.class", "support.type", "support.class"],
  functions: ["entity.name.function", "support.function"],
  variables: ["variable", "entity.name.variable"],
};

/**
 * Returns the value of a JSON document that can contain comments and trailing commas, as
 * VS Code allows in theme files and settings.
 */
export function parseJsonc(text: string): unknown {
  let output = "";
  let index = 0;
  while (index < text.length) {
    const character = text[index];
    if (character === '"') {
      // A string is copied unchanged, so that `//` in a string is kept.
      let end = index + 1;
      while (end < text.length && text[end] !== '"') {
        end += text[end] === "\\" ? 2 : 1;
      }
      output += text.slice(index, end + 1);
      index = end + 1;
    } else if (text.startsWith("//", index)) {
      const end = text.indexOf("\n", index);
      index = end < 0 ? text.length : end;
    } else if (text.startsWith("/*", index)) {
      const end = text.indexOf("*/", index + 2);
      index = end < 0 ? text.length : end + 2;
    } else {
      output += character;
      index += 1;
    }
  }
  return JSON.parse(output.replace(/,(\s*[}\]])/g, "$1"));
}

/**
 * Returns the token colors in a parsed theme file. `loadIncluded` returns the token
 * colors of the theme that the `include` property names, and the rules of the theme
 * file have priority over them. A theme with token colors in a separate `tmTheme` file
 * contributes no rules.
 */
export function readThemeTokenColors(
  theme: unknown,
  loadIncluded: (include: string) => ThemeTokenColors,
): ThemeTokenColors {
  const document = (typeof theme === "object" && theme !== null ? theme : {}) as {
    include?: unknown;
    tokenColors?: unknown;
    semanticTokenColors?: unknown;
    colors?: unknown;
  };
  const included: ThemeTokenColors =
    typeof document.include === "string" ? loadIncluded(document.include) : { rules: [], semanticColors: {}, colors: {} };
  const rules = Array.isArray(document.tokenColors) ? (document.tokenColors as TokenColorRule[]) : [];
  return {
    rules: [...included.rules, ...rules.filter((rule) => typeof rule?.settings === "object" && rule.settings !== null)],
    semanticColors: { ...included.semanticColors, ...readObject(document.semanticTokenColors) },
    colors: { ...included.colors, ...readObject(document.colors) },
  };
}

/** Returns `value` when it is an object, or an empty object. */
function readObject(value: unknown): Record<string, never> {
  return (typeof value === "object" && value !== null && !Array.isArray(value) ? value : {}) as Record<string, never>;
}

/**
 * Returns the rules in the value of `editor.tokenColorCustomizations` for the theme
 * `themeName`. The rules for the theme in its `[name]` section have priority over the
 * general rules.
 */
export function readTokenColorCustomizations(customizations: unknown, themeName: string): TokenColorRule[] {
  const general = readObject(customizations) as Record<string, unknown>;
  const forTheme = readObject(general[`[${themeName}]`]) as Record<string, unknown>;
  return [...readCustomizationRules(general), ...readCustomizationRules(forTheme)];
}

/** Returns the rules in one section of `editor.tokenColorCustomizations`. */
function readCustomizationRules(section: Record<string, unknown>): TokenColorRule[] {
  const rules: TokenColorRule[] = [];
  for (const [key, scopes] of Object.entries(CUSTOMIZATION_SCOPES)) {
    const value = section[key];
    const settings = typeof value === "string" ? { foreground: value } : (value as TokenColorSettings | undefined);
    if (typeof settings === "object" && settings !== null) {
      rules.push({ scope: scopes, settings });
    }
  }
  if (Array.isArray(section.textMateRules)) {
    rules.push(...(section.textMateRules as TokenColorRule[]).filter((rule) => typeof rule?.settings === "object"));
  }
  return rules;
}

/**
 * Returns whether the selector part `selector` matches `scope`. A part matches a scope
 * that is equal to it or that starts with it and a dot.
 */
function matchesScope(selector: string, scope: string): boolean {
  return scope === selector || scope.startsWith(`${selector}.`);
}

/**
 * Returns the foreground of the rules for the scope stack `scopes`, which starts with the
 * outer scope, or `undefined` when no rule with a foreground matches.
 *
 * The selection is a simplified form of the TextMate rules. The last part of a selector
 * must match the inner scope, and the other parts must match outer scopes in their
 * order. When no rule matches the inner scope, the next outer scope is tried. Of the
 * rules that match, the rule with the longest last part has priority, then the rule with
 * the most parts, then the later rule. Exclusions with ` - ` are not supported, so a
 * selector that contains one is ignored.
 */
export function resolveTokenForeground(rules: TokenColorRule[], scopes: string[]): string | undefined {
  for (let depth = scopes.length - 1; depth >= 0; depth--) {
    let best: { length: number; parts: number; foreground: string } | undefined;
    for (const rule of rules) {
      if (rule.settings.foreground === undefined) {
        continue;
      }
      for (const selector of readSelectors(rule.scope)) {
        const parts = selector.split(/\s+/);
        const last = parts[parts.length - 1];
        if (!matchesScope(last, scopes[depth]) || !matchesParents(parts.slice(0, -1), scopes.slice(0, depth))) {
          continue;
        }
        const length = last.split(".").length;
        if (best === undefined || length > best.length || (length === best.length && parts.length >= best.parts)) {
          best = { length, parts: parts.length, foreground: rule.settings.foreground };
        }
      }
    }
    if (best !== undefined) {
      return best.foreground;
    }
  }
  return undefined;
}

/** Returns the selectors in the `scope` property of a rule, without exclusions. */
function readSelectors(scope: string | string[] | undefined): string[] {
  const selectors = typeof scope === "string" ? scope.split(",") : (scope ?? []);
  return selectors.map((selector) => selector.trim()).filter((selector) => selector !== "" && !selector.includes(" - "));
}

/** Returns whether the selector parts `parts` match outer scopes in `scopes` in their order. */
function matchesParents(parts: string[], scopes: string[]): boolean {
  let scopeIndex = scopes.length - 1;
  for (let partIndex = parts.length - 1; partIndex >= 0; partIndex--) {
    while (scopeIndex >= 0 && !matchesScope(parts[partIndex], scopes[scopeIndex])) {
      scopeIndex--;
    }
    if (scopeIndex < 0) {
      return false;
    }
    scopeIndex--;
  }
  return true;
}

/** Returns the default foreground for code: the rule without a scope, or `editor.foreground`. */
function findDefaultForeground(theme: ThemeTokenColors, rules: TokenColorRule[]): string | undefined {
  let foreground = theme.colors["editor.foreground"];
  for (const rule of rules) {
    if ((rule.scope === undefined || rule.scope === "") && rule.settings.foreground !== undefined) {
      foreground = rule.settings.foreground;
    }
  }
  return foreground;
}

/**
 * Returns the value for each CSS variable for the colors of poster code in `language`, or
 * `undefined` when the theme has no default foreground. A token class without a matching
 * rule has the default foreground, as in the editor. A color for a semantic token type
 * has priority over the rules, as in the editor with semantic highlighting.
 */
export function createPosterTokenColors(
  theme: ThemeTokenColors,
  language: SourceLanguage,
  customizations: TokenColorRule[] = [],
): Record<string, string> | undefined {
  const rules = [...theme.rules, ...customizations];
  const defaultForeground = findDefaultForeground(theme, rules);
  if (defaultForeground === undefined) {
    return undefined;
  }
  const colors: Record<string, string> = { "--code-foreground": defaultForeground };
  for (const { variable, scope, semanticType } of POSTER_TOKEN_SCOPES[language]) {
    const semantic = semanticType === undefined ? undefined : theme.semanticColors[semanticType];
    const semanticForeground = typeof semantic === "string" ? semantic : semantic?.foreground;
    colors[variable] = semanticForeground ?? resolveTokenForeground(rules, [ROOT_SCOPES[language], scope]) ?? defaultForeground;
  }
  return colors;
}
