/** Tests for the project root search and the project paths. */

import assert from "node:assert/strict";
import * as path from "node:path";
import { test } from "node:test";

import { createProjectPath, findProjectRoot } from "../src/projects.ts";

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
