import type { OrbFamily } from './family';

export type { OrbFamily };
export type V3 = [number, number, number];
export type Turn = { s: number; c: number };
export type Nib = 'soft' | 'pixel';
export type Dot = { x: number; y: number; z: number; r: number; a: number };
export type Stroke = { x1: number; y1: number; x2: number; y2: number; z: number; w: number; a: number };
export type Prims = { size: number; dots: Dot[]; strokes: Stroke[] };
type DotKind = 0 | 1 | 2;
type RawDot = { p: V3; r: number; a: number; d: number; kind: DotKind };
type RawLine = { p: V3; q: V3; a: number; w: number; d: number };
export type Pen = {
  k: number; size: number; zk: number; nib: Nib; ringScale: number; yaw: Turn; tilt: Turn;
  row: boolean; lineScale: number; dots: RawDot[]; lines: RawLine[];
};
export type Solid = { v: V3[]; e: [number, number][] };
export type Ring = { r: number; count: number; from: number; len: number };

const DEPTH: DotKind = 0, STEADY: DotKind = 1, MARK: DotKind = 2;
const TAU = Math.PI * 2;
const PHI = (1 + Math.sqrt(5)) / 2;
export const IDLE_CYCLE = 10;
export const DONE_LOOP = 2.6;
export const SWEEP_EDGE = 0.1;
export const STEADY_DEPTH = 0.5;
const PIXEL_INVISIBLE = 0.02;
const STROKE_TINT_LEVELS = 32;
export const ROW_LINE_SCALE = 2.2;
export const COMET_TRAIL_STEP = 0.4;
export const COMET_TRAIL_DOT = 0.7;
export const COMET_MOST_DOTS = 4;

