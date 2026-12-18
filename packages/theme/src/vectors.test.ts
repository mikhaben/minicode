import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { THEME_VECTORS } from "../scripts/write-vectors";

type ManifestEntry = { id: string; package: string; file: string; kind: "pure" | "trace" };

const VECTORS = new URL("../../core/vectors/", import.meta.url);
const manifest: ManifestEntry[] = JSON.parse(readFileSync(new URL("manifest.json", VECTORS), "utf8"));
const own = manifest.filter((entry) => entry.package === "@minicode/theme");

describe("theme vectors", () => {
  it("has a writer for every manifest entry of this package and a manifest entry for every writer", () => {
    expect(own.map((entry) => entry.id).sort()).toEqual(Object.keys(THEME_VECTORS).sort());
  });

  for (const entry of own) {
    it(`${entry.id} is current with the real implementation`, async () => {
      const write = THEME_VECTORS[entry.id];
      if (!write) throw new Error(`no writer for vector module ${entry.id}; add it to packages/theme/scripts/write-vectors.ts`);
      await expect(write()).toMatchFileSnapshot(new URL(entry.file, VECTORS).pathname);
    });
  }
});
