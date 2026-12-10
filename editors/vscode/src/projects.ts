/**
 * Contains the search for the project root of a file.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

import * as fs from "node:fs";
import * as path from "node:path";

/**
 * Returns the nearest directory that contains `pyproject.toml`, starting at the directory
 * of `filePath`, or `undefined` when no such directory exists.
 *
 * `presmod` searches for the project root in the same way, so the extension runs each
 * command in this directory and reads the paths in the output relative to it.
 */
export function findProjectRoot(filePath: string, isFile: (candidate: string) => boolean = isExistingFile): string | undefined {
  let directory = path.dirname(filePath);
  for (;;) {
    if (isFile(path.join(directory, "pyproject.toml"))) {
      return directory;
    }
    const parent = path.dirname(directory);
    if (parent === directory) {
      return undefined;
    }
    directory = parent;
  }
}

/** Returns whether `candidate` is an existing file. */
function isExistingFile(candidate: string): boolean {
  try {
    return fs.statSync(candidate).isFile();
  } catch {
    return false;
  }
}

/**
 * Returns `filePath` relative to `root`, with `/` as the separator, as `presmod` writes
 * the paths in the `data-file` attributes.
 */
export function createProjectPath(root: string, filePath: string): string {
  return path.relative(root, filePath).split(path.sep).join("/");
}
