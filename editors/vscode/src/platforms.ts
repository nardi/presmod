/**
 * Contains the names for the release archives and the binary on each platform.
 *
 * The module has no dependency on the `vscode` API, so that the tests can import it.
 */

/** The release archive and the binary for one platform. */
export interface PlatformRelease {
  /** The name of the archive in the GitHub release. */
  archiveName: string;
  /** The name of the binary in the archive. */
  binaryName: string;
}

/**
 * The Rust target for each Node.js platform and architecture. Linux uses the static musl
 * binary, which runs with any C library.
 */
const RUST_TARGETS: Record<string, string> = {
  "linux-x64": "x86_64-unknown-linux-musl",
  "linux-arm64": "aarch64-unknown-linux-musl",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
  "win32-x64": "x86_64-pc-windows-msvc",
};

/**
 * Returns the release archive and the binary name for a platform, or `undefined` when the
 * release contains no binary for it.
 */
export function findPlatformRelease(platform: string, architecture: string): PlatformRelease | undefined {
  const target = RUST_TARGETS[`${platform}-${architecture}`];
  if (target === undefined) {
    return undefined;
  }
  const isWindows = platform === "win32";
  return {
    archiveName: `presmod-${target}.${isWindows ? "zip" : "tar.gz"}`,
    binaryName: isWindows ? "presmod.exe" : "presmod",
  };
}

/** Returns the URL of a file in the GitHub release for `version`. */
export function createReleaseUrl(version: string, fileName: string): string {
  return `https://github.com/nardi/presmod/releases/download/v${version}/${fileName}`;
}

/**
 * Returns the SHA-256 checksum for `fileName` from the content of a checksum file, or
 * `undefined` when the file has no line for it.
 *
 * Each line of the checksum file contains a hexadecimal checksum and a file name, as
 * `sha256sum` writes them. A `*` before the name marks binary mode and is ignored.
 */
export function findChecksum(checksums: string, fileName: string): string | undefined {
  for (const line of checksums.split(/\r?\n/)) {
    const match = /^([0-9a-fA-F]{64})\s+\*?(.+)$/.exec(line.trim());
    if (match !== null && match[2] === fileName) {
      return match[1].toLowerCase();
    }
  }
  return undefined;
}
