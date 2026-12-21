/**
 * Contains the parser for the JSON output of `presmod check`.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

/** A rule violation, as `presmod check --output-format json` writes it. */
export interface Violation {
  /** The rule code, such as `PMD001`. */
  code: string;
  /** The severity, which is `error` or `warning`. */
  severity: "error" | "warning";
  /** The file path, relative to the directory where the check ran. */
  path: string;
  /** The line number, counted from 1, or `null` when the violation has no line. */
  line: number | null;
  /** The message. */
  message: string;
}

/** A rule violation with its zero-based line number for VS Code. */
export type LocatedViolation = Violation & {
  /** The zero-based line number. A violation without a line is on line 0. */
  zeroBasedLine: number;
};

/** Parses the JSON output of `presmod check` and throws an error when it is not valid. */
export function parseViolations(output: string): Violation[] {
  const value: unknown = JSON.parse(output);
  if (!Array.isArray(value)) {
    throw new Error("The check output is not a JSON array.");
  }
  return value.map((item: unknown) => {
    if (typeof item !== "object" || item === null) {
      throw new Error("A rule violation is not a JSON object.");
    }
    const record = item as Record<string, unknown>;
    const { code, severity, path, line, message } = record;
    if (
      typeof code !== "string" ||
      (severity !== "error" && severity !== "warning") ||
      typeof path !== "string" ||
      (typeof line !== "number" && line !== null) ||
      typeof message !== "string"
    ) {
      throw new Error("A rule violation does not have the expected fields.");
    }
    return { code, severity, path, line, message };
  });
}

/** Groups violations by their path and adds the zero-based line numbers. */
export function groupViolationsByPath(violations: Violation[]): Map<string, LocatedViolation[]> {
  const groups = new Map<string, LocatedViolation[]>();
  for (const violation of violations) {
    const group = groups.get(violation.path) ?? [];
    group.push({ ...violation, zeroBasedLine: violation.line === null ? 0 : violation.line - 1 });
    groups.set(violation.path, group);
  }
  return groups;
}
