import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { checkPackageBoundaries } from "./check-package-boundaries.mjs";

function fixture(t, sources, manifests = {}) {
  const root = mkdtempSync(join(tmpdir(), "minicode-package-boundaries-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const defaults = {};
  for (const id of ["protocol", "theme", "host", "core", "client", "minibot", "modals", "platform-native", "ui-native"]) defaults[`packages/${id}/src/index.ts`] = "export {};";
  for (const id of ["minicode-mobile", "minibot-mobile"]) defaults[`mobile/${id}/src/index.ts`] = "export {};";
  for (const [path, text] of Object.entries({ ...defaults, ...sources })) {
    const file = join(root, path); mkdirSync(join(file, ".."), { recursive: true }); writeFileSync(file, text);
    const [kind, id] = path.split("/");
    writeFileSync(join(root, kind, id, "package.json"), JSON.stringify({ name: `@minicode/${id}`, exports: { ".": "./src/index.ts", "./react": "./src/react.tsx", "./tauri": "./src/tauri.ts" }, ...manifests[id] }));
  }
  return root;
}
test("accepts the headless graph and separate React entry", t => {
  const root = fixture(t, { "packages/client/src/index.ts": 'export const value = 1;', "packages/client/src/react.tsx": 'import React from "react"; import {value} from "./index";', "packages/minibot/src/index.ts": 'export {value} from "@minicode/client";' });
  assert.deepEqual(checkPackageBoundaries(root), []);
});
test("rejects relative app imports and manifest edges", t => {
  const root = fixture(t, { "packages/client/src/index.ts": 'export * from "../../../mobile/minicode-mobile/src/index";', "mobile/minicode-mobile/src/index.ts": 'export const app = 1;' }, { client: { dependencies: { "@minicode/minicode-mobile": "workspace:*" } } });
  const failures = checkPackageBoundaries(root);
  assert.equal(failures.length, 2);
  assert.ok(failures.some(line => line.includes("forbidden resolved package edge")));
  assert.ok(failures.some(line => line.includes("forbidden package dependency")));
});
test("rejects dynamic platform imports through a barrel and UI credentials", t => {
  const root = fixture(t, { "packages/client/src/index.ts": 'export * from "./bridge";', "packages/client/src/bridge.ts": 'export const load = () => import("./react");', "packages/client/src/react.tsx": 'import React from "react";', "packages/ui-native/src/index.ts": 'import * as secrets from "expo-secure-store";' });
  const failures = checkPackageBoundaries(root);
  assert.equal(failures.length, 2);
  assert.ok(failures.some(line => line.includes("platform entry")));
  assert.ok(failures.some(line => line.includes("forbidden ui-native import")));
});
test("rejects client importing minibot, Node, and aliases resolving to an app", t => {
  const root = fixture(t, { "packages/client/src/index.ts": 'import "@minicode/minibot"; import "node:fs"; import "@app/index";', "packages/minibot/src/index.ts": '', "mobile/minicode-mobile/src/index.ts": '' });
  writeFileSync(join(root, "packages/client/tsconfig.json"), JSON.stringify({ compilerOptions: { baseUrl: ".", paths: { "@app/*": ["../../mobile/minicode-mobile/src/*"] } } }));
  const failures = checkPackageBoundaries(root);
  assert.equal(failures.length, 3);
  assert.ok(failures.some(line => line.includes("node:fs")));
  assert.ok(failures.some(line => line.includes("@app/index")));
});

test("missing discovery roots and expected packages cannot report clean boundaries", t => {
  const root = mkdtempSync(join(tmpdir(), "boundaries-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  assert.notEqual(checkPackageBoundaries(root).length, 0);
  mkdirSync(join(root, "mobile"));
  mkdirSync(join(root, "packages"));
  assert.ok(checkPackageBoundaries(root).some(line => line.includes("packages/core")));
});

test("an absent package or a package with only tests cannot hide an incomplete scan", t => {
  const root = fixture(t, {});
  rmSync(join(root, "packages/core/package.json"));
  assert.ok(checkPackageBoundaries(root).some(line => line.includes("missing expected package packages/core")));
  rmSync(join(root, "packages/client/src/index.ts"));
  writeFileSync(join(root, "packages/client/src/only.test.ts"), "export {};");
  assert.ok(checkPackageBoundaries(root).some(line => line.includes("packages/client: src: no eligible production source")));
});

test("the mobile root and both phone packages are required and checked as apps", t => {
  const root = fixture(t, { "mobile/minicode-mobile/src/index.ts": 'import "@minicode/minibot-mobile";' });
  assert.ok(checkPackageBoundaries(root).some(line => line.includes("mobile/minicode-mobile/src/index.ts") && line.includes("forbidden resolved package edge")));
  rmSync(join(root, "mobile/minibot-mobile"), { recursive: true });
  assert.ok(checkPackageBoundaries(root).some(line => line.includes("missing expected package mobile/minibot-mobile")));
  rmSync(join(root, "mobile"), { recursive: true });
  assert.ok(checkPackageBoundaries(root).some(line => line.includes("missing root mobile")));
});

test("only type imports reach the recording demo content, so no app carries it", t => {
  const demo = { "packages/host/src/mock/showcase/index.ts": "export const showcase = 1; export type Showcase = number;" };
  const host = { host: { exports: { ".": "./src/index.ts", "./showcase": "./src/mock/showcase/index.ts" } } };
  const carried = { "packages/host/src/index.ts": 'export { showcase } from "./mock/showcase";', "mobile/minicode-mobile/src/index.ts": 'import { showcase } from "@minicode/host/showcase";' };
  assert.equal(checkPackageBoundaries(fixture(t, { ...demo, ...carried }, host)).filter(line => line.includes("recording demo content")).length, 2);
  assert.deepEqual(checkPackageBoundaries(fixture(t, { ...demo, "packages/host/src/index.ts": 'import type { Showcase } from "./mock/showcase"; export type Seeded = Showcase;' }, host)), []);
});
