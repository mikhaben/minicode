import { PROTOCOL_GENERATION } from "./generated.ts";

export * from "./generated.ts";

/** Which side must update, from the generations the other side speaks: this one, the other, or neither when none is older or newer. */
export function olderSide(other: readonly number[]): "this" | "other" | null {
  if (other.some(generation => generation > PROTOCOL_GENERATION)) return "this";
  if (other.some(generation => generation < PROTOCOL_GENERATION)) return "other";
  return null;
}
