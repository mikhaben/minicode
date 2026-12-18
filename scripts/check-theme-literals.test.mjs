import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { ALLOWLIST, checkThemeLiterals, scanText } from "./check-theme-literals.mjs";

const SURFACE = "mobile/minicode-mobile/src/features/x/View.tsx";
const PHONE = "mobile/minicode-mobile/src/screens/X.tsx";

const RED = [
  ["gray opacity class", SURFACE, '<p className="text-content/55">', "color class"],
  ["palette class", SURFACE, '<p className="hover:bg-amber-400/10">', "color class"],
  ["black scrim class", SURFACE, '<div className="bg-black/40" />', "color class"],
  ["white class", SURFACE, '<p className="text-white">', "color class"],
  ["black class", SURFACE, '<video className="w-full bg-black" />', "color class"],
  ["arbitrary radius", SURFACE, '<div className="rounded-[10px]" />', "radius class"],
  ["bare radius", SURFACE, '<div className="rounded px-1" />', "radius class"],
  ["no radius", SURFACE, '<div className="rounded-none" />', "radius class"],
  ["Tailwind 2xl radius", SURFACE, '<div className="rounded-2xl" />', "radius class"],
  ["Tailwind 3xl radius", SURFACE, '<div className="rounded-3xl" />', "radius class"],
  ["Tailwind 4xl side radius", SURFACE, '<div className="rounded-t-4xl" />', "radius class"],
  ["Tailwind shadow", SURFACE, '<div className="shadow-xl" />', "shadow class"],
  ["bare shadow", SURFACE, '<div className="rounded-md shadow" />', "shadow class"],
  ["hex in TS", PHONE, 'const ink = "#fff";', "hex color"],
  ["hex in CSS", "mobile/minicode-mobile/src/styles/index.css", "  color: #e2c08d;", "hex color"],
  ["rgba", PHONE, "backgroundColor: 'rgba(0,0,0,.45)',", "color function"],
  ["hsl", "mobile/minicode-mobile/src/styles/index.css", "  background: hsl(211 92% 62%);", "color function"],
  ["numeric borderRadius", PHONE, "  card: { borderRadius: 12 },", "numeric borderRadius"],
  ["shadowColor", PHONE, "  shadowColor: 'black',", "shadow literal"],
  ["shadowOpacity", PHONE, "  shadowOpacity: 0.22,", "shadow literal"],
  ["side color class", SURFACE, '<div className="border-l-amber-400" />', "color class"],
];

const GREEN = [
  ["text role", SURFACE, '<p className="text-fg-tertiary hover:bg-fill-hover">'],
  ["theme radius classes", SURFACE, '<div className="rounded-md rounded-full rounded-t-sm" />'],
  ["theme shadow class", SURFACE, '<div className="shadow-panel" />'],
  ["a Web Animations easing", SURFACE, '  easing: "ease-out",'],
  ["CSS animation shorthand", "mobile/minicode-mobile/src/styles/index.css", "  animation: notice-in 180ms ease-out;"],
  ["CSS shadow selector", "mobile/minicode-mobile/src/styles/index.css", ".xterm-scrollable-element > .shadow {"],
  ["class words in a comment", SURFACE, "/** Its shadow follows the card; a sharp ease-out. */"],
  ["phone token", PHONE, "color: theme.text,"],
  ["phone radius scale", PHONE, "borderRadius: radius.md,"],
  ["phone shadow scale", PHONE, "...NATIVE_SHADOW.float,"],
  ["CSS role variable", "mobile/minicode-mobile/src/styles/index.css", "  color: var(--mc-text-secondary);"],
  ["side role class", SURFACE, '<div className="border-l-stroke border-t-needs-line" />'],
  ["role classes for deleted names", SURFACE, '<p className="text-fg hover:bg-fill-selected text-link" />'],
  ["role variable for a deleted one", SURFACE, 'style={{ color: "var(--mc-link)" }}'],
  ["CSS words that contain content", "mobile/minicode-mobile/src/styles/index.css", '  content: ""; width: fit-content; place-content: center;'],
  ["deleted names outside the desktop", PHONE, '// text-content var(--theme-hue)'],
];

for (const [name, path, line, rule] of RED) {
  test(`flags ${name}`, () => {
    const findings = scanText(path, line);
    assert.equal(findings.length, 1, findings.join("\n"));
    assert.match(findings[0], new RegExp(`^${path}:1: .+ — ${rule}$`));
  });
}

for (const [name, path, line] of GREEN) {
  test(`accepts ${name}`, () => {
    assert.deepEqual(scanText(path, line), []);
  });
}

test("skips tests, testing helpers and the theme package", () => {
  for (const path of [
    "mobile/minicode-mobile/src/shared/ui/Badge.test.ts",
    "mobile/minicode-mobile/src/testing/markdown.ts",
    "packages/theme/src/tokens.ts",
  ]) assert.deepEqual(scanText(path, 'const c = "#fff";'), [], path);
});

test("every allowlist entry has a reason and is never flagged", () => {
  for (const { path, reason } of ALLOWLIST) {
    assert.ok(reason.length > 0, path);
    assert.deepEqual(scanText(path, 'const red = "#f87171"; <b className="text-red-400" />'), [], path);
  }
});

test("reports file and line across a tree, and ok for a clean tree", (t) => {
  const root = mkdtempSync(join(tmpdir(), "minicode-theme-literals-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (path, text) => {
    mkdirSync(join(root, path, ".."), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  write("mobile/minicode-mobile/src/shared/ui/Clean.tsx", '<p className="text-fg" />\n');
  write("mobile/minicode-mobile/src/shared/ui/Dirty.tsx", 'const a = 1;\n<p className="text-content/55" />\n');
  write(ALLOWLIST[0].path, 'const ansi = "#cd3131";\n');
  const dirty = checkThemeLiterals(["mobile/minicode-mobile/src"], root);
  assert.equal(dirty.files, 2);
  assert.deepEqual(dirty.findings, ["mobile/minicode-mobile/src/shared/ui/Dirty.tsx:2: text-content/55 — color class"]);
  const clean = checkThemeLiterals(["mobile/minicode-mobile/src/shared/ui/Clean.tsx"], root);
  assert.deepEqual(clean, { files: 1, findings: [] });
});

test("missing and empty requested roots cannot report clean coverage", t => {
  const root = mkdtempSync(join(tmpdir(), "theme-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "empty"));
  writeFileSync(join(root, "clean.ts"), "export const ok = true;");
  for (const paths of [["missing"], ["clean.ts", "missing"], ["empty"], []]) {
    assert.notEqual(checkThemeLiterals(paths, root).findings.length, 0, JSON.stringify(paths));
  }
});
