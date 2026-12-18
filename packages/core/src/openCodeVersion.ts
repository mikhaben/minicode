/** Minicode runs OpenCode 2 only (root D34). */
export function isSupportedOpenCode(version: string | null | undefined): boolean {
  return version?.startsWith("2.") ?? false;
}

/** "OpenCode 1.18.31 isn't supported. Update to 2.x." */
export function unsupportedOpenCodeMessage(version: string | null | undefined): string {
  return `OpenCode ${version ?? "unknown"} isn't supported. Update to 2.x.`;
}

export function parseOpenCodeVersion(output: string): string | null {
  const match = output.match(/\d+\.\d+\.\d+/);
  return match?.[0] ?? null;
}

export function compareSemver(left: string, right: string): number {
  const a = left.split(".").map((part) => Number.parseInt(part, 10) || 0);
  const b = right.split(".").map((part) => Number.parseInt(part, 10) || 0);
  for (let i = 0; i < 3; i += 1) {
    const delta = (a[i] ?? 0) - (b[i] ?? 0);
    if (delta !== 0) return delta;
  }
  return 0;
}
