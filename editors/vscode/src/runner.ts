/** Contains the function that runs the `presmod` binary and other programs. */

import { spawn } from "node:child_process";

/** The result of one `presmod` run. */
export interface CommandResult {
  /** The exit status, or `null` when a signal stopped the process. */
  status: number | null;
  /** The standard output. */
  stdout: string;
  /** The standard error. */
  stderr: string;
}

/**
 * Runs `program` with `args` in `directory` and writes `input` to its standard input.
 *
 * The promise is rejected only when the process cannot start. A nonzero exit status is a
 * valid result, because `presmod check` exits with status 1 when it finds a violation.
 */
export function runProcess(program: string, args: string[], directory: string, input?: string): Promise<CommandResult> {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, { cwd: directory, stdio: ["pipe", "pipe", "pipe"] });
    const stdout: Buffer[] = [];
    const stderr: Buffer[] = [];
    child.stdout.on("data", (chunk: Buffer) => stdout.push(chunk));
    child.stderr.on("data", (chunk: Buffer) => stderr.push(chunk));
    child.on("error", reject);
    child.on("close", (status) => {
      resolve({
        status,
        stdout: Buffer.concat(stdout).toString("utf8"),
        stderr: Buffer.concat(stderr).toString("utf8"),
      });
    });
    // A process that exits before it reads its input closes the pipe. The error from
    // the write is then not relevant, because the exit status reports the result.
    child.stdin.on("error", () => undefined);
    child.stdin.end(input ?? "");
  });
}
