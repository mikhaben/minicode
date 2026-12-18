import { clamp01, DONE_LOOP, frac, IDLE_CYCLE, type Dot, type Prims } from './pen';
import type { OrbState } from './orbModel';

export const FEED_GRID_FROM = 24;
const ROW_GRID = 5, FEED_GRID = 7;
const PAD = 0.04, ROW_DOT = 0.4, FEED_DOT = 0.37, ROW_OFF = 0.1, FEED_OFF = 0.12, LIT_FLOOR = 0.16, HOT_SPAN = 0.2, UNLIT = 0.03;

type Grid = { n: number; v: number[] };

export function matrixGrid(slot: number): number {
  'worklet';
  return slot < FEED_GRID_FROM ? ROW_GRID : FEED_GRID;
}

function put(g: Grid, x: number, y: number, v: number) {
  'worklet';
  const cx = Math.round(x), cy = Math.round(y);
  if (cx < 0 || cy < 0 || cx >= g.n || cy >= g.n) return;
  const i = cy * g.n + cx;
  if (v > g.v[i]!) g.v[i] = v;
}
function rows(g: Grid, art: readonly string[], v: number) {
  'worklet';
  for (let y = 0; y < art.length; y++) for (let x = 0; x < art[y]!.length; x++) if (art[y]![x] === '#') put(g, x, y, v);
}
function perimeter(n: number): [number, number][] {
  'worklet';
  const out: [number, number][] = [];
  for (let x = 0; x < n; x++) out.push([x, 0]);
  for (let y = 1; y < n; y++) out.push([n - 1, y]);
  for (let x = n - 2; x >= 0; x--) out.push([x, n - 1]);
  for (let y = n - 2; y > 0; y--) out.push([0, y]);
  return out;
}
function lines(n: number): number[] {
  'worklet';
  return n === ROW_GRID ? [0, 2, 4] : [1, 3, 5];
}
function hash(i: number): number {
  'worklet';
  return frac(Math.sin(i * 127.1 + 311.7) * 43758.5453);
}
function smooth(x: number): number {
  'worklet';
  return x * x * (3 - 2 * x);
}
function bump(x: number, w: number): number {
  'worklet';
  return Math.exp(-((x / w) ** 2));
}
function breath(t: number): number {
  'worklet';
  return 0.9 + 0.1 * Math.sin(t * 1.6);
}

