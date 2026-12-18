import type { DefName, Defs, KnownBlock } from "@minicode/protocol";

export interface RecordedFixture { def: DefName; value: unknown; file: string }
export const recordedFixtures: RecordedFixture[] = [];
export function fixtureSource(): string {
  return new Error().stack?.split("\n").find((line) => /fixtures\//.test(line))?.trim() ?? "unknown fixture";
}
export function wire<D extends DefName>(def: D, value: D extends "Block" ? KnownBlock : Defs[D], file = fixtureSource()): Defs[D] {
  recordedFixtures.push({ def, value, file });
  return value as Defs[D];
}
