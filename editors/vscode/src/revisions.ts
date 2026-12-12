/**
 * Contains the selection of the old revision for the changes mode and the arguments for
 * `presmod diff`.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

import { runProcess } from "./runner.ts";

/** The revision that `presmod diff` uses when git cannot find a merge base. */
const FALLBACK_BASE = "HEAD";

/**
 * Returns the old revision for the changes mode in the repository at `root`.
 *
 * A nonempty `configuredBase` is the result. Otherwise the result is the merge base of
 * `HEAD` and the default branch of the `origin` remote. Without that remote or without a
 * merge base, the result is `HEAD`, so that the changes mode shows the uncommitted
 * changes.
 */
export async function findDiffBase(root: string, configuredBase: string): Promise<string> {
  if (configuredBase.trim() !== "") {
    return configuredBase.trim();
  }
  try {
    const branch = await runProcess("git", ["symbolic-ref", "--short", "refs/remotes/origin/HEAD"], root);
    if (branch.status !== 0) {
      return FALLBACK_BASE;
    }
    const mergeBase = await runProcess("git", ["merge-base", "HEAD", branch.stdout.trim()], root);
    return mergeBase.status === 0 ? mergeBase.stdout.trim() : FALLBACK_BASE;
  } catch {
    return FALLBACK_BASE;
  }
}

/**
 * Returns the arguments for the HTML diff page of the module in `filePath`. The page shows
 * all unchanged blocks, as the poster does.
 *
 * With `hasInput` set, `presmod` reads the content of `filePath` from standard input. A
 * single revision as `base` compares that revision with the working tree.
 */
export function createDiffArguments(base: string, filePath: string, hasInput: boolean): string[] {
  const args = ["--quiet", "diff", "--print", "--format", "html", "--context", "all"];
  if (hasInput) {
    args.push("--stdin-filename", filePath);
  }
  args.push(base, "--", filePath);
  return args;
}

/** The part of the `presmod diff --format json` output that the extension reads. */
interface DiffJson {
  /** The changed modules. */
  modules: {
    /** The module in the old revision, which is absent for an added module. */
    old?: { path: string; file: string };
    /** The module in the new revision, which is absent for a removed module. */
    new?: { path: string; file: string };
  }[];
}

/**
 * Returns the file for the dotted module path `module` in the output of
 * `presmod diff --format json`, or `undefined` when the module did not change.
 *
 * The file in the new revision has priority. A removed module has only a file in the old
 * revision, and `presmod diff` accepts the path of that deleted file.
 */
export function findModuleFile(json: string, module: string): string | undefined {
  const diff = JSON.parse(json) as DiffJson;
  for (const change of diff.modules) {
    if (change.new?.path === module) {
      return change.new.file;
    }
  }
  return diff.modules.find((change) => change.old?.path === module)?.old?.file;
}

/**
 * Returns the file for the top-level package in the output of
 * `presmod diff --format json`, or `undefined` when the package did not change. The
 * top-level package is the module whose dotted path has no dot.
 */
export function findTopPackageFile(json: string): string | undefined {
  const diff = JSON.parse(json) as DiffJson;
  const change = diff.modules.find(
    (candidate) => !(candidate.new?.path ?? candidate.old?.path ?? ".").includes("."),
  );
  return change?.new?.file ?? change?.old?.file;
}