export function turnOf(angle: number): Turn {
  'worklet';
  return { s: Math.sin(angle), c: Math.cos(angle) };
}
export function rx(t: Turn, p: V3): V3 {
  'worklet';
  return [p[0], p[1] * t.c - p[2] * t.s, p[1] * t.s + p[2] * t.c];
}
export function ry(t: Turn, p: V3): V3 {
  'worklet';
  return [p[0] * t.c + p[2] * t.s, p[1], -p[0] * t.s + p[2] * t.c];
}
export function rz(t: Turn, p: V3): V3 {
  'worklet';
  return [p[0] * t.c - p[1] * t.s, p[0] * t.s + p[1] * t.c, p[2]];
}
function turnThen(a: Turn, step: Turn): Turn {
  'worklet';
  return { s: a.s * step.c + a.c * step.s, c: a.c * step.c - a.s * step.s };
}
export function add(p: V3, q: V3): V3 {
  'worklet';
  return [p[0] + q[0], p[1] + q[1], p[2] + q[2]];
}
export function mul(p: V3, k: number): V3 {
  'worklet';
  return [p[0] * k, p[1] * k, p[2] * k];
}
export function mix(p: V3, q: V3, f: number): V3 {
  'worklet';
  return [p[0] + (q[0] - p[0]) * f, p[1] + (q[1] - p[1]) * f, p[2] + (q[2] - p[2]) * f];
}
export function dist(p: V3, q: V3): number {
  'worklet';
  return Math.sqrt((p[0] - q[0]) ** 2 + (p[1] - q[1]) ** 2 + (p[2] - q[2]) ** 2);
}
export function ease(x: number): number {
  'worklet';
  return x * x * (3 - 2 * x);
}
export function clamp01(x: number): number {
  'worklet';
  return Math.min(1, Math.max(0, x));
}
export function frac(x: number): number {
  'worklet';
  return x - Math.floor(x);
}
function remEuclid(x: number, m: number): number {
  'worklet';
  return ((x % m) + m) % m;
}
export function fibPoints(n: number): V3[] {
  'worklet';
  const out: V3[] = [];
  for (let i = 0; i < n; i++) {
    const y = 1 - (2 * (i + 0.5)) / n;
    const r = Math.sqrt(1 - y * y);
    const a = i * 2.399963;
    out.push([r * Math.cos(a), y, r * Math.sin(a)]);
  }
  return out;
}
export function pulse(t: number, amount: number, rate: number): number {
  'worklet';
  return 1 + amount * Math.sin(t * rate);
}
export function breath(t: number): number {
  'worklet';
  return pulse(t, 0.035, 1.5);
}
export function wrap(a: number): number {
  'worklet';
  return Math.atan2(Math.sin(a), Math.cos(a));
}
export function hover(t: number): number {
  'worklet';
  return 0.55 + 0.11 * Math.sin(t * 1.1);
}
export function turnCycle(t: number): number {
  'worklet';
  const cycle = 3.6;
  return Math.floor(t / cycle) + ease(clamp01(remEuclid(t, cycle) / 1.7));
}
export function backAndForth(x: number): { at: number; heading: number } {
  'worklet';
  const u = remEuclid(x, 2);
  const leg = u < 1 ? u : 2 - u;
  const direction = u < 1 ? 1 : -1;
  return { at: ease(leg), heading: direction * 4 * leg * (1 - leg) };
}
export function gapOf(t: number): number {
  'worklet';
  return 0.08 + 0.2 * (0.5 + 0.5 * Math.sin(t * 0.85));
}
export function gapSignal(gap: number): number {
  'worklet';
  return 1 - (gap - 0.08) / 0.2;
}
export function sway(t: number, amount: number, rate: number): number {
  'worklet';
  return Math.sin(t * rate) * amount;
}
function restPhase(t: number): number {
  'worklet';
  return t * TAU / IDLE_CYCLE;
}
export function rest(t: number): number {
  'worklet';
  return 1 + 0.035 * Math.sin(restPhase(t));
}
export function restYaw(t: number): number {
  'worklet';
  return 0.6 + 0.16 * Math.sin(restPhase(t) - 1.2);
}
export function fading(age: number, decay: number): number {
  'worklet';
  const end = Math.exp(-decay * DONE_LOOP);
  return Math.max(0, (Math.exp(-decay * age) - end) / (1 - end));
}
export function kick(age: number, decay: number, rate: number): number {
  'worklet';
  const crest = Math.atan(rate / decay) / rate;
  const height = Math.exp(-decay * crest) * Math.sin(rate * crest);
  return fading(age, decay) * Math.sin(rate * age) / height;
}
export function settle(age: number): number {
  'worklet';
  return kick(age, 3.2, 7);
}
export function fadedEnds(f: number, edge: number): number {
  'worklet';
  return clamp01(Math.min(f, 1 - f) / edge);
}

function solidOf(raw: V3[]): Solid {
  const v = raw.map(p => mul(p, 1 / dist(p, [0, 0, 0])));
  let shortest = Infinity;
  for (let i = 0; i < v.length; i++) for (let j = i + 1; j < v.length; j++) shortest = Math.min(shortest, dist(v[i]!, v[j]!));
  const e: [number, number][] = [];
  for (let i = 0; i < v.length; i++) for (let j = i + 1; j < v.length; j++) if (dist(v[i]!, v[j]!) < shortest * 1.05) e.push([i, j]);
  return { v, e };
}
export const TETRA = solidOf([[1, 1, 1], [1, -1, -1], [-1, 1, -1], [-1, -1, 1]]);
export const CUBE = solidOf([[-1, -1, -1], [-1, -1, 1], [-1, 1, 1], [-1, 1, -1], [1, 1, -1], [1, 1, 1], [1, -1, 1], [1, -1, -1]]);
export const OCTA = solidOf([[0, 1, 0], [1, 0, 0], [0, 0, 1], [-1, 0, 0], [0, 0, -1], [0, -1, 0]]);
export const ICOSA = solidOf([
  [0, 1, PHI], [0, -1, PHI], [0, 1, -PHI], [0, -1, -PHI], [1, PHI, 0], [-1, PHI, 0],
  [1, -PHI, 0], [-1, -PHI, 0], [PHI, 0, 1], [-PHI, 0, 1], [PHI, 0, -1], [-PHI, 0, -1],
]);

