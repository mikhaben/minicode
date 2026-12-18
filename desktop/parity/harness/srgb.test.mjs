import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { PNG } from "pngjs";
import { buildGlassHarness } from "../capture-baseline.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const DISPLAY_P3_3EF0B1 = join(here, "..", "..", "crates", "platform", "tests", "fixtures", "display-p3-3ef0b1.png");

function firstPixel(path) {
  const { data } = PNG.sync.read(readFileSync(path));
  return [data[0], data[1], data[2]];
}

test("the harness writes a Display P3 capture as its sRGB values", { skip: process.platform !== "darwin" && "the harness runs on macOS only", timeout: 300_000 }, async () => {
  const directory = mkdtempSync(join(tmpdir(), "parity-srgb-"));
  try {
    assert.deepEqual(firstPixel(DISPLAY_P3_3EF0B1), [122, 237, 181]);
    const harness = await buildGlassHarness(directory);
    const out = join(directory, "srgb.png");
    execFileSync(harness, ["--to-srgb", DISPLAY_P3_3EF0B1, "--out", out]);
    const srgb = firstPixel(out);
    [62, 240, 177].forEach((expected, channel) => assert.ok(Math.abs(srgb[channel] - expected) <= 1, `${srgb} is not within one level of 62,240,177`));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
