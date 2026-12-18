import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { checkVendor } from "./check-vendor.mjs";

const SYNTAXMATE = {
  "src/lib.rs": "pub mod tokenizer;\n",
  "src/tokenizer.rs": "pub struct Tokenizer;\n",
};
const PATCHES = `# Vendored code

| Patch | Monocode commits | Marker |
| --- | --- | --- |
| Backdrop blur | 76f9b233 | \`gpui-pre/src/scene.rs\` \`pub fn backdrop_blur_marker\` |
| Frame statistics | f8540190 | \`gpui-pre/src/frame_stats.rs\` |
`;

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "native-vendor-"));
  const write = (path, text) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  const syntaxmate = Object.entries(SYNTAXMATE).map(([path, text]) => {
    write(`syntaxmate/${path}`, text);
    return `sha256 ${createHash("sha256").update(text).digest("hex")} ${path}`;
  });
  write("syntaxmate/SOURCE", `syntaxmate 0.2.1 crate-sha256 ${"d4".repeat(32)}\n${syntaxmate.join("\n")}\n`);
  write("PATCHES.md", PATCHES);
  write("gpui-pre/src/scene.rs", "pub fn backdrop_blur_marker(sigma: f32) {}\n");
  write("gpui-pre/src/frame_stats.rs", "pub struct FrameStats;\n");
  return { root, write, cleanup: () => rmSync(root, { recursive: true, force: true }) };
}

test("a faithful copy passes", () => {
  const { root, cleanup } = fixture();
  try {
    assert.deepEqual(checkVendor(root), []);
  } finally {
    cleanup();
  }
});

test("an extra unlisted file is an error", () => {
  const { root, write, cleanup } = fixture();
  try {
    write("syntaxmate/src/extra.rs", "pub fn extra() {}\n");
    assert.deepEqual(checkVendor(root), ["syntaxmate/src/extra.rs: not listed in SOURCE"]);
  } finally {
    cleanup();
  }
});

test("a listed file that is gone is an error", () => {
  const { root, cleanup } = fixture();
  try {
    rmSync(join(root, "syntaxmate/src/lib.rs"));
    assert.deepEqual(checkVendor(root), ["syntaxmate/src/lib.rs: listed in SOURCE but missing"]);
  } finally {
    cleanup();
  }
});

test("a removed patch marker names the patch", () => {
  const { root, write, cleanup } = fixture();
  try {
    write("gpui-pre/src/scene.rs", "pub fn other(sigma: f32) {}\n");
    assert.deepEqual(checkVendor(root), ['patch "Backdrop blur": gpui-pre/src/scene.rs no longer contains pub fn backdrop_blur_marker']);
  } finally {
    cleanup();
  }
});

test("a removed marker file names the patch", () => {
  const { root, cleanup } = fixture();
  try {
    rmSync(join(root, "gpui-pre/src/frame_stats.rs"));
    assert.deepEqual(checkVendor(root), ['patch "Frame statistics": marker file gpui-pre/src/frame_stats.rs is missing']);
  } finally {
    cleanup();
  }
});

test("an unrecorded syntaxmate edit names the file and the way to record it", () => {
  const { root, write, cleanup } = fixture();
  try {
    write("syntaxmate/src/tokenizer.rs", "pub struct Tokenizer(u8);\n");
    assert.deepEqual(checkVendor(root), ["syntaxmate/src/tokenizer.rs: digest differs from SOURCE; the copy was edited, record the change as a syntaxmate row in PATCHES.md, or run vendor-syntaxmate.sh"]);
  } finally {
    cleanup();
  }
});

test("a syntaxmate edit recorded in PATCHES.md passes while its marker stays", () => {
  const { root, write, cleanup } = fixture();
  try {
    write("syntaxmate/src/tokenizer.rs", "pub struct Tokenizer(u8);\n");
    write("PATCHES.md", `${PATCHES}| Tokenizer width | — | \`syntaxmate/src/tokenizer.rs\` \`Tokenizer(u8)\` |\n`);
    assert.deepEqual(checkVendor(root), []);
    write("syntaxmate/src/tokenizer.rs", "pub struct Tokenizer(u16);\n");
    assert.deepEqual(checkVendor(root), ['patch "Tokenizer width": syntaxmate/src/tokenizer.rs no longer contains Tokenizer(u8)']);
  } finally {
    cleanup();
  }
});

test("the repository's vendor folder passes", () => {
  assert.deepEqual(checkVendor(), []);
  assert.match(readFileSync(new URL("../vendor/syntaxmate/SOURCE", import.meta.url), "utf8"), /^syntaxmate 0\.2\.1 crate-sha256 d499c511742596820f38dcdd9eebfc41c28188d98d86c11866ec9b0f6998eda2\n/);
});

test("vendor refresh writes beside its own script regardless of caller cwd", t => {
  const root = mkdtempSync(join(tmpdir(), "desktop-vendor-refresh-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const desktop = join(root, "checkout/desktop");
  const script = join(desktop, "scripts/vendor-syntaxmate.sh");
  mkdirSync(dirname(script), { recursive: true });
  mkdirSync(join(desktop, "vendor"));
  writeFileSync(script, readFileSync(new URL("./vendor-syntaxmate.sh", import.meta.url)));
  const files = ["Cargo.toml", "LICENSE", "THIRD_PARTY_LICENSES.md", "README.md", "CHANGELOG.md", "src/lib.rs"];
  for (const file of files) {
    const path = join(root, "syntaxmate-0.2.1", file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, file);
  }
  const archive = join(root, "syntaxmate-0.2.1.crate");
  execFileSync("tar", ["-czf", archive, "-C", root, "syntaxmate-0.2.1"], { timeout: 10_000 });
  const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
  execFileSync("/bin/sh", [script, archive, digest], { cwd: root, timeout: 10_000 });
  for (const file of files) assert.equal(readFileSync(join(desktop, "vendor/syntaxmate", file), "utf8"), file);
  assert.match(readFileSync(join(desktop, "vendor/syntaxmate/SOURCE"), "utf8"), new RegExp(`^syntaxmate 0.2.1 crate-sha256 ${digest}\\n`));
});
