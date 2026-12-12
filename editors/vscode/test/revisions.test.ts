/** Tests for the old revision of the changes mode and the `presmod diff` arguments. */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";

import { createDiffArguments, findDiffBase, findModuleFile, findTopPackageFile } from "../src/revisions.ts";

/** Runs `git` in `directory` with a fixed identity and returns the standard output. */
function runGit(directory: string, args: string[]): string {
  const identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"];
  return execFileSync("git", [...identity, "-c", "core.hooksPath=/dev/null", ...args], {
    cwd: directory,
    encoding: "utf8",
  }).trim();
}

test("the diff arguments select the module file and the input", () => {
  assert.deepEqual(createDiffArguments("main", "/p/a.py", false), [
    "--quiet",
    "diff",
    "--print",
    "--format",
    "html",
    "--context",
    "all",
    "main",
    "--",
    "/p/a.py",
  ]);
  const withInput = createDiffArguments("main", "/p/a.py", true);
  assert.deepEqual(withInput.slice(7), ["--stdin-filename", "/p/a.py", "main", "--", "/p/a.py"]);
});

test("the module file comes from the new revision, else from the old revision", () => {
  const json = JSON.stringify({
    modules: [
      { old: { path: "demo.a", file: "src/demo/old_a.py" }, new: { path: "demo.b", file: "src/demo/b.py" } },
      { old: { path: "demo.b", file: "src/demo/old_b.py" } },
      { old: { path: "demo.c", file: "src/demo/c.py" } },
    ],
  });
  assert.equal(findModuleFile(json, "demo.b"), "src/demo/b.py");
  assert.equal(findModuleFile(json, "demo.c"), "src/demo/c.py");
  assert.equal(findModuleFile(json, "demo.d"), undefined);
});

test("the top-level package file is the module without a dot in its path", () => {
  const json = (modules: object[]): string => JSON.stringify({ modules });
  const changed = json([
    { new: { path: "demo.a", file: "src/demo/a.py" } },
    { old: { path: "demo", file: "src/demo/__init__.py" }, new: { path: "demo", file: "src/demo/__init__.py" } },
  ]);
  assert.equal(findTopPackageFile(changed), "src/demo/__init__.py");
  assert.equal(findTopPackageFile(json([{ old: { path: "demo", file: "src/demo.py" } }])), "src/demo.py");
  assert.equal(findTopPackageFile(json([{ new: { path: "demo.a", file: "src/demo/a.py" } }])), undefined);
});

test("the old revision is the setting, the merge base with the origin branch or `HEAD`", async () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "presmod-"));
  try {
    assert.equal(await findDiffBase(directory, " main "), "main");
    // A directory without a repository has no merge base.
    assert.equal(await findDiffBase(directory, ""), "HEAD");
    const origin = path.join(directory, "origin");
    fs.mkdirSync(origin);
    runGit(origin, ["init", "-q", "-b", "main"]);
    runGit(origin, ["commit", "-q", "--allow-empty", "-m", "First"]);
    const first = runGit(origin, ["rev-parse", "HEAD"]);
    runGit(directory, ["clone", "-q", origin, "clone"]);
    const clone = path.join(directory, "clone");
    runGit(clone, ["commit", "-q", "--allow-empty", "-m", "Second"]);
    assert.equal(await findDiffBase(clone, ""), first);
    // Without a remote branch that `HEAD` shares history with, the result is `HEAD`.
    runGit(clone, ["checkout", "-q", "--orphan", "other"]);
    runGit(clone, ["commit", "-q", "--allow-empty", "-m", "Unrelated"]);
    assert.equal(await findDiffBase(clone, ""), "HEAD");
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
