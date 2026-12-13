/**
 * Contains the selection of the old revision for the changes mode, the revision list for
 * the revision selection and the arguments for `presmod diff`.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

import { runProcess } from "./runner.ts";

/** The old revision for the changes mode when the `presmod.diffBase` setting is empty. */
const DEFAULT_BASE = "HEAD";

/**
 * Returns the old revision for the changes mode from the value `configuredBase` in the
 * `presmod.diffBase` setting. An empty value selects `HEAD`, so that the changes mode
 * compares the last commit with the working tree.
 */
export function findDiffBase(configuredBase: string): string {
  return configuredBase.trim() === "" ? DEFAULT_BASE : configuredBase.trim();
}

/** A revision that the user can select for the changes mode. */
export interface RevisionChoice {
  /** The revision name, such as a branch name or a short commit ID. */
  revision: string;
  /** The kind of revision, or the subject line for a commit. */
  description: string;
}

/** The maximum number of commits in the revision list. */
const COMMIT_COUNT = 30;

/**
 * Returns the revisions in the repository at `root` for the revision selection: `HEAD`,
 * the branches, the tags and the last commits on `HEAD`. Without a repository, the result
 * contains only `HEAD`.
 */
export async function listRevisions(root: string): Promise<RevisionChoice[]> {
  const choices: RevisionChoice[] = [{ revision: DEFAULT_BASE, description: "Last commit" }];
  try {
    const refs = await runProcess(
      "git",
      ["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes", "refs/tags"],
      root,
    );
    const log = await runProcess("git", ["log", `--max-count=${COMMIT_COUNT}`, "--format=%h%x09%s"], root);
    if (refs.status === 0) {
      choices.push(...parseRefNames(refs.stdout));
    }
    if (log.status === 0) {
      choices.push(...parseCommitLines(log.stdout));
    }
  } catch {
    // Without git, the selection contains only `HEAD`.
  }
  return choices;
}

/** The ref prefixes for the revision selection, with the description for each. */
const REF_KINDS: [prefix: string, description: string][] = [
  ["refs/heads/", "Branch"],
  ["refs/remotes/", "Remote branch"],
  ["refs/tags/", "Tag"],
];

/**
 * Returns a revision choice for each full ref name in the output of
 * `git for-each-ref --format=%(refname)`. A symbolic ref such as `origin/HEAD` is left out.
 */
export function parseRefNames(output: string): RevisionChoice[] {
  const choices: RevisionChoice[] = [];
  for (const refName of output.split("\n")) {
    const kind = REF_KINDS.find(([prefix]) => refName.startsWith(prefix));
    if (kind === undefined || refName.endsWith("/HEAD")) {
      continue;
    }
    choices.push({ revision: refName.slice(kind[0].length), description: kind[1] });
  }
  return choices;
}

/** Returns a revision choice for each line in the output of `git log --format=%h%x09%s`. */
export function parseCommitLines(output: string): RevisionChoice[] {
  return output
    .split("\n")
    .filter((line) => line.includes("\t"))
    .map((line) => {
      const [commit = "", ...subject] = line.split("\t");
      return { revision: commit, description: subject.join("\t") };
    });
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
