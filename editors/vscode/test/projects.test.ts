/** Tests for the project root search and the project paths. */

import assert from "node:assert/strict";
import * as path from "node:path";
import { test } from "node:test";

import {
  createProjectPath,
  findProjectRoot,
  findSourceLanguage,
  formatAlternatives,
  isProjectFile,
  isSourceFile,
  isSourceLanguage,
  SOURCE_LANGUAGE_NAMES,
} from "../src/projects.ts";

test("the project root is the nearest directory with `pyproject.toml`", () => {
  const root = path.resolve("/work/project");
  const files = new Set([path.join(root, "pyproject.toml"), path.resolve("/work/pyproject.toml")]);
  const isFile = (candidate: string) => files.has(candidate);
  assert.equal(findProjectRoot(path.join(root, "src", "demo", "a.py"), isFile), root);
  assert.equal(findProjectRoot(path.resolve("/elsewhere/a.py"), isFile), undefined);
});

test("project paths use forward slashes", () => {
  const root = path.resolve("/work/project");
  assert.equal(createProjectPath(root, path.join(root, "src", "demo", "a.py")), "src/demo/a.py");
});

test("the project root is also the nearest directory with `Cargo.toml`", () => {
  const root = path.resolve("/work/crate");
  const files = new Set([path.join(root, "Cargo.toml")]);
  const isFile = (candidate: string) => files.has(candidate);
  assert.equal(findProjectRoot(path.join(root, "src", "shapes", "mod.rs"), isFile), root);
});

test("Python and Rust files are source files", () => {
  assert.ok(isSourceLanguage("python") && isSourceLanguage("rust"));
  assert.ok(isSourceLanguage("cython"));
  assert.ok(!isSourceLanguage("toml"));
  assert.ok(isSourceFile("/p/a.py") && isSourceFile("/p/a.rs"));
  assert.ok(!isSourceFile("/p/a.ts"));
  assert.ok(isProjectFile("/p/Cargo.toml") && isProjectFile("/p/pyproject.toml"));
  assert.ok(!isProjectFile("/p/package.json"));
});

test("the language of a source file comes from its extension", () => {
  assert.equal(findSourceLanguage("/p/a.py"), "python");
  assert.equal(findSourceLanguage("/p/a.rs"), "rust");
  assert.equal(findSourceLanguage("/p/a.ts"), undefined);
});

test("language names are listed as alternatives", () => {
  assert.equal(SOURCE_LANGUAGE_NAMES, "Python or Rust");
  assert.equal(formatAlternatives(["C"]), "C");
  assert.equal(formatAlternatives(["C", "Python", "Rust"]), "C, Python or Rust");
});
