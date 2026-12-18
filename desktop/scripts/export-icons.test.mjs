import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { filledHugeicon, markHugeicon, materialIconTable, publishIcons, rustEnum, svg, treeDifference } from "./export-icons.mjs";

test("the split Lucide module resolves assets from its deeper directory", () => {
  const rendered = rustEnum("LucideIcon", [{ variant: "Zap", path: "icons/lucide/zap.svg" }], "../../../assets/");
  assert.match(rendered, /include_bytes!\("\.\.\/\.\.\/\.\.\/assets\/icons\/lucide\/zap\.svg"\)/);
});

test("every Hugeicons element gets the wrapper's stroke, as HugeiconsIcon draws it", () => {
  const out = svg([["circle", { cx: 12, cy: 12, r: 1, fill: "currentColor" }]], "1.75", {}, { stroke: "currentColor", strokeWidth: "1.75" });
  assert.match(out, /<circle cx="12" cy="12" r="1" fill="black" stroke="black" stroke-width="1.75"\/>/);
});

test("the check names a missing, stale or unexpected generated file", () => {
  const root = mkdtempSync(join(tmpdir(), "export-icons-test-"));
  try {
    const tree = (name, files) => {
      const dir = join(root, name);
      for (const [path, text] of Object.entries(files)) {
        mkdirSync(join(dir, path, ".."), { recursive: true });
        writeFileSync(join(dir, path), text);
      }
      return dir;
    };
    const fresh = { "assets/hugeicons.LICENSE": "MIT", "assets/icons/lucide/zap.svg": "a", "src/icon/names.rs": "n", "src/icon/names/lucide.rs": "l" };
    const expected = tree("expected", fresh);
    assert.equal(treeDifference(expected, tree("same", fresh)), null);
    assert.equal(treeDifference(expected, tree("missing", { "assets/hugeicons.LICENSE": "MIT", "src/icon/names.rs": "n" })), "missing assets/icons/lucide/zap.svg");
    assert.equal(treeDifference(expected, tree("stale-license", { ...fresh, "assets/hugeicons.LICENSE": "All rights reserved" })), "stale assets/hugeicons.LICENSE");
    const withoutLucide = Object.fromEntries(Object.entries(fresh).filter(([path]) => path !== "src/icon/names/lucide.rs"));
    assert.equal(treeDifference(expected, tree("missing-enum", withoutLucide)), "missing src/icon/names/lucide.rs");
    assert.equal(treeDifference(expected, tree("stale-enum", { ...fresh, "src/icon/names/lucide.rs": "old" })), "stale src/icon/names/lucide.rs");
    assert.equal(treeDifference(expected, tree("stale", { ...fresh, "src/icon/names.rs": "old" })), "stale src/icon/names.rs");
    assert.equal(treeDifference(expected, tree("extra", { ...fresh, "assets/icons/lucide/x.svg": "b" })), "unexpected assets/icons/lucide/x.svg");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the material table keeps the first usable icon per name and only the glyphs the pack ships", () => {
  const pack = {
    fileIcons: {
      icons: [
        { name: "off", fileExtensions: ["rs"], disabled: true },
        { name: "themed", fileExtensions: ["rs"], enabledFor: ["x"] },
        { name: "rust", fileExtensions: ["rs"], fileNames: ["cargo.lock"] },
        { name: "later", fileExtensions: ["rs"] },
        { name: "unshipped", fileNames: ["notes.md"] },
      ],
    },
    folderIcons: [{ name: "specific", icons: [] }],
    getIconSvg: (name) => (name === "unshipped" ? null : `<svg id="${name}"/>`),
  };
  assert.deepEqual(materialIconTable(pack), {
    files: { "cargo.lock": "rust", "notes.md": "unshipped" },
    exts: { rs: "rust" },
    folders: {},
    svgs: { file: '<svg id="file"/>', folder: '<svg id="folder"/>', "folder-open": '<svg id="folder-open"/>', rust: '<svg id="rust"/>' },
  });
});

test("the folder table holds every spelling the pack itself matches, as the pack answers it", () => {
  const spellings = { src: "folder-src", _src: "folder-src", __tests__: "folder-test", tests: "folder-test" };
  const pack = {
    fileIcons: { icons: [] },
    folderIcons: [
      { name: "classic", icons: [{ name: "folder-classic", folderNames: ["src"] }] },
      {
        name: "specific",
        icons: [
          { name: "folder-off", folderNames: ["lib"], disabled: true },
          { name: "folder-src", folderNames: ["src"] },
          { name: "folder-test", folderNames: ["__tests__"] },
        ],
      },
    ],
    getFolderIcon: ({ folderName }) => spellings[folderName] ?? "folder",
    getIconSvg: (name) => `<svg id="${name}"/>`,
  };
  assert.deepEqual(materialIconTable(pack).folders, spellings);
});

test("each folder glyph ships with its open twin when the pack has one", () => {
  const pack = {
    fileIcons: { icons: [] },
    folderIcons: [{ name: "specific", icons: [{ name: "folder-src", folderNames: ["src"] }, { name: "folder-docs", folderNames: ["docs"] }] }],
    getFolderIcon: ({ folderName }) => ({ src: "folder-src", docs: "folder-docs" })[folderName] ?? "folder",
    getIconSvg: (name) => (name === "folder-docs-open" ? null : `<svg id="${name}"/>`),
  };
  assert.deepEqual(Object.keys(materialIconTable(pack).svgs).filter((name) => name.endsWith("-open")), ["folder-open", "folder-src-open"]);
});

test("a filled Hugeicon fills every shape and keeps its stroke, as fill=currentColor draws it", () => {
  const out = filledHugeicon([["path", { d: "M5 11L12 2" }]]);
  assert.match(out, /<path d="M5 11L12 2" stroke="black" stroke-width="1.75" fill="black"\/>/);
  assert.match(out, /<svg [^>]*fill="none">/, "the root keeps fill none so only the shapes fill");
});

test("a brand or harness mark fills its shapes with no stroke, so the mark keeps its drawn weight", () => {
  const out = markHugeicon([["path", { d: "M5 11L12 2", fillRule: "evenodd" }]]);
  assert.match(out, /<path d="M5 11L12 2" fill-rule="evenodd" fill="black" stroke="none"\/>/);
  assert.doesNotMatch(out, /stroke-width/);
});

function write(dir, files) {
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(join(dir, path, ".."), { recursive: true });
    writeFileSync(join(dir, path), text);
  }
  return dir;
}

