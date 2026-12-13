/** Tests for the old revision of the changes mode and the `presmod diff` arguments. */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";

import { createDiffArguments, findDiffBase, findModuleFile, listRevisions, parseCommitLines, parseRefNames } from "../src/revisions.ts";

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

test("the old revision is the setting or `HEAD`", () => {
  assert.equal(findDiffBase(" main "), "main");
  assert.equal(findDiffBase(" "), "HEAD");
});

test("the revision list contains `HEAD`, the refs and the commits", async () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "presmod-"));
  try {
    assert.deepEqual(await listRevisions(directory), [{ revision: "HEAD", description: "Last commit" }]);
    runGit(directory, ["init", "-q", "-b", "main"]);
    runGit(directory, ["commit", "-q", "--allow-empty", "-m", "First\tcommit"]);
    runGit(directory, ["tag", "v1"]);
    const commit = runGit(directory, ["rev-parse", "--short", "HEAD"]);
    assert.deepEqual(await listRevisions(directory), [
      { revision: "HEAD", description: "Last commit" },
      { revision: "main", description: "Branch" },
      { revision: "v1", description: "Tag" },
      { revision: commit, description: "First\tcommit" },
    ]);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("remote branches keep the remote name, and symbolic refs are left out", () => {
  assert.deepEqual(parseRefNames("refs/remotes/origin/HEAD\nrefs/remotes/origin/main\nrefs/stash\n"), [
    { revision: "origin/main", description: "Remote branch" },
  ]);
  assert.deepEqual(parseCommitLines("abc\tFix\n\n"), [{ revision: "abc", description: "Fix" }]);
});
