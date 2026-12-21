/** Tests for the selection of the poster code colors from a color theme. */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  createPosterTokenColors,
  parseJsonc,
  readThemeTokenColors,
  readTokenColorCustomizations,
  resolveTokenForeground,
  type ThemeTokenColors,
  type TokenColorRule,
} from "../src/tokenColors.ts";

test("a JSON document can contain comments and trailing commas", () => {
  const text = '{\n  // A comment.\n  "a": "http://b", /* c */\n  "d": [1, 2,],\n}';
  assert.deepEqual(parseJsonc(text), { a: "http://b", d: [1, 2] });
});

test("the rule with the longest matching scope has priority", () => {
  const rules: TokenColorRule[] = [
    { scope: "keyword", settings: { foreground: "#111111" } },
    { scope: "keyword.control", settings: { foreground: "#222222" } },
    { scope: ["string", "keyword.control.flow.other"], settings: { foreground: "#333333" } },
    { scope: "keyword.control.import", settings: { fontStyle: "italic" } },
  ];
  assert.equal(resolveTokenForeground(rules, ["source.python", "keyword.control.flow.python"]), "#222222");
  assert.equal(resolveTokenForeground(rules, ["source.python", "keyword.control.import.python"]), "#222222");
  assert.equal(resolveTokenForeground(rules, ["source.python", "keyword.operator.python"]), "#111111");
  assert.equal(resolveTokenForeground(rules, ["source.python", "keywords"]), undefined);
});

test("a selector with outer scopes matches only inside them", () => {
  const rules: TokenColorRule[] = [
    { scope: "variable", settings: { foreground: "#111111" } },
    { scope: "source.css variable, string variable", settings: { foreground: "#222222" } },
    { scope: "variable - string", settings: { foreground: "#333333" } },
  ];
  assert.equal(resolveTokenForeground(rules, ["source.python", "variable.other"]), "#111111");
  assert.equal(resolveTokenForeground(rules, ["source.css", "variable.other"]), "#222222");
});

test("a scope without a rule has the color of the outer scope", () => {
  const rules: TokenColorRule[] = [{ scope: "source.python", settings: { foreground: "#111111" } }];
  assert.equal(resolveTokenForeground(rules, ["source.python", "comment.line"]), "#111111");
});

test("a theme has the rules and colors of the theme that it includes", () => {
  const base: ThemeTokenColors = {
    rules: [{ scope: "comment", settings: { foreground: "#111111" } }],
    semanticColors: { variable: "#222222" },
    colors: { "editor.foreground": "#333333", "editor.background": "#000000" },
  };
  const theme = readThemeTokenColors(
    {
      include: "./base.json",
      tokenColors: [{ scope: "string", settings: { foreground: "#444444" } }, { scope: "invalid" }],
      colors: { "editor.foreground": "#555555" },
    },
    (include) => {
      assert.equal(include, "./base.json");
      return base;
    },
  );
  assert.deepEqual(theme.rules, [...base.rules, { scope: "string", settings: { foreground: "#444444" } }]);
  assert.deepEqual(theme.semanticColors, { variable: "#222222" });
  assert.deepEqual(theme.colors, { "editor.foreground": "#555555", "editor.background": "#000000" });
  const separate = readThemeTokenColors({ tokenColors: "./theme.tmTheme" }, () => base);
  assert.deepEqual(separate.rules, []);
});

test("the customizations for the theme have priority over the general customizations", () => {
  const customizations = {
    comments: "#111111",
    strings: { foreground: "#222222" },
    textMateRules: [{ scope: "keyword", settings: { foreground: "#333333" } }],
    "[Dark 2026]": { textMateRules: [{ scope: "keyword", settings: { foreground: "#444444" } }] },
    "[Other]": { comments: "#555555" },
  };
  const rules = readTokenColorCustomizations(customizations, "Dark 2026");
  assert.equal(resolveTokenForeground(rules, ["comment.line"]), "#111111");
  assert.equal(resolveTokenForeground(rules, ["string.quoted"]), "#222222");
  assert.equal(resolveTokenForeground(rules, ["keyword.control"]), "#444444");
  assert.deepEqual(readTokenColorCustomizations(undefined, "Dark 2026"), []);
});

test("each token class has a color, and the default foreground without a rule", () => {
  const theme: ThemeTokenColors = {
    rules: [
      { settings: { foreground: "#ffffff" } },
      { scope: "keyword", settings: { foreground: "#111111" } },
      { scope: "variable.other", settings: { foreground: "#222222" } },
    ],
    semanticColors: { function: { foreground: "#333333" } },
    colors: { "editor.foreground": "#444444" },
  };
  const colors = createPosterTokenColors(theme, "python", [{ scope: "comment", settings: { foreground: "#555555" } }]);
  assert.equal(colors?.["--code-foreground"], "#ffffff");
  assert.equal(colors?.["--control"], "#111111");
  assert.equal(colors?.["--operator"], "#111111");
  assert.equal(colors?.["--variable"], "#222222");
  assert.equal(colors?.["--function"], "#333333");
  assert.equal(colors?.["--comment"], "#555555");
  assert.equal(colors?.["--string"], "#ffffff");
  assert.equal(createPosterTokenColors({ rules: [], semanticColors: {}, colors: { "editor.foreground": "#444444" } }, "python")?.["--string"], "#444444");
  assert.equal(createPosterTokenColors({ rules: [], semanticColors: {}, colors: {} }, "rust"), undefined);
});

test("the Rust code has the colors for the scopes of the Rust grammar", () => {
  const theme: ThemeTokenColors = {
    rules: [
      { settings: { foreground: "#ffffff" } },
      { scope: "keyword.control", settings: { foreground: "#111111" } },
      { scope: "keyword.other.fn.rust, storage.type.primitive", settings: { foreground: "#222222" } },
      { scope: "meta.attribute", settings: { foreground: "#333333" } },
      { scope: "source.python keyword.control.import", settings: { foreground: "#444444" } },
    ],
    semanticColors: {},
    colors: {},
  };
  const colors = createPosterTokenColors(theme, "rust");
  assert.equal(colors?.["--control"], "#111111");
  assert.equal(colors?.["--declaration"], "#222222");
  assert.equal(colors?.["--primitive-type"], "#222222");
  assert.equal(colors?.["--decorator"], "#333333");
  assert.equal(colors?.["--import"], "#ffffff");
  assert.equal(colors?.["--builtin"], undefined);
  assert.equal(createPosterTokenColors(theme, "python")?.["--import"], "#444444");
});

test("the C/C++ code has the colors for the scopes of the C++ grammar", () => {
  const theme: ThemeTokenColors = {
    rules: [
      { settings: { foreground: "#ffffff" } },
      { scope: "keyword.control", settings: { foreground: "#111111" } },
      { scope: "storage.type.built-in", settings: { foreground: "#222222" } },
      { scope: "keyword.control.directive.cpp", settings: { foreground: "#333333" } },
    ],
    semanticColors: {},
    colors: {},
  };
  const colors = createPosterTokenColors(theme, "cpp");
  assert.equal(colors?.["--control"], "#111111");
  assert.equal(colors?.["--primitive-type"], "#222222");
  assert.equal(colors?.["--directive"], "#333333");
});