function snapshot(dir) {
  const found = {};
  const walk = (at, prefix) => {
    for (const entry of readdirSync(at, { withFileTypes: true })) {
      const path = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) walk(join(at, entry.name), path);
      else found[path] = readFileSync(join(at, entry.name), "utf8");
    }
  };
  walk(dir, "");
  assert.deepEqual(readdirSync(dir).filter((name) => name.startsWith(".")), [], "no staging folder is left behind");
  return found;
}

const PREVIOUS = {
  "assets/icons/hugeicons/zap.svg": "previous zap",
  "assets/icons/lucide/x.svg": "previous x",
  "assets/hugeicons.LICENSE": "previous hugeicons license",
  "assets/lucide.LICENSE": "previous lucide license",
  "assets/material-icons.json": "previous table",
  "assets/material-icons.LICENSE": "previous material license",
  "src/icon/names.rs": "previous enum",
  "src/icon/names/lucide.rs": "previous lucide enum",
  "assets/providers/claude.svg": "hand-made, not generated",
  "src/icon.rs": "hand-written module",
};

function scratch(t) {
  const root = mkdtempSync(join(tmpdir(), "export-icons-publish-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

test("a Hugeicons package whose exports name a missing file leaves the previous icons, licenses and enums untouched", async (t) => {
  const root = scratch(t);
  const project = write(join(root, "project"), {
    "package.json": JSON.stringify({ name: "fixture" }),
    "desktop/scripts/icons.json": JSON.stringify({ hugeicons: [{ name: "Zap", glyph: "ZapIcon" }], filledHugeicons: [], markHugeicons: [], localHugeicons: {}, lucide: [], localLucide: {} }),
    "node_modules/@hugeicons/core-free-icons/package.json": JSON.stringify({ name: "@hugeicons/core-free-icons", exports: { "./*": { require: "./dist/cjs/*.js", import: "./dist/esm/*.js" }, "./package.json": "./package.json" } }),
    "node_modules/@hugeicons/core-free-icons/dist/esm/ZapIcon.js": "const ZapIcon = [];\nexport { ZapIcon as default };\n",
  });
  const target = write(join(root, "ui"), PREVIOUS);
  await assert.rejects(publishIcons(project, target), /Cannot find module .*dist\/cjs\/ZapIcon\.js/);
  assert.deepEqual(snapshot(target), PREVIOUS);
});

test("an export that fails after writing part of its output leaves the previous tree and no staging folder", async (t) => {
  const target = write(join(scratch(t), "ui"), PREVIOUS);
  const failing = async (_root, out) => {
    write(out, { "assets/icons/hugeicons/zap.svg": "half-written", "assets/hugeicons.LICENSE": "half-written" });
    throw new Error("glyph AlertCircleIcon is missing");
  };
  await assert.rejects(publishIcons("unused", target, failing), /glyph AlertCircleIcon is missing/);
  assert.deepEqual(snapshot(target), PREVIOUS);
});

test("an export that skips a license file is refused before the previous tree changes", async (t) => {
  const target = write(join(scratch(t), "ui"), PREVIOUS);
  const incomplete = async (_root, out) => {
    write(out, {
      "assets/icons/hugeicons/zap.svg": "new zap",
      "assets/lucide.LICENSE": "new lucide license",
      "assets/material-icons.json": "new table",
      "assets/material-icons.LICENSE": "new material license",
      "src/icon/names.rs": "new enum",
      "src/icon/names/lucide.rs": "new lucide enum",
    });
    return { hugeicons: 1, hugeiconFiles: 1, lucide: 0 };
  };
  await assert.rejects(publishIcons("unused", target, incomplete), /the export produced no assets\/hugeicons\.LICENSE, so .* keeps its previous icons/);
  assert.deepEqual(snapshot(target), PREVIOUS);
});

test("a finished export replaces every generated output, drops stale glyphs and keeps files it does not generate", async (t) => {
  const target = write(join(scratch(t), "ui"), { ...PREVIOUS, "assets/icons/hugeicons/retired.svg": "stale glyph" });
  const fresh = {
    "assets/icons/hugeicons/zap.svg": "new zap",
    "assets/icons/lucide/x.svg": "new x",
    "assets/hugeicons.LICENSE": "new hugeicons license",
    "assets/lucide.LICENSE": "new lucide license",
    "assets/material-icons.json": "new table",
    "assets/material-icons.LICENSE": "new material license",
    "src/icon/names.rs": "new enum",
    "src/icon/names/lucide.rs": "new lucide enum",
  };
  const counts = await publishIcons("unused", target, async (_root, out) => {
    write(out, fresh);
    return { hugeicons: 1, hugeiconFiles: 1, lucide: 1 };
  });
  assert.deepEqual(counts, { hugeicons: 1, hugeiconFiles: 1, lucide: 1 });
  assert.deepEqual(snapshot(target), { ...fresh, "assets/providers/claude.svg": "hand-made, not generated", "src/icon.rs": "hand-written module" });
});

