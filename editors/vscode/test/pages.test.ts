/** Tests for the functions that read the module from a page. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { findPageFiles, findPageTitle, findPosterFile } from "../src/pages.ts";

const poster =
  '<article class="poster">\n<h1 data-file="src/demo/a&amp;b.py" data-line="1"><code>a&amp;b</code></h1>\n' +
  '<h2 data-file="tests/test_a.py" data-line="1">Demonstrations</h2>\n</article>\n';

test("the title is the text of the first heading", () => {
  assert.equal(findPageTitle(poster), "a&b");
  assert.equal(findPageTitle('<article class="poster diff">\n<h1><code>m</code></h1>'), "m");
  assert.equal(findPageTitle('<p class="error">No module.</p>'), undefined);
});

test("the poster file is the file of the first heading", () => {
  assert.equal(findPosterFile(poster), "src/demo/a&b.py");
  assert.equal(findPosterFile("<h1><code>m</code></h1>"), undefined);
});

test("the page files are the files of all headings", () => {
  assert.deepEqual([...findPageFiles(poster)], ["src/demo/a&b.py", "tests/test_a.py"]);
  assert.deepEqual([...findPageFiles("<h1><code>m</code></h1>")], []);
});
