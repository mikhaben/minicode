import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { MINIBOT_VECTORS } from "../scripts/write-vectors";

type ManifestEntry = { id: string; package: string; file: string; kind: "pure" | "trace" };

const VECTORS = join(__dirname, "../../core/vectors");
const WRITE = process.env.MINICODE_WRITE_VECTORS === "1";
const manifest: ManifestEntry[] = JSON.parse(readFileSync(join(VECTORS, "manifest.json"), "utf8"));
const own = manifest.filter((entry) => entry.package === "@minicode/minibot");

describe("minibot vectors", () => {
  test("has a writer for every manifest entry of this package and a manifest entry for every writer", () => {
    expect(own.map((entry) => entry.id).sort()).toEqual(Object.keys(MINIBOT_VECTORS).sort());
  });

  for (const entry of own) {
    test(`${entry.id} is current with the real implementation`, async () => {
      const write = MINIBOT_VECTORS[entry.id];
      if (!write) throw new Error(`no writer for vector module ${entry.id}; add it to packages/minibot/scripts/write-vectors.ts`);
      const path = join(VECTORS, entry.file);
      if (WRITE) {
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, await write());
      }
      expect(readFileSync(path, "utf8")).toBe(await write());
    });
  }
});