function sparkle(g: Grid, t: number) {
  'worklet';
  for (let i = 0; i < g.n * g.n; i++) g.v[i] = Math.max(0, Math.sin(t * (1.5 + hash(i + 40) * 2.4) + hash(i) * Math.PI * 2)) ** 7 * 1.2;
}
function lineLength(n: number, k: number): number {
  'worklet';
  return k === 2 ? n - 2 : n;
}
function reading(g: Grid, t: number) {
  'worklet';
  const on = lines(g.n);
  let total = 0;
  for (let k = 0; k < on.length; k++) total += lineLength(g.n, k);
  const head = Math.floor(frac(t / 2.6) * (total + 3));
  let at = 0;
  for (let k = 0; k < on.length; k++) for (let x = 0; x < lineLength(g.n, k); x++, at++) put(g, x, on[k]!, at === head ? 1.2 : at < head ? 0.55 : 0.2);
}
function exploring(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2;
  for (let k = 0; k < 5; k++) {
    const at = t - k * 0.09;
    put(g, c + c * 0.9 * Math.sin(at * 1.7), c + c * 0.9 * Math.sin(at * 1.13 + 1.3), k === 0 ? 1.2 : 0.75 - k * 0.14);
  }
}
function editing(g: Grid, t: number) {
  'worklet';
  const on = lines(g.n), which = Math.floor(t / 2.4) % on.length, at = frac(t / 2.4), eraser = at / 0.4 * g.n;
  for (let k = 0; k < on.length; k++) for (let x = 0; x < lineLength(g.n, k); x++) {
    const y = on[k]!;
    if (k !== which) { put(g, x, y, 0.22); continue; }
    const gone = at < 0.4 ? x < eraser : at < 0.5 || x >= (at - 0.5) / 0.35 * g.n;
    put(g, x, y, gone ? 0 : at >= 0.5 ? 0.22 + 0.95 * clamp01(1 - (at - 0.85) / 0.15) : 0.22);
    if (at < 0.4 && Math.abs(x - eraser) < 0.6) put(g, x, y, 1.2);
  }
}
function terminal(g: Grid, t: number) {
  'worklet';
  const step = Math.floor(t / 0.32);
  for (let y = 0; y < g.n - 1; y++) {
    const len = 1 + Math.floor(hash((step + y) * 3.7) * (g.n - 2));
    for (let x = 0; x < len; x++) put(g, x, y, y === g.n - 2 ? 0.75 : 0.22 + 0.3 * (y / (g.n - 2)));
  }
  put(g, 0, g.n - 1, 0.95);
  if (Math.sin(t * 7) > 0) put(g, 2, g.n - 1, 1.15);
}
function globe(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, rx = Math.max(0.2, c * Math.abs(Math.cos(t * 1.4)));
  for (let y = 0; y < g.n; y++) for (let x = 0; x < g.n; x++) if (Math.abs(Math.hypot(x - c, y - c) - c) < 0.55) put(g, x, y, 0.4);
  for (let x = 0; x < g.n; x++) if (Math.abs(x - c) < c) put(g, x, c, 0.35);
  for (let y = 0; y < g.n; y++) {
    const w = rx * Math.sqrt(Math.max(0, 1 - ((y - c) / c) ** 2));
    put(g, c + w, y, 0.95); put(g, c - w, y, 0.95);
  }
}
function spokes(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2;
  for (let k = 0; k < 4; k++) {
    const a = t * 2.2 + k * Math.PI / 2;
    for (let r = 1; r <= c; r++) put(g, c + Math.cos(a) * r, c + Math.sin(a) * r, r === Math.ceil(c) ? 1.1 : 0.75);
  }
  put(g, c, c, 0.6);
}
function agents(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, r = c * 0.95;
  for (let j = 0; j < 2; j++) for (let k = 0; k < 4; k++) {
    const a = t * 2 + j * Math.PI - k * 0.32;
    put(g, c + r * Math.cos(a), c + r * Math.sin(a), k === 0 ? 1.2 : 0.7 - k * 0.17);
  }
  put(g, c, c, 0.5);
}
function snake(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, ring = perimeter(g.n), head = Math.floor(frac(t / 2.4) * ring.length);
  for (let k = 0; k < 4; k++) { const [x, y] = ring[(head - k + ring.length) % ring.length]!; put(g, x, y, k === 0 ? 1.15 : 0.75 - k * 0.18); }
  put(g, c, c, 0.4);
}
function backgroundCommand(g: Grid, t: number) {
  'worklet';
  snake(g, t);
  const c = (g.n - 1) / 2;
  put(g, c - 1, c, 0.7);
  put(g, c + 1, c, Math.sin(t * 5) > 0 ? 1.1 : 0.2);
}
function squeeze(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, f = frac(t / 1.8), w = (g.n - 1) * (1 - 0.85 * f * f) / 2;
  for (let y = 1; y < g.n - 1; y++) for (let x = 0; x < g.n; x++) { const d = Math.abs(x - c); if (d <= w + 0.01) put(g, x, y, w - d < 0.6 ? 0.95 : 0.4); }
  if (f > 0.8) for (let y = 1; y < g.n - 1; y++) put(g, c, y, 1.15);
}
function rise(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, y = g.n - 2 - frac(t / 0.95) * (g.n - 1);
  for (const x of [c - 1, c, c + 1]) put(g, x, g.n - 1, 0.55);
  put(g, c, y, 1.2); put(g, c, y + 1, 0.6); put(g, c, y + 2, 0.3);
}
const DIAMOND_STEPS: readonly [number, number][] = [[0, 0.22], [1, 0.46], [2, 0.98], [3, 1.22]];
function diamond(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, at = frac(t / 1.5) * 1.5;
  const step = DIAMOND_STEPS.findIndex(([, end]) => at < end);
  const ring = step < 0 ? -1 : DIAMOND_STEPS[step]![0], trail = step > 0 ? DIAMOND_STEPS[step - 1]![0] : -1;
  const fade = ring === 3 ? 0.55 : 1;
  for (let y = 0; y < g.n; y++) for (let x = 0; x < g.n; x++) {
    const dx = Math.abs(x - c), dy = Math.abs(y - c), m = Math.round(dx + dy), tip = dx === 0 || dy === 0;
    if (m === ring) put(g, x, y, (m === 0 ? 1.2 : tip ? 1.22 : 0.85) * fade);
    else if (m === trail) put(g, x, y, 0.28 * fade);
  }
  put(g, c, c, ring === 0 ? 1.2 : 0.22);
}
const QUESTION_ROW: readonly [number, number][] = [[0, 1], [1, 0], [2, 0], [3, 0], [4, 1], [3, 2], [2, 2]];
const QUESTION_FEED: readonly [number, number][] = [[1, 1], [2, 0], [3, 0], [4, 0], [5, 1], [5, 2], [4, 3], [3, 4]];
function drawnQuestion(g: Grid, t: number) {
  'worklet';
  const at = frac(t / 3.4) * 3.4, row = g.n === ROW_GRID;
  const curve = row ? QUESTION_ROW : QUESTION_FEED, dot = row ? [2, 4] : [3, 6];
  const fade = at > 3 ? 1 - (at - 3) / 0.4 : 1, drawn = Math.min(curve.length, at / 0.8 * curve.length);
  curve.forEach(([x, y], i) => { if (i < drawn) put(g, x, y, (i === Math.ceil(drawn) - 1 && drawn < curve.length ? 1.2 : 0.85) * fade); });
  if (at > 0.85) {
    const f = Math.min(1, (at - 0.85) / 0.5), fall = f < 0.6 ? (f / 0.6) ** 2 : 1 - 0.35 * Math.sin((f - 0.6) / 0.4 * Math.PI);
    put(g, dot[0]!, dot[1]! * fall, (f < 1 ? 1.2 : 0.95 + 0.2 * Math.sin(at * 6)) * fade);
  }
}
function tank(g: Grid, t: number) {
  'worklet';
  const at = frac(t / 4) * 4, level = at < 1.3 ? smooth(at / 1.3) : at < 3.4 ? 1 : 1 - smooth((at - 3.4) / 0.6);
  const height = level * (g.n - 1), hit = bump(at - 1.32, 0.12);
  for (let x = 0; x < g.n; x++) {
    put(g, x, 0, 0.45 + 0.75 * hit);
    const surface = g.n - height + 0.35 * Math.sin(t * 4 + x * 1.1) * (level > 0.95 ? 0.6 : 1);
    for (let y = 1; y < g.n; y++) if (y >= surface) put(g, x, y, y < surface + 1 ? 0.8 : 0.35);
  }
}
function arc(g: Grid, t: number) {
  'worklet';
  const ring = perimeter(g.n), len = ring.length, head = Math.floor(frac(t / 1.2) * len), span = Math.round(len * 0.7);
  for (let k = 0; k < span; k++) { const [x, y] = ring[(head - k + len) % len]!; put(g, x, y, k === 0 ? 1.15 : 0.25 + 0.6 * (1 - k / span)); }
}
function ripple(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2, r = frac(t / 1.6) * c * 1.6;
  for (let y = 0; y < g.n; y++) for (let x = 0; x < g.n; x++) put(g, x, y, Math.max(0, 1 - Math.abs(Math.hypot(x - c, y - c) - r) * 1.2) * 0.8);
  put(g, c, c, 0.5);
}
const CROSS_ROW = ['#...#', '.#.#.', '..#..', '.#.#.', '#...#'];
const CROSS_FEED = ['.......', '.#...#.', '..#.#..', '...#...', '..#.#..', '.#...#.', '.......'];
function cross(g: Grid, t: number, age: number) {
  'worklet';
  rows(g, g.n === ROW_GRID ? CROSS_ROW : CROSS_FEED, 0.9 * breath(t));
  if (age < 0.5 && Math.sin(age * 40) < 0) for (let i = 0; i < g.v.length; i++) g.v[i] = g.v[i]! * 0.3;
  if (frac(t / 2.8) > 0.04) return;
  const held = g.v.slice();
  for (let y = 0; y < g.n; y++) for (let x = 0; x < g.n; x++) {
    const from = x + (y % 2 ? 1 : -1);
    g.v[y * g.n + x] = from >= 0 && from < g.n ? held[y * g.n + from]! * 1.25 : 0;
  }
}
const CHECK_SWEEP = 0.6;
const CHECK_ROW: readonly [number, number][] = [[0, 3], [1, 4], [2, 3], [3, 2], [4, 1]];
const CHECK_FEED: readonly [number, number][] = [[0, 3], [1, 4], [2, 5], [3, 4], [4, 3], [5, 2], [6, 1]];
function check(g: Grid, age: number) {
  'worklet';
  const cells = g.n === ROW_GRID ? CHECK_ROW : CHECK_FEED, count = cells.length;
  const head = Math.floor(frac(age / DONE_LOOP) * DONE_LOOP / CHECK_SWEEP * count);
  cells.forEach(([x, y], i) => put(g, x, y, i === head ? 1.2 : 0.85));
}
const STOP_ROW = ['.....', '.###.', '.###.', '.###.', '.....'];
const STOP_FEED = ['.......', '.......', '..###..', '..###..', '..###..', '.......', '.......'];
const PAUSE_ROW = ['.....', '.#.#.', '.#.#.', '.#.#.', '.....'];
const PAUSE_FEED = ['.......', '..#.#..', '..#.#..', '..#.#..', '..#.#..', '..#.#..', '.......'];
const LETTERS = [
  ['####.', '#...#', '####.', '#..#.', '#...#'],
  ['#####', '#....', '####.', '#....', '#####'],
  ['.###.', '#...#', '#####', '#...#', '#...#'],
  ['.####', '#....', '.###.', '....#', '####.'],
  ['.###.', '#...#', '#...#', '#...#', '.###.'],
  ['#...#', '#..#.', '###..', '#..#.', '#...#'],
];
function wave(g: Grid, t: number) {
  'worklet';
  const c = (g.n - 1) / 2;
  for (let x = 0; x < g.n; x++) {
    put(g, x, c + c * 0.8 * Math.sin(t * 3 - x * 0.9), x === g.n - 1 ? 1.15 : 0.85);
    put(g, x, c + c * 0.8 * Math.sin((t - 0.12) * 3 - x * 0.9), 0.3);
  }
}
function letters(g: Grid, t: number) {
  'worklet';
  if (g.n === ROW_GRID) { wave(g, t); return; }
  const k = Math.floor(t / 0.7), f = frac(t / 0.7);
  const now = LETTERS[k % LETTERS.length]!, next = LETTERS[(k + 1) % LETTERS.length]!;
  for (let y = 0; y < 5; y++) for (let x = 0; x < 5; x++) {
    const swapped = f > 0.62 + 0.3 * hash(y * 5 + x), was = now[y]![x] === '#', will = next[y]![x] === '#';
    if (swapped && will) put(g, x + 1, y + 1, !was && f < 0.98 ? 1.15 : 0.8);
    else if (!swapped && was) put(g, x + 1, y + 1, 0.8);
  }
}

