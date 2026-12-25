/**
 * Contains the search for the project root of a file.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

import * as fs from "node:fs";
import * as path from "node:path";

/** The language ids of the source files that `presmod` reads, as VS Code names them. */
export type SourceLanguage = "python" | "rust" | "cpp" | "typescript";

/** A language that `presmod` reads, with the names and files that belong to it. */
interface SourceLanguageProfile {
  /** The identifier of the language, which is also the name of its TextMate grammar scope. */
  id: SourceLanguage;
  /** The VS Code language ids of the files in the language. */
  languageIds: string[];
  /** The language name in messages. */
  name: string;
  /** The extensions of the source files. */
  extensions: string[];
  /** The files that mark a project root. */
  projectFileNames: string[];
}

/**
 * The file that selects JavaScript/TypeScript. Many projects in other languages have a
 * directory with this file, so it marks a root only when no directory above has a project.
 */
const PACKAGE_FILE_NAME = "package.json";

/** The languages that `presmod` reads. */
const SOURCE_LANGUAGES: SourceLanguageProfile[] = [
  {
    id: "python",
    languageIds: ["python", "cython"],
    name: "Python",
    extensions: [".py", ".pyx", ".pxd", ".pyi"],
    projectFileNames: ["pyproject.toml"],
  },
  { id: "rust", languageIds: ["rust"], name: "Rust", extensions: [".rs"], projectFileNames: ["Cargo.toml"] },
  {
    id: "cpp",
    languageIds: ["c", "cpp"],
    name: "C/C++",
    extensions: [".h", ".hh", ".hpp", ".hxx", ".c", ".cc", ".cpp", ".cxx"],
    // A C/C++ project has no project file of its own. The build files and the settings file
    // mark the root, as in the `presmod` command.
    projectFileNames: ["CMakeLists.txt", "meson.build", "compile_commands.json", "Makefile", "configure.ac", "presmod.toml"],
  },
  {
    id: "typescript",
    languageIds: ["typescript", "typescriptreact", "javascript", "javascriptreact"],
    name: "JavaScript/TypeScript",
    extensions: [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"],
    projectFileNames: [PACKAGE_FILE_NAME],
  },
];

/** The language ids of the source files that `presmod` reads. */
export const SOURCE_LANGUAGE_IDS: SourceLanguage[] = SOURCE_LANGUAGES.map((language) => language.id);

/** The names of the languages that `presmod` reads, as alternatives, such as "Python, Rust or C/C++". */
export const SOURCE_LANGUAGE_NAMES = formatAlternatives(SOURCE_LANGUAGES.map((language) => language.name));

/** Returns `names` as a list of alternatives, with "or" before the last name. */
export function formatAlternatives(names: string[]): string {
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} or ${names[names.length - 1]}`;
}

/** Returns whether `languageId` is the language id of a source file. */
export function isSourceLanguage(languageId: string): boolean {
  return SOURCE_LANGUAGES.some((language) => language.languageIds.includes(languageId));
}

/** Returns the language of the source file `filePath` from its extension, or `undefined`. */
export function findSourceLanguage(filePath: string): SourceLanguage | undefined {
  return SOURCE_LANGUAGES.find((language) =>
    language.extensions.some((extension) => filePath.endsWith(extension)),
  )?.id;
}

/** Returns whether `filePath` has the extension of a source file. */
export function isSourceFile(filePath: string): boolean {
  return findSourceLanguage(filePath) !== undefined;
}

/** Returns whether `filePath` is a file with the settings of a project. */
export function isProjectFile(filePath: string): boolean {
  return SOURCE_LANGUAGES.some((language) => language.projectFileNames.includes(path.basename(filePath)));
}

/**
 * Returns the nearest directory that contains the project file for a language, starting at
 * the directory of `filePath`, or `undefined` when no such directory exists.
 *
 * `presmod` searches for the project root in the same way, so the extension runs each
 * command in this directory and reads the paths in the output relative to it.
 */
export function findProjectRoot(filePath: string, isFile: (candidate: string) => boolean = isExistingFile): string | undefined {
  const rootFileNames = SOURCE_LANGUAGES.flatMap((language) => language.projectFileNames).filter(
    (name) => name !== PACKAGE_FILE_NAME,
  );
  let directory = path.dirname(filePath);
  let packageDirectory: string | undefined;
  for (;;) {
    if (rootFileNames.some((name) => isFile(path.join(directory, name)))) {
      return directory;
    }
    if (packageDirectory === undefined && isFile(path.join(directory, PACKAGE_FILE_NAME))) {
      packageDirectory = directory;
    }
    const parent = path.dirname(directory);
    if (parent === directory) {
      return packageDirectory;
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
