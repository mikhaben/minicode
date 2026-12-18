import { clamp01, ease, type Dot, type Prims, type Stroke } from './pen';

const STAGGER = 0.3;
const SAME = 0, OTHER = 1, CENTRE = 2;
type Source = typeof SAME | typeof OTHER | typeof CENTRE;
type At = [number, number];
type Pair = { from: number; to: number; fromSource: Source; toSource: Source; fromShare: number; toShare: number; flip: boolean; delay: number };
export type Matches = { dots: Pair[]; strokes: Pair[] };

function dotAt(d: Dot): At {
  'worklet';
  return [d.x, d.y];
}
function strokeAt(s: Stroke): At {
  'worklet';
  return [(s.x1 + s.x2) / 2, (s.y1 + s.y2) / 2];
}
function intoSizeOf(a: Prims, b: Prims): number {
  'worklet';
  return a.size > 0 ? b.size / a.size : 1;
}
function scaled(p: At, k: number): At {
  'worklet';
  return [p[0] * k, p[1] * k];
}
function d2(p: At, q: At): number {
  'worklet';
  return (p[0] - q[0]) ** 2 + (p[1] - q[1]) ** 2;
}
function nearest(p: At, pool: At[]): number {
  'worklet';
  let best = 0, bestD = Infinity;
  pool.forEach((q, i) => { const d = d2(p, q); if (d < bestD) { bestD = d; best = i; } });
  return best;
}
function pairUp(a: At[], b: At[]): [number, number][] {
  'worklet';
  const fewer = a.length <= b.length;
  const small = fewer ? a : b, large = fewer ? b : a;
  const used = large.map(() => false);
  const out: [number, number][] = [];
  const oriented = (s: number, l: number): [number, number] => fewer ? [s, l] : [l, s];
  small.forEach((p, i) => {
    let best = 0, bestD = Infinity;
    large.forEach((q, j) => { if (!used[j]) { const d = d2(p, q); if (d < bestD) { bestD = d; best = j; } } });
    used[best] = true;
    out.push(oriented(i, best));
  });
  large.forEach((q, j) => { if (!used[j]) out.push(oriented(nearest(q, small), j)); });
  return out;
}
function matchPool(a: At[], b: At[], otherA: At[], otherB: At[], centre: number, flip: (i: number, j: number) => boolean): Pair[] {
  'worklet';
  let pairs: [number, number, Source, Source][];
  if (a.length && b.length) pairs = pairUp(a, b).map(([i, j]) => [i, j, SAME, SAME]);
  else if (b.length) pairs = b.map((p, j) => otherA.length ? [nearest(p, otherA), j, OTHER, SAME] : [0, j, CENTRE, SAME]);
  else if (a.length) pairs = a.map((p, i) => otherB.length ? [i, nearest(p, otherB), SAME, OTHER] : [i, 0, SAME, CENTRE]);
  else return [];
  const fromCounts: number[] = [], toCounts: number[] = [];
  for (const [i, j, fs, ts] of pairs) {
    if (fs === SAME) fromCounts[i] = (fromCounts[i] ?? 0) + 1;
    if (ts === SAME) toCounts[j] = (toCounts[j] ?? 0) + 1;
  }
  return pairs.map(([i, j, fs, ts]) => {
    const from = fs === SAME ? a[i]! : fs === OTHER ? otherA[i]! : [centre, centre] as At;
    const turn = (Math.atan2(from[1] - centre, from[0] - centre) + Math.PI) / (2 * Math.PI);
    return {
      from: i, to: j, fromSource: fs, toSource: ts,
      fromShare: fs === SAME ? fromCounts[i]! : 1, toShare: ts === SAME ? toCounts[j]! : 1,
      flip: fs === SAME && ts === SAME && flip(i, j), delay: STAGGER * turn,
    };
  });
}

