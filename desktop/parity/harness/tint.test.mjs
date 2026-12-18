import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import vm from "node:vm";

const source = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "page.js"), "utf8");
const { nativeTint, shellFill } = vm.runInNewContext(`${source}\n({ nativeTint, shellFill })`);

const recordedFromAppearanceTs = [
  {
    name: "default appearance",
    input: { appearance: { hue: 240, saturation: 0, lightness: 9, accent: null }, sidebarOpacity: "0.85", windowBackgroundOpacity: "0.4" },
    sent: { background: { r: 23, g: 23, b: 23 }, opacity: 0.91 },
  },
  {
    name: "warm custom appearance with a half sidebar opacity",
    input: { appearance: { hue: 20, saturation: 40, lightness: 22, accent: "#7c3aed" }, sidebarOpacity: "0.5", windowBackgroundOpacity: "0.4" },
    sent: { background: { r: 79, g: 49, b: 34 }, opacity: 0.7 },
  },
  {
    name: "saturated custom appearance at the minimum sidebar opacity",
    input: { appearance: { hue: 300, saturation: 100, lightness: 3, accent: null }, sidebarOpacity: "0.15", windowBackgroundOpacity: "0.4" },
    sent: { background: { r: 15, g: 0, b: 15 }, opacity: 0.49 },
  },
];

for (const { name, input, sent } of recordedFromAppearanceTs) {
  test(`the harness tint equals what appearance.ts sends to set_window_glass_enabled: ${name}`, () => {
    const tint = nativeTint(input);
    assert.deepEqual({ ...tint.background }, sent.background);
    assert.ok(Math.abs(tint.opacity - sent.opacity) < 1e-9, `opacity ${tint.opacity} differs from ${sent.opacity}`);
  });
}

test("the harness clamps the window alpha the way macos.rs prepare_glass does", () => {
  assert.equal(shellFill({ background: { r: 255, g: 0, b: 51 }, opacity: 0.05 }).alpha, 0.15);
  assert.equal(shellFill({ background: { r: 255, g: 0, b: 51 }, opacity: 1.4 }).alpha, 1);
  assert.deepEqual({ ...shellFill({ background: { r: 255, g: 0, b: 51 }, opacity: 0.91 }) }, { red: 1, green: 0, blue: 0.2, alpha: 0.91 });
});

test("a lightness above the appearance range is clamped before the colour is derived", () => {
  const tint = nativeTint({ appearance: { hue: 240, saturation: 0, lightness: 80 }, sidebarOpacity: "0.85", windowBackgroundOpacity: "0.4" });
  assert.deepEqual({ ...tint.background }, { r: 77, g: 77, b: 77 });
});
