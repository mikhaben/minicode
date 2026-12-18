/** FNV-1a, 32 bits, as 8 hex digits: file names and memo keys, never security. */
/** Runs `callback` when the JS thread is next idle; without `requestIdleCallback`, on the next macrotask. */
export const whenIdle: (callback: () => void) => unknown = (globalThis as { requestIdleCallback?: (callback: () => void) => number }).requestIdleCallback ?? (callback => setTimeout(callback, 0));

export function hashString(text: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index++) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, '0');
}

/** A least-recently-used map: `get` and `set` refresh an entry, `set` past `max` evicts the oldest. */
export class Lru<K, V> {
  private entries = new Map<K, V>();
  constructor(readonly max: number) {}
  get size() { return this.entries.size; }
  has(key: K) { return this.entries.has(key); }
  get(key: K): V | undefined {
    if (!this.entries.has(key)) return undefined;
    const value = this.entries.get(key)!;
    this.entries.delete(key);
    this.entries.set(key, value);
    return value;
  }
  set(key: K, value: V) {
    this.entries.delete(key);
    this.entries.set(key, value);
    while (this.entries.size > this.max) this.entries.delete(this.entries.keys().next().value!);
  }
  /** Reads without refreshing the entry. */
  peek(key: K): V | undefined { return this.entries.get(key); }
  /** Updates an entry where it stands, without refreshing it; a missing entry stays missing. */
  replace(key: K, value: V) { if (this.entries.has(key)) this.entries.set(key, value); }
  delete(key: K) { return this.entries.delete(key); }
  keys() { return this.entries.keys(); }
}

/** Runs `flush` once on the next animation frame however often `schedule` is called before it (PC-4). */
export function frameBatch(flush: () => void) {
  let frame: number | undefined;
  return {
    schedule() {
      if (frame !== undefined) return;
      frame = requestAnimationFrame(() => { frame = undefined; flush(); });
    },
    cancel() {
      if (frame !== undefined) cancelAnimationFrame(frame);
      frame = undefined;
    },
  };
}

/**
 * Runs `run` on a call at once, then at most once per `ms`: calls during the wait coalesce into one
 * run at its end, so the latest call always lands. `cancel` drops a pending run.
 */
export function throttle(run: () => void, ms: number) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let due = false;
  const wait = () => {
    timer = setTimeout(() => {
      timer = undefined;
      if (!due) return;
      due = false;
      run();
      wait();
    }, ms);
  };
  return {
    call() {
      if (timer !== undefined) { due = true; return; }
      run();
      wait();
    },
    cancel() {
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
      due = false;
    },
  };
}

/** Deep equality for JSON values, which is all the wire carries. */
export function jsonEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let index = 0; index < a.length; index++) if (!jsonEqual(a[index], b[index])) return false;
    return true;
  }
  if (Array.isArray(b)) return false;
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  const keys = Object.keys(left).filter(key => left[key] !== undefined);
  if (keys.length !== Object.keys(right).filter(key => right[key] !== undefined).length) return false;
  return keys.every(key => jsonEqual(left[key], right[key]));
}

/**
 * `derive` with its own previous result passed back as the last argument, so a derivation that
 * reuses unchanged parts (turns, reply segments) keeps their identity from call to call.
 */
export function chained<A extends unknown[], T>(derive: (...args: [...A, T | undefined]) => T): (...args: A) => T {
  let last: T | undefined;
  return (...args: A) => (last = derive(...args, last));
}