function opticsReach(family: OrbFamily): number {
  'worklet';
  return family === 'dots' ? 1 : family === 'rings' ? 1.15 : 1.06;
}
function weightAt(family: OrbFamily, size: number): number {
  'worklet';
  if (family === 'dots') return 1;
  const stops: [number, number][] = [[20, 1], [40, 1.35], [64, 1.75]];
  if (size <= stops[0]![0]) return stops[0]![1];
  for (let i = 0; i + 1 < stops.length; i++) {
    const [s0, w0] = stops[i]!, [s1, w1] = stops[i + 1]!;
    if (size <= s1) return w0 + (w1 - w0) * (size - s0) / (s1 - s0);
  }
  return stops[stops.length - 1]![1];
}
function kAt(size: number): number {
  'worklet';
  return Math.min(1, Math.max(0.3, size / 56));
}
export function penScale(family: OrbFamily, size: number): { k: number; radius: number; unit: number } {
  'worklet';
  const weight = weightAt(family, size);
  return { k: kAt(size), radius: size / 2 * 0.82 * opticsReach(family), unit: 0.9 * Math.pow(size / 20, 0.6) * weight };
}
function pixelK(size: number): number {
  'worklet';
  if (size <= 16) return 0.2;
  if (size <= 24) return 0.33;
  return Math.min(1, Math.max(0.3, size / 62));
}
function pixelRingScale(size: number): number {
  'worklet';
  return size <= 16 ? 0.4 : size <= 24 ? 0.5 : size <= 40 ? 0.8 : 1;
}
function pixelDotDiameter(size: number): number {
  'worklet';
  return size <= 16 ? 1.75 : size <= 24 ? 2.1 : size <= 40 ? 3 : size / 12;
}
function pixelStrokeWidth(size: number): number {
  'worklet';
  return size <= 24 ? 1 : size <= 40 ? 1.5 : size / 24;
}
export function snap(x: number): number {
  'worklet';
  const whole = Math.floor(x);
  return whole + ease(clamp01((x - whole - 0.4) * 5));
}

