import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const corpus = dirname(fileURLToPath(import.meta.url));
const inventory = JSON.parse(readFileSync(join(corpus, "provenance.json"), "utf8"));
const STATUSES = new Set(["synthetic", "minicode", "upstream-license", "shiki-only", "unresolved"]);

function fixtures() {
  const listed = folder => readdirSync(join(corpus, folder), { withFileTypes: true })
    .filter(entry => entry.isFile())
    .map(entry => `${folder}/${entry.name}`);
  return [...listed("code"), ...listed("editor-tokens"), ...listed("editor"), ...listed("editor/structure/files")].sort();
}

test("every fixture has exactly one provenance entry", () => {
  assert.deepEqual(Object.keys(inventory).sort(), fixtures());
});

test("each entry states what is known about its origin and terms", () => {
  for (const [path, entry] of Object.entries(inventory)) {
    assert.ok(STATUSES.has(entry.status), `${path}: unknown status ${entry.status}`);
    if (entry.status === "upstream-license") {
      assert.ok(entry.source && entry.terms && entry.evidence && entry.scope, `${path}: an upstream copy needs its source, terms, evidence and the scope check that ties the terms to this file`);
    }
    if (entry.status === "unresolved") assert.ok(entry.source, `${path}: an unresolved copy needs the source it cites`);
    for (const notice of entry.notices ?? []) assert.ok(existsSync(join(corpus, notice)), `${path}: missing ${notice}`);
  }
});

test("every license file in licenses is some entry's notice", () => {
  const used = new Set(Object.values(inventory).flatMap(entry => entry.notices ?? []));
  for (const name of readdirSync(join(corpus, "licenses"))) {
    assert.ok(used.has(`licenses/${name}`), `licenses/${name} is no entry's notice`);
  }
});

test("a file written for this project cites no upstream source", () => {
  for (const [path, entry] of Object.entries(inventory)) {
    if (entry.status !== "synthetic") continue;
    const tail = readFileSync(join(corpus, path), "utf8").trimEnd().split("\n").slice(-3).join("\n");
    assert.doesNotMatch(tail, /\bFrom https?:\/\//, `${path} is marked synthetic but cites an upstream source`);
  }
});
