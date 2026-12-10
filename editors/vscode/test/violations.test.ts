/** Tests for the parser for the JSON output of `presmod check`. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { groupViolationsByPath, parseViolations } from "../src/violations.ts";

/** The output of a check with two violations in one file and one in another. */
const OUTPUT = JSON.stringify([
  { code: "PM001", severity: "error", path: "src/demo/a.py", line: null, message: "No docstring." },
  { code: "PM012", severity: "warning", path: "src/demo/a.py", line: 7, message: "No demonstration." },
  { code: "PM006", severity: "error", path: "tests/test_b.py", line: null, message: "No module." },
]);

test("violations are grouped by path with zero-based lines", () => {
  const groups = groupViolationsByPath(parseViolations(OUTPUT));
  assert.deepEqual([...groups.keys()], ["src/demo/a.py", "tests/test_b.py"]);
  assert.deepEqual(
    groups.get("src/demo/a.py")?.map((violation) => [violation.code, violation.zeroBasedLine]),
    [
      ["PM001", 0],
      ["PM012", 6],
    ],
  );
});

test("output with unexpected fields is an error", () => {
  assert.throws(() => parseViolations("{}"), /not a JSON array/);
  assert.throws(() => parseViolations("[1]"), /not a JSON object/);
  assert.throws(
    () => parseViolations(JSON.stringify([{ code: "PM001", severity: "info", path: "a.py", line: 1, message: "" }])),
    /expected fields/,
  );
});
