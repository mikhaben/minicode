const estimatedBytes = new WeakMap<object, number>();

/** Conservative retained-size estimate without allocating a serialized copy. */
export function estimateSessionCacheBytes(session: object): number {
  const known = estimatedBytes.get(session);
  if (known != null) return known;

  let bytes = 0;
  const seen = new WeakSet<object>();
  const pending: unknown[] = [session];
  while (pending.length > 0) {
    const value = pending.pop();
    if (typeof value === "string") {
      bytes += value.length * 2;
      continue;
    }
    if (typeof value === "number") {
      bytes += 8;
      continue;
    }
    if (typeof value === "boolean") {
      bytes += 4;
      continue;
    }
    if (!value || typeof value !== "object" || seen.has(value)) continue;
    seen.add(value);

    if (Array.isArray(value)) {
      bytes += 24 + value.length * 8;
      for (const item of value) pending.push(item);
      continue;
    }

    const values = Object.values(value);
    bytes += 32 + values.length * 8;
    for (const item of values) pending.push(item);
  }

  estimatedBytes.set(session, bytes);
  return bytes;
}
