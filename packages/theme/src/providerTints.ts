import tints from "./providerTints.json";

export const PROVIDER_TINTS = tints;

export function providerTint(harness: keyof typeof tints): string {
  return tints[harness].join(" ");
}
