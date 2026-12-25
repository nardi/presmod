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

test("the project root of a C/C++ file is the nearest directory with a build file", () => {
  const root = path.resolve("/work/native");
  const files = new Set([path.join(root, "CMakeLists.txt"), path.resolve("/work/Cargo.toml")]);
  const isFile = (candidate: string) => files.has(candidate);
  assert.equal(findProjectRoot(path.join(root, "src", "parser.cc"), isFile), root);
  const settingsRoot = path.resolve("/work/settings");
  const settingsFiles = new Set([path.join(settingsRoot, "presmod.toml")]);
  assert.equal(findProjectRoot(path.join(settingsRoot, "a.h"), (candidate) => settingsFiles.has(candidate)), settingsRoot);
});

test("Python, Rust, C/C++ and JavaScript/TypeScript files are source files", () => {
  assert.ok(isSourceLanguage("python") && isSourceLanguage("rust"));
  assert.ok(isSourceLanguage("cython"));
  assert.ok(isSourceLanguage("c") && isSourceLanguage("cpp"));
  assert.ok(isSourceFile("/p/a.hpp") && isSourceFile("/p/a.c"));
  assert.ok(isProjectFile("/p/CMakeLists.txt") && isProjectFile("/p/presmod.toml"));
  assert.equal(findSourceLanguage("/p/a.cc"), "cpp");
  assert.ok(!isSourceLanguage("toml"));
  assert.ok(isSourceFile("/p/a.py") && isSourceFile("/p/a.rs"));
  assert.ok(!isSourceFile("/p/a.go"));
  assert.ok(isProjectFile("/p/Cargo.toml") && isProjectFile("/p/pyproject.toml"));
  assert.ok(isProjectFile("/p/package.json") && !isProjectFile("/p/tsconfig.json"));
});

test("the language of a source file comes from its extension", () => {
  assert.equal(findSourceLanguage("/p/a.py"), "python");
  assert.equal(findSourceLanguage("/p/a.rs"), "rust");
  assert.equal(findSourceLanguage("/p/a.go"), undefined);
});

test("language names are listed as alternatives", () => {
  assert.equal(SOURCE_LANGUAGE_NAMES, "Python, Rust, C/C++ or JavaScript/TypeScript");
  assert.equal(formatAlternatives(["C"]), "C");
  assert.equal(formatAlternatives(["C", "Python", "Rust"]), "C, Python or Rust");
});

test("a package.json file marks the root only without a project above it", () => {
  const files = new Set(["/p/pyproject.toml", "/p/web/package.json"]);
  const isFile = (candidate: string): boolean => files.has(candidate);
  assert.equal(findProjectRoot("/p/web/src/a.ts", isFile), "/p");
  files.delete("/p/pyproject.toml");
  assert.equal(findProjectRoot("/p/web/src/a.ts", isFile), "/p/web");
  assert.equal(findSourceLanguage("/p/web/src/a.tsx"), "typescript");
  assert.ok(isSourceLanguage("javascriptreact"));
});
