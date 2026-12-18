import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { CORE_VECTORS } from "../scripts/write-vectors";
import { AUTOMATION_STATUS_VECTORS } from "../scripts/vectors/automationStatus";
import { MACHINE_TIMING_VECTORS } from "../scripts/vectors/machineTimings";
import { SESSION_ORDER_VECTORS } from "../scripts/vectors/sessionOrder";
import { TIME_VECTORS } from "../scripts/vectors/time";

type ManifestEntry = { id: string; package: string; file: string; kind: "pure" | "trace" };

const VECTORS = new URL("../vectors/", import.meta.url);
const manifest: ManifestEntry[] = JSON.parse(readFileSync(new URL("manifest.json", VECTORS), "utf8"));
const own = manifest.filter((entry) => entry.package === "@minicode/core");
const WRITERS: Record<string, () => string | Promise<string>> = { ...CORE_VECTORS, ...TIME_VECTORS, ...AUTOMATION_STATUS_VECTORS, ...MACHINE_TIMING_VECTORS, ...SESSION_ORDER_VECTORS };

describe("core vectors", () => {
  it("has a writer for every manifest entry of this package and a manifest entry for every writer", () => {
    expect(own.map((entry) => entry.id).sort()).toEqual(Object.keys(WRITERS).sort());
  });

  for (const entry of own) {
    it(`${entry.id} is current with the real implementation`, async () => {
      const write = WRITERS[entry.id];
      if (!write) throw new Error(`no writer for vector module ${entry.id}; add it to packages/core/scripts/write-vectors.ts`);
      await expect(await write()).toMatchFileSnapshot(new URL(entry.file, VECTORS).pathname);
    });
  }
});