export function resetPen(pen: Pen, nib: Nib, size: number, row: boolean) {
  'worklet';
  pen.nib = nib;
  pen.size = size;
  pen.row = row;
  pen.lineScale = 1;
  pen.k = nib === 'soft' ? kAt(size) : pixelK(size);
  pen.ringScale = nib === 'soft' ? (size <= 24 ? 0.62 : 1) : pixelRingScale(size);
  pen.zk = 1;
  pen.yaw = { s: 0, c: 1 };
  pen.tilt = { s: 0, c: 1 };
  pen.dots = [];
  pen.lines = [];
}
export function newPen(nib: Nib, size: number, row: boolean): Pen {
  'worklet';
  const pen: Pen = { k: 0, size: 0, zk: 1, nib, ringScale: 1, yaw: { s: 0, c: 1 }, tilt: { s: 0, c: 1 }, row, lineScale: 1, dots: [], lines: [] };
  resetPen(pen, nib, size, row);
  return pen;
}
export function count(pen: Pen, base: number, min: number): number {
  'worklet';
  return Math.max(min, Math.round(base * pen.k));
}
export function cam(pen: Pen, yaw: number, tilt: number) {
  'worklet';
  pen.yaw = turnOf(yaw);
  pen.tilt = turnOf(tilt);
}
function project(pen: Pen, p: V3): V3 {
  'worklet';
  return rx(pen.tilt, ry(pen.yaw, p));
}
function depth(pen: Pen, z: number): number {
  'worklet';
  return clamp01(0.5 + z * pen.zk * 0.5);
}
function pushDot(pen: Pen, p: V3, r: number, a: number, kind: DotKind) {
  'worklet';
  const q = project(pen, p);
  pen.dots.push({ p: q, r, a, d: depth(pen, q[2]), kind });
}
export function dot(pen: Pen, p: V3, r: number, a: number) {
  'worklet';
  pushDot(pen, p, r, a, DEPTH);
}
export function steadyDot(pen: Pen, p: V3, r: number, a: number) {
  'worklet';
  pushDot(pen, p, r, a, STEADY);
}
export function mark(pen: Pen, p: V3, r: number, a: number) {
  'worklet';
  pushDot(pen, p, r, a, MARK);
}
function pushLine(pen: Pen, p: V3, q: V3, a: number, w: number) {
  'worklet';
  pen.lines.push({ p, q, a, w: w * pen.lineScale, d: depth(pen, (p[2] + q[2]) / 2) });
}
export function line(pen: Pen, p: V3, q: V3, a: number, w: number) {
  'worklet';
  pushLine(pen, project(pen, p), project(pen, q), a, w);
}
function ringSteps(pen: Pen, n: number): number {
  'worklet';
  return Math.max(8, Math.round(n * pen.ringScale));
}
function ringPoint(r: number, at: Turn): V3 {
  'worklet';
  return [at.c * r, 0, at.s * r];
}
export function fullRing(r: number, n: number): Ring {
  'worklet';
  return { r, count: n, from: 0, len: TAU };
}
export function arcRing(r: number, n: number, from: number, len: number): Ring {
  'worklet';
  return { r, count: n, from, len };
}
export function ringLine(pen: Pen, ring: Ring, transform: (p: V3) => V3, a: number, alphaOf: (f: number) => number) {
  'worklet';
  const n = ringSteps(pen, ring.count);
  const step = turnOf(ring.len / n);
  let at = turnOf(ring.from);
  let previous = transform(ringPoint(ring.r, at));
  for (let i = 1; i <= n; i++) {
    at = turnThen(at, step);
    const next = transform(ringPoint(ring.r, at));
    line(pen, previous, next, a * alphaOf((i - 1) / n), 1);
    previous = next;
  }
}
export function ringDots(pen: Pen, ring: Ring, a: number, r: number) {
  'worklet';
  const n = ringSteps(pen, ring.count);
  const step = turnOf(ring.len / n);
  let at = turnOf(ring.from);
  for (let i = 0; i <= n; i++) {
    if (i > 0) at = turnThen(at, step);
    dot(pen, ringPoint(ring.r, at), r, a);
  }
}
export function solid(pen: Pen, s: Solid, transform: (p: V3) => V3, a: number, vr: number): V3[] {
  'worklet';
  const placed: V3[] = [];
  const projected: V3[] = [];
  for (const p of s.v) {
    const at = transform(p);
    placed.push(at);
    projected.push(project(pen, at));
  }
  for (const [i, j] of s.e) pushLine(pen, projected[i]!, projected[j]!, a * 0.6, 0.85);
  for (const p of projected) pen.dots.push({ p, r: vr, a, d: depth(pen, p[2]), kind: DEPTH });
  return placed;
}
export function edges(pen: Pen, v: V3[], e: [number, number][], a: number) {
  'worklet';
  for (const [i, j] of e) line(pen, v[i]!, v[j]!, a * 0.6, 0.85);
}
export function extent(pen: Pen): number {
  'worklet';
  let most = 0;
  for (const d of pen.dots) most = Math.max(most, Math.hypot(d.p[0], d.p[1]));
  for (const l of pen.lines) most = Math.max(most, Math.hypot(l.p[0], l.p[1]), Math.hypot(l.q[0], l.q[1]));
  return most;
}

