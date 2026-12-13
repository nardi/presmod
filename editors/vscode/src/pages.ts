/**
 * Contains the functions that read the module from a poster or diff page in the HTML
 * output of `presmod`.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

/** Returns the text of `html` without tags and with the HTML entities replaced. */
function readText(html: string): string {
  return html
    .replace(/<[^>]*>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#x27;/g, "'")
    .replace(/&amp;/g, "&")
    .trim();
}

/**
 * Returns the text of the first `h1` element in a page, which is the module name, or
 * `undefined` when the page has no such element.
 */
export function findPageTitle(html: string): string | undefined {
  const match = /<h1[^>]*>([\s\S]*?)<\/h1>/.exec(html);
  return match === null ? undefined : readText(match[1]);
}

/**
 * Returns the module file in a poster, relative to the project root, from the
 * `data-file` attribute of the first `h1` element, or `undefined` when the page has no
 * such attribute.
 */
export function findPosterFile(html: string): string | undefined {
  const match = /<h1[^>]*\sdata-file="([^"]*)"/.exec(html);
  return match === null ? undefined : readText(match[1]);
}

/**
 * Returns the files in the `data-file` attributes of a page, relative to the project
 * root. A poster contains the module file and the test file for the module.
 */
export function findPageFiles(html: string): Set<string> {
  const files = new Set<string>();
  for (const match of html.matchAll(/\sdata-file="([^"]*)"/g)) {
    files.add(readText(match[1]));
  }
  return files;
}