export function matchPrims(a: Prims, b: Prims): Matches {
  'worklet';
  const centre = b.size / 2;
  const k = intoSizeOf(a, b);
  const aDots = a.dots.map(d => scaled(dotAt(d), k)), bDots = b.dots.map(dotAt);
  const aStrokes = a.strokes.map(s => scaled(strokeAt(s), k)), bStrokes = b.strokes.map(strokeAt);
  return {
    dots: matchPool(aDots, bDots, aStrokes, bStrokes, centre, () => false),
    strokes: matchPool(aStrokes, bStrokes, aDots, bDots, centre, (i, j) => {
      const p = a.strokes[i]!, q = b.strokes[j]!;
      const crossed = Math.sqrt(d2([p.x1 * k, p.y1 * k], [q.x2, q.y2])) + Math.sqrt(d2([p.x2 * k, p.y2 * k], [q.x1, q.y1]));
      const straight = Math.sqrt(d2([p.x1 * k, p.y1 * k], [q.x1, q.y1])) + Math.sqrt(d2([p.x2 * k, p.y2 * k], [q.x2, q.y2]));
      return crossed < straight;
    }),
  };
}

function share(alpha: number, n: number): number {
  'worklet';
  return n > 1 ? 1 - (1 - alpha) ** (1 / n) : alpha;
}
function takeDot(p: Prims, i: number, source: Source): Dot | undefined {
  'worklet';
  const centre = p.size / 2;
  if (source === SAME) return p.dots.length ? p.dots[i % p.dots.length] : undefined;
  if (source === OTHER) {
    if (!p.strokes.length) return undefined;
    const s = p.strokes[i % p.strokes.length]!;
    const [x, y] = strokeAt(s);
    return { x, y, z: s.z, r: s.w * 0.6, a: 0 };
  }
  return { x: centre, y: centre, z: 0, r: 0.5, a: 0 };
}
function takeStroke(p: Prims, i: number, source: Source): Stroke | undefined {
  'worklet';
  const centre = p.size / 2;
  if (source === SAME) return p.strokes.length ? p.strokes[i % p.strokes.length] : undefined;
  if (source === OTHER) {
    if (!p.dots.length) return undefined;
    const d = p.dots[i % p.dots.length]!;
    return { x1: d.x, y1: d.y, x2: d.x, y2: d.y, z: d.z, w: d.r * 1.2, a: 0 };
  }
  return { x1: centre, y1: centre, x2: centre, y2: centre, z: 0, w: 0.8, a: 0 };
}
function lerp(a: number, b: number, e: number): number {
  'worklet';
  return a + (b - a) * e;
}
function progress(f: number, pair: Pair): number {
  'worklet';
  return ease(clamp01((f - pair.delay) / (1 - STAGGER)));
}
function sharedAlpha(a: number, b: number, pair: Pair, e: number): number {
  'worklet';
  const from = share(a, pair.fromShare);
  return from + (share(b, pair.toShare) - from) * e;
}

export function lerpPrims(a: Prims, b: Prims, matches: Matches, f: number): Prims {
  'worklet';
  const k = intoSizeOf(a, b);
  const out: Prims = { size: b.size, dots: [], strokes: [] };
  for (const pair of matches.dots) {
    const raw = takeDot(a, pair.from, pair.fromSource), to = takeDot(b, pair.to, pair.toSource);
    if (!raw || !to) continue;
    const e = progress(f, pair);
    out.dots.push({
      x: lerp(raw.x * k, to.x, e), y: lerp(raw.y * k, to.y, e), z: lerp(raw.z, to.z, e), r: lerp(raw.r * k, to.r, e),
      a: sharedAlpha(raw.a, to.a, pair, e),
    });
  }
  for (const pair of matches.strokes) {
    const raw = takeStroke(a, pair.from, pair.fromSource), target = takeStroke(b, pair.to, pair.toSource);
    if (!raw || !target) continue;
    const to = pair.flip ? { ...target, x1: target.x2, y1: target.y2, x2: target.x1, y2: target.y1 } : target;
    const e = progress(f, pair);
    out.strokes.push({
      x1: lerp(raw.x1 * k, to.x1, e), y1: lerp(raw.y1 * k, to.y1, e), x2: lerp(raw.x2 * k, to.x2, e), y2: lerp(raw.y2 * k, to.y2, e),
      z: lerp(raw.z, to.z, e), w: lerp(raw.w * k, to.w, e), a: sharedAlpha(raw.a, to.a, pair, e),
    });
  }
  return out;
}