export function resolve(pen: Pen, family: OrbFamily, radius: number, inkAlpha: number): Prims {
  'worklet';
  const out: Prims = { size: pen.size, dots: [], strokes: [] };
  const c = pen.size / 2;
  if (pen.nib === 'soft') {
    const unit = penScale(family, pen.size).unit;
    for (const l of pen.lines) {
      out.strokes.push({
        x1: c + l.p[0] * radius, y1: c - l.p[1] * radius, x2: c + l.q[0] * radius, y2: c - l.q[1] * radius, z: (l.p[2] + l.q[2]) / 2,
        w: Math.max(0.8, unit * 0.62 * l.w * (0.75 + 0.45 * l.d)), a: clamp01(l.a * (0.3 + 0.7 * l.d)) * inkAlpha,
      });
    }
    for (const d of pen.dots) {
      const sizeDepth = d.kind === STEADY ? STEADY_DEPTH : d.d;
      out.dots.push({
        x: c + d.p[0] * radius, y: c - d.p[1] * radius, z: d.p[2],
        r: Math.max(0.45, unit * (0.5 + 0.8 * sizeDepth) * d.r), a: clamp01(d.a * (0.32 + 0.68 * d.d)) * inkAlpha,
      });
    }
    return out;
  }
  const size = pen.size;
  const diameter = pixelDotDiameter(size), width = pixelStrokeWidth(size);
  const widest = size * 0.3;
  const unseen = PIXEL_INVISIBLE / inkAlpha;
  for (const l of pen.lines) {
    const vis = clamp01(l.a / 0.25);
    if (vis < unseen) continue;
    const f = Math.round((0.4 + 0.6 * l.d) * (0.45 + 0.55 * clamp01(l.a)) * STROKE_TINT_LEVELS) / STROKE_TINT_LEVELS;
    out.strokes.push({
      x1: c + l.p[0] * radius, y1: c - l.p[1] * radius, x2: c + l.q[0] * radius, y2: c - l.q[1] * radius, z: (l.p[2] + l.q[2]) / 2,
      w: snap(Math.max(1, width * l.w * (0.75 + 0.5 * l.d))), a: vis * f * inkAlpha,
    });
  }
  for (const d of pen.dots) {
    const vis = clamp01(d.a / 0.25);
    if (vis < unseen) continue;
    const near = d.kind === MARK ? 0.6 + 0.4 * d.d : 0.36 + 0.64 * d.d;
    const sizeDepth = d.kind === STEADY ? STEADY_DEPTH : d.d;
    const across = Math.min(widest, Math.max(1, snap(diameter * d.r * (0.55 + 0.6 * sizeDepth))));
    out.dots.push({ x: c + d.p[0] * radius, y: c - d.p[1] * radius, z: d.p[2], r: across / 2, a: vis * near * (0.45 + 0.55 * clamp01(d.a)) * inkAlpha });
  }
  return out;
}

export function comet(pen: Pen, at: (back: number) => V3, steps: number, r0: number) {
  'worklet';
  const n = Math.min(steps, COMET_MOST_DOTS);
  steadyDot(pen, at(0), r0, 1);
  for (let j = 1; j < n; j++) steadyDot(pen, at(j * COMET_TRAIL_STEP), COMET_TRAIL_DOT, 0.8 * (1 - j / n));
}
export function grains(pen: Pen, t: number) {
  'worklet';
  for (let j = 0; j < 3; j++) {
    const f = frac(t * 0.22 + j / 3);
    mark(pen, [0, -f * 0.75, 0], 1.05, Math.sin(Math.PI * f));
  }
}
export function fibWeb(pen: Pen, t: number, n: number, lineA: number, signals: boolean) {
  'worklet';
  cam(pen, t * 0.45, 0.35);
  const v = fibPoints(n);
  const reach = 2.75 / Math.sqrt(n);
  let e = 0;
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) {
      if (dist(v[i]!, v[j]!) > reach) continue;
      line(pen, v[i]!, v[j]!, lineA, 0.8);
      const signal = e % 3 === 0;
      e += 1;
      if (signals && signal) mark(pen, mix(v[i]!, v[j]!, frac(t * 0.8 + e * 0.37)), 0.8, 1);
    }
    dot(pen, v[i]!, 1.1, 0.55 + 0.45 * Math.sin(t * 3 + i * 1.7) ** 2);
  }
}
export function orbitRing(t: number, back: number, speed: number, lag: number, r: number): V3 {
  'worklet';
  const a = t * speed - back * lag;
  return [Math.cos(a) * r, 0, Math.sin(a) * r];
}