export function matrixHeat(dot: Dot): number {
  'worklet';
  return dot.z;
}

function pattern(g: Grid, state: OrbState, t: number, age: number) {
  'worklet';
  const row = g.n === ROW_GRID, c = (g.n - 1) / 2;
  switch (state) {
    case 'working': case 'thinking': return sparkle(g, t);
    case 'writing': return letters(g, t);
    case 'reading': return reading(g, t);
    case 'exploring': return exploring(g, t);
    case 'editing': return editing(g, t);
    case 'running': return terminal(g, t);
    case 'web': return globe(g, t);
    case 'tool': return spokes(g, t);
    case 'agents': return agents(g, t);
    case 'background': return snake(g, t);
    case 'backgroundCommand': return backgroundCommand(g, t);
    case 'compacting': return squeeze(g, t);
    case 'sending': return rise(g, t);
    case 'attention': return diamond(g, t);
    case 'question': return row ? diamond(g, t) : drawnQuestion(g, t);
    case 'limit': return tank(g, t);
    case 'retry': return arc(g, t);
    case 'reconnect': return ripple(g, t);
    case 'error': return cross(g, t, age);
    case 'done': return check(g, age);
    case 'idle': return put(g, c, c, 0.6 + 0.12 * Math.cos(t * 2 * Math.PI / IDLE_CYCLE));
    case 'stopped': return rows(g, row ? STOP_ROW : STOP_FEED, 0.7 * breath(t));
    case 'interrupted': return rows(g, row ? PAUSE_ROW : PAUSE_FEED, 0.7 * breath(t));
  }
}

export function drawMatrix(state: OrbState, slot: number, t: number, age: number, inkAlpha: number): Prims {
  'worklet';
  const n = matrixGrid(slot), row = n === ROW_GRID;
  const g: Grid = { n, v: new Array<number>(n * n).fill(0) };
  pattern(g, state, t, age);
  const pitch = slot * (1 - 2 * PAD) / n, r = pitch * (row ? ROW_DOT : FEED_DOT), off = row ? ROW_OFF : FEED_OFF;
  const dots: Dot[] = [];
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    const v = g.v[y * n + x]!;
    dots.push({
      x: slot * PAD + pitch * (x + 0.5), y: slot * PAD + pitch * (y + 0.5), z: clamp01((v - 1) / HOT_SPAN), r,
      a: (v <= UNLIT ? off : LIT_FLOOR + (1 - LIT_FLOOR) * clamp01(v)) * inkAlpha,
    });
  }
  return { size: slot, dots, strokes: [] };
}
