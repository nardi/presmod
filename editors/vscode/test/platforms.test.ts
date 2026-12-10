/** Tests for the release archive names and the checksum file parser. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { createReleaseUrl, findChecksum, findPlatformRelease } from "../src/platforms.ts";

test("each supported platform has an archive with its Rust target", () => {
  assert.deepEqual(findPlatformRelease("linux", "x64"), {
    archiveName: "presmod-x86_64-unknown-linux-musl.tar.gz",
    binaryName: "presmod",
  });
  assert.deepEqual(findPlatformRelease("win32", "x64"), {
    archiveName: "presmod-x86_64-pc-windows-msvc.zip",
    binaryName: "presmod.exe",
  });
  assert.equal(findPlatformRelease("darwin", "arm64")?.archiveName, "presmod-aarch64-apple-darwin.tar.gz");
});

test("a platform without a binary has no release", () => {
  assert.equal(findPlatformRelease("win32", "arm64"), undefined);
  assert.equal(findPlatformRelease("freebsd", "x64"), undefined);
});

test("the release URL contains the version tag", () => {
  assert.equal(
    createReleaseUrl("1.2.3", "SHA256SUMS"),
    "https://github.com/nardi/presmod/releases/download/v1.2.3/SHA256SUMS",
  );
});

test("the checksum file has one line for each archive", () => {
  const hash = "ab".repeat(32);
  const other = "cd".repeat(32);
  const checksums = `${other}  presmod-x86_64-apple-darwin.tar.gz\r\n${hash.toUpperCase()} *presmod-x86_64-pc-windows-msvc.zip\n`;
  assert.equal(findChecksum(checksums, "presmod-x86_64-pc-windows-msvc.zip"), hash);
  assert.equal(findChecksum(checksums, "presmod-x86_64-apple-darwin.tar.gz"), other);
  assert.equal(findChecksum(checksums, "missing.zip"), undefined);
});
