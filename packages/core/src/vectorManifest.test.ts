import { existsSync, readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { expect, it } from "vitest";

type Entry = { id: string; package: string; file: string; origin?: { commit: string; path: string } };
const root = new URL("../../../", import.meta.url);
const entries: Entry[] = JSON.parse(readFileSync(new URL("packages/core/vectors/manifest.json", root), "utf8"));
const live = ["core", "host", "theme", "minibot"];

function problems(rows: Entry[]): string[] {
  return rows.flatMap(row => {
    if (row.package === "minicode-vectors") {
      if (!row.origin || !/^[a-f0-9]{40}$/.test(row.origin.commit)) return [`${row.id}: missing frozen provenance`];
      const retired = /^(apps\/minicode-pc|packages\/platform-desktop)\/scripts\/write-[\w-]+\.ts$/.test(row.origin.path);
      const contract = /^desktop\/crates\/[^/]+\/(src|tests)\/.+\.rs$/.test(row.origin.path);
      if (!retired && !contract) return [`${row.id}: missing frozen provenance`];
      if (retired && existsSync(new URL(row.origin.path, root))) return [`${row.id}: retired writer still exists`];
      if (contract && !existsSync(new URL(row.origin.path, root))) return [`${row.id}: contract source is missing`];
      return [];
    }
    const owner = live.find(name => row.package === `@minicode/${name}`);
    if (!owner || row.origin || !existsSync(new URL(`packages/${owner}/scripts/write-vectors.ts`, root))) return [`${row.id}: no live writer`];
    return [];
  });
}

it("every vector has a surviving live writer or immutable contract provenance", () => {
  expect(problems(entries)).toEqual([]);
  expect(new Set(entries.map(row => row.id)).size).toBe(entries.length);
  for (const row of entries) expect(existsSync(new URL(`packages/core/vectors/${row.file}`, root)), row.id).toBe(true);
});

it("rejects orphan ownership, missing frozen provenance and a live writer disguised as frozen", () => {
  const row = { id: "fixture/case", file: "fixture/case.json" };
  expect(problems([{ ...row, package: "@minicode/removed" }])).toEqual(["fixture/case: no live writer"]);
  expect(problems([{ ...row, package: "minicode-vectors" }])).toEqual(["fixture/case: missing frozen provenance"]);
  expect(problems([{ ...row, package: "@minicode/core", origin: { commit: "a".repeat(40), path: "obsolete.ts" } }])).toEqual(["fixture/case: no live writer"]);
  expect(problems([{ ...row, package: "minicode-vectors", origin: { commit: "a".repeat(40), path: "packages/core/scripts/write-vectors.ts" } }])).toEqual(["fixture/case: missing frozen provenance"]);
  expect(problems([{ ...row, package: "minicode-vectors", origin: { commit: "a".repeat(40), path: "desktop/crates/missing/src/contract.rs" } }])).toEqual(["fixture/case: contract source is missing"]);
});

it("native language discovery preserves the historical fixture and changes only the approved file kinds", () => {
  const original = readFileSync(new URL("packages/core/vectors/editor/languages.json", root), "utf8");
  expect(createHash("sha256").update(original).digest("hex")).toBe("bedc334b0f80261b58026ae7a832be02ffc12b13566abf8a567b7cf36d00b59c");
  const row = entries.find(row => row.id === "editor/languages");
  expect(row?.file).toBe("editor/languages-native.json");
  expect(row?.origin).toEqual({ commit: "fafca7027bae132be4db04cb61af461e6b48424d", path: "desktop/crates/syntax/src/editor.rs" });
  const current = JSON.parse(readFileSync(new URL(`packages/core/vectors/${row!.file}`, root), "utf8"));
  const previous: { input: { path: string }; output: string | null }[] = JSON.parse(original);
  expect(current).toEqual(previous.map(test => ({
    ...test,
    output: test.input.path === "Makefile" ? "makefile" : test.input.path === ".env" ? "properties" : test.output,
  })));
});

it("the token corpus keeps its historical cases and swaps only the copied samples for synthetic ones", () => {
  const original = readFileSync(new URL("packages/core/vectors/editor/token-corpus.json", root), "utf8");
  expect(createHash("sha256").update(original).digest("hex")).toBe("7fd989895520fd1e1e30f3633a70e1666223cb0ce8ada4113f47908bf55a87e2");
  const row = entries.find(row => row.id === "editor/token-corpus");
  expect(row?.file).toBe("editor/token-corpus-synthetic.json");
  expect(row?.origin?.commit).toBe("2480398f687a780d56f9f025c1c43c9c87454e66");
  expect(row?.origin).toEqual(entries.find(other => other.id === "workspace/open")?.origin);
  type Case = { input: { file: string }; output: { language: string; runs: [number, number, string][] } };
  const previous: Case[] = JSON.parse(original);
  const current: Case[] = JSON.parse(readFileSync(new URL(`packages/core/vectors/${row!.file}`, root), "utf8"));
  const replacements = new Map([
    ["Dockerfile", "Dockerfile.synthetic"],
    ["sample.c", "synthetic.c"],
    ["sample.cpp", "synthetic.cpp"],
    ["sample.java", "synthetic.java"],
    ["sample.json", "synthetic.json"],
    ["sample.md", "synthetic.md"],
    ["sample.proto", "synthetic.proto"],
    ["sample.ps1", "synthetic.ps1"],
    ["sample.r", "synthetic.r"],
    ["sample.scala", "synthetic.scala"],
    ["sample.xml", "synthetic.xml"],
  ]);
  const added = new Set(replacements.values());
  expect(current.filter(test => !added.has(test.input.file))).toEqual(previous.filter(test => !replacements.has(test.input.file)));
  const classes = (test: Case | undefined) => [...new Set(test?.output.runs.map(run => run[2].split(" ")[0]))].sort();
  for (const [copied, synthetic] of replacements) {
    const before = previous.find(test => test.input.file === copied);
    const after = current.find(test => test.input.file === synthetic);
    expect(after?.output.language, synthetic).toBe(before?.output.language);
    expect(classes(after), synthetic).toEqual(classes(before));
  }
});

it("the native history graph keeps the historical lane layout and changes only the drawn geometry", () => {
  const original = readFileSync(new URL("packages/core/vectors/git/graph.json", root), "utf8");
  expect(createHash("sha256").update(original).digest("hex")).toBe("33ae07a2f3b915d8375488cbf1c804ab93cccf6749096ac166aaa52550304384");
  const row = entries.find(row => row.id === "git/graph");
  expect(row?.file).toBe("git/graph-native.json");
  expect(row?.origin).toEqual({ commit: "28b6deed37f8af66782d299e9739359f0c516abb", path: "desktop/crates/client/src/rules/git_rules/graph.rs" });
  type Case = { input: unknown; output: { item: unknown; graph: unknown }[] };
  const layout = (cases: Case[]) => cases.map(test => ({ input: test.input, items: test.output.map(row => row.item) }));
  const current: Case[] = JSON.parse(readFileSync(new URL(`packages/core/vectors/${row!.file}`, root), "utf8"));
  expect(layout(current)).toEqual(layout(JSON.parse(original)));
});
