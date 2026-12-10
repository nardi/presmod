/** Contains the selection and the download of the `presmod` binary. */

import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

import { runProcess } from "./runner.ts";
import { createReleaseUrl, findChecksum, findPlatformRelease } from "./platforms.ts";

/**
 * Selects the `presmod` binary in this order: the `presmod.path` setting, the binary in
 * the extension package and a binary that was downloaded from the GitHub release with
 * the version of the extension.
 */
export class BinaryLocator {
  /** The download that is in progress or complete, if one started. */
  private download: Promise<string> | undefined;
  /** The extension context, which contains the extension and storage paths. */
  private readonly context: vscode.ExtensionContext;

  constructor(context: vscode.ExtensionContext) {
    this.context = context;
  }

  /** Returns the path of the binary and downloads the binary when necessary. */
  async locateBinary(): Promise<string> {
    const configured = vscode.workspace.getConfiguration("presmod").get<string>("path", "");
    if (configured !== "") {
      return configured;
    }
    const binaryName = process.platform === "win32" ? "presmod.exe" : "presmod";
    const packaged = path.join(this.context.extensionPath, "bin", binaryName);
    if (fs.existsSync(packaged)) {
      ensureExecutable(packaged);
      return packaged;
    }
    if (this.download === undefined) {
      this.download = this.downloadBinary();
      // A failed download is tried again at the next call.
      this.download.catch(() => {
        this.download = undefined;
      });
    }
    return this.download;
  }

  /**
   * Downloads the release archive for this platform, checks its SHA-256 checksum and
   * extracts the binary into the extension storage directory.
   */
  private async downloadBinary(): Promise<string> {
    const version: string = this.context.extension.packageJSON.version;
    const release = findPlatformRelease(process.platform, process.arch);
    if (release === undefined) {
      throw new Error(
        `No presmod binary exists for ${process.platform}-${process.arch}. ` +
          "Install presmod and set `presmod.path`.",
      );
    }
    const directory = path.join(this.context.globalStorageUri.fsPath, version);
    const binary = path.join(directory, release.binaryName);
    if (fs.existsSync(binary)) {
      return binary;
    }
    return vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: `Downloading presmod ${version}` },
      async () => {
        const archive = await fetchBytes(createReleaseUrl(version, release.archiveName));
        const checksums = (await fetchBytes(createReleaseUrl(version, "SHA256SUMS"))).toString("utf8");
        const expected = findChecksum(checksums, release.archiveName);
        const actual = createHash("sha256").update(archive).digest("hex");
        if (expected !== actual) {
          throw new Error(`The checksum of ${release.archiveName} does not match the checksum file.`);
        }
        // The archive is extracted into a temporary directory, so that an interrupted
        // download does not leave a partial binary at the final path.
        fs.mkdirSync(this.context.globalStorageUri.fsPath, { recursive: true });
        const temporary = fs.mkdtempSync(path.join(this.context.globalStorageUri.fsPath, "download-"));
        try {
          const archivePath = path.join(temporary, release.archiveName);
          fs.writeFileSync(archivePath, archive);
          // `tar` reads both archive formats: GNU tar on Linux and bsdtar on macOS and
          // Windows.
          const result = await runProcess("tar", ["-xf", archivePath, "-C", temporary], temporary);
          if (result.status !== 0) {
            throw new Error(`Cannot extract ${release.archiveName}: ${result.stderr}`);
          }
          const extracted = path.join(temporary, release.binaryName);
          fs.chmodSync(extracted, 0o755);
          fs.mkdirSync(directory, { recursive: true });
          fs.renameSync(extracted, binary);
        } finally {
          fs.rmSync(temporary, { recursive: true, force: true });
        }
        return binary;
      },
    );
  }
}

/**
 * Sets the executable permission on `binary` when it is not set. Some extension
 * installers do not keep the file mode that the package contains.
 */
function ensureExecutable(binary: string): void {
  if (process.platform === "win32") {
    return;
  }
  try {
    fs.accessSync(binary, fs.constants.X_OK);
  } catch {
    // The extension directory can be read-only. The run of the binary then reports
    // the error.
    try {
      fs.chmodSync(binary, 0o755);
    } catch {}
  }
}

/** Downloads `url` and returns the response body. */
async function fetchBytes(url: string): Promise<Buffer> {
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`Cannot download ${url}: HTTP status ${response.status}.`);
  }
  return Buffer.from(await response.arrayBuffer());
}
