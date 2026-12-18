import {
  add, arcRing, backAndForth, breath, cam, clamp01, dot, fadedEnds, frac, fullRing, gapOf, gapSignal, grains, hover, IDLE_CYCLE, kick, pulse, rest,
  ringLine, ROW_LINE_SCALE, rx, ry, rz, settle, sway, SWEEP_EDGE, turnCycle, turnOf, type Pen, type Ring, type Turn, type V3,
} from './pen';

const PI = Math.PI, TAU = Math.PI * 2, HALF_PI = Math.PI / 2;
const AGENTS = 2;
const SEGMENTS = 36;
const IDLE_YAW = 0.6;
const IDLE_LEAN = 0.18;

function solidLine() {
  'worklet';
  return 1;
}
function rising(f: number) {
  'worklet';
  return f;
}
function falling(f: number) {
  'worklet';
  return 1 - f;
}
function flat(p: V3): V3 {
  'worklet';
  return p;
}
function gyro(p: V3, i: number, quarter: Turn): V3 {
  'worklet';
  return i === 0 ? p : i === 1 ? rx(quarter, p) : ry(quarter, rx(quarter, p));
}
function atLevel(p: V3, y: number): V3 {
  'worklet';
  return [p[0], y, p[2]];
}

export function ringsWorking(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const quarter = turnOf(HALF_PI);
  const drift = turnOf(t * 0.2), lean = turnOf(0.45);
  const outer = turnOf(t * 0.55), middle = turnOf(1.1 - t * 0.8), inner = turnOf(2.3 + t * 1.15);
  const mount = (p: V3) => ry(drift, rz(lean, ry(outer, p)));
  const ring = fullRing(0.82, SEGMENTS);
  ringLine(pen, ring, p => mount(rx(quarter, p)), 1, solidLine);
  ringLine(pen, ring, p => mount(rx(middle, p)), 1, solidLine);
  ringLine(pen, ring, p => mount(rx(middle, rz(inner, rz(quarter, p)))), 1, solidLine);
}
export function ringsBackground(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 1.15);
  const a = t * 1.4;
  ringLine(pen, fullRing(0.88, SEGMENTS), flat, 0.75, solidLine);
  const moon = turnOf(1.1 + t * 0.4);
  ringLine(pen, fullRing(0.32, 20), p => rx(moon, p), 0.85, solidLine);
  ringLine(pen, arcRing(0.88, 12, a - 1.1, 1.1), flat, 1, rising);
  dot(pen, [Math.cos(a) * 0.88, 0, Math.sin(a) * 0.88], 2.2, 1);
}
export function ringsSending(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.5);
  if (pen.row) {
    pen.lineScale = ROW_LINE_SCALE;
    for (let j = 0; j < 3; j++) {
      const f = frac(t * 0.6 + j / 3);
      const y = f * 1.2 - 0.6;
      ringLine(pen, fullRing((1 - f) * 0.6 + 0.25, 28), p => atLevel(p, y), fadedEnds(f, 0.3), solidLine);
    }
    return;
  }
  for (let j = 0; j < 3; j++) {
    const f = frac(t * 0.6 + j / 3);
    const y = f * 1.6 - 0.8;
    ringLine(pen, fullRing((1 - f) * 0.62 + 0.05, 28), p => atLevel(p, y), Math.sin(PI * f), solidLine);
  }
}
export function ringsBackgroundCommand(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 1.2);
  ringLine(pen, fullRing(0.86, SEGMENTS), flat, 0.7, solidLine);
  const c: V3 = [Math.cos(t * 0.8) * 0.86, 0, Math.sin(t * 0.8) * 0.86];
  const lean = turnOf(1.1);
  ringLine(pen, fullRing(0.17, 14), p => add(c, rx(lean, p)), 1, solidLine);
  dot(pen, [0, 0, 0], 1.4, 0.9);
}
export function ringsAttention(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.25);
  const r = 0.82 * breath(t);
  const quarter = turnOf(HALF_PI);
  const drift = turnOf(t * 0.25), lean = turnOf(0.4);
  for (const a of [0, HALF_PI]) {
    const spin = turnOf(t * 0.3 + a);
    ringLine(pen, fullRing(r, SEGMENTS), p => ry(drift, rz(lean, ry(spin, rx(quarter, p)))), 1, solidLine);
  }
  dot(pen, [0, 0, 0], 2.2 + 0.3 * Math.sin(t * 1.5), 1);
}
export function ringsError(pen: Pen, t: number) {
  'worklet';
  cam(pen, sway(t, 0.25, 0.35), 0.3);
  if (pen.row) pen.lineScale = ROW_LINE_SCALE;
  const lean = turnOf(1.2);
  ringLine(pen, arcRing(0.8, SEGMENTS, 0.5, TAU * 0.78), p => rx(lean, p), 1, solidLine);
  const shardRoll = turnOf(0.5);
  const lift: V3 = [0.2, 0.25 + 0.04 * Math.sin(t * 0.6), 0];
  ringLine(pen, arcRing(0.8, 8, 0.5 + TAU * 0.82, 0.7), p => add(rx(lean, rz(shardRoll, p)), lift), 0.8, solidLine);
  const tilt = turnOf(0.35 + 0.1 * Math.sin(t * 0.7));
  ringLine(pen, fullRing(0.45, 24), p => add(rz(shardRoll, rx(tilt, p)), [-0.12, -0.3, 0]), 0.7, solidLine);
}
export function ringsDone(pen: Pen, t: number, age: number) {
  'worklet';
  cam(pen, t * 0.12, 0.35);
  const first = turnOf(1.1 * kick(age, 2.6, 6)), second = turnOf(1.1 * kick(age, 2.6, 7.4)), third = turnOf(1.1 * kick(age, 2.6, 8.8));
  const ring = fullRing(0.82 * (1 + 0.05 * settle(age)), SEGMENTS);
  const quarter = turnOf(HALF_PI);
  ringLine(pen, ring, p => rx(first, p), 1, solidLine);
  ringLine(pen, ring, p => rx(quarter, rz(second, p)), 1, solidLine);
  ringLine(pen, ring, p => ry(quarter, rx(quarter, rx(third, p))), 1, solidLine);
}
export function ringsIdle(pen: Pen, t: number) {
  'worklet';
  cam(pen, IDLE_YAW, 0.35);
  const quarter = turnOf(HALF_PI);
  const r = 0.82 * rest(t);
  const lean = turnOf(IDLE_LEAN);
  const circuit = t * TAU / IDLE_CYCLE;
  const ways = [1, -1, 1];
  for (let i = 0; i < 3; i++) {
    const heading = ways[i]! * circuit + i * TAU / 3;
    const out = turnOf(heading), back = turnOf(-heading);
    ringLine(pen, fullRing(r, SEGMENTS), p => gyro(ry(out, rx(lean, ry(back, p))), i, quarter), 0.85, solidLine);
  }
}
export function ringsReading(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.3, 0.5);
  const f = frac(t * 0.5);
  const s = 0.75 - f * 1.5;
  for (const [y, r] of [[0.56, 0.6], [0, 0.84], [-0.56, 0.6]] as const) {
    const b = fadedEnds(f, SWEEP_EDGE) * Math.exp(-((y - s) ** 2) / 0.07);
    ringLine(pen, fullRing(r, SEGMENTS), p => atLevel(p, y), 0.3 + 0.7 * b, solidLine);
  }
}
export function ringsExploring(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.42);
  ringLine(pen, fullRing(0.82, SEGMENTS), flat, 0.38, solidLine);
  const quarter = turnOf(HALF_PI), spin = turnOf(t * 1.8);
  ringLine(pen, fullRing(0.82, SEGMENTS), p => ry(spin, rx(quarter, p)), 1, solidLine);
  dot(pen, ry(spin, [0.82, 0, 0]), 1.5, 1);
}
export function ringsEditing(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.4, 0.55);
  const len = TAU * backAndForth(t * 0.4).at;
  ringLine(pen, fullRing(0.8, SEGMENTS), flat, 0.2, solidLine);
  ringLine(pen, arcRing(0.8, SEGMENTS, 0, Math.max(0.01, len)), flat, 1, solidLine);
  dot(pen, [Math.cos(len) * 0.8, 0, Math.sin(len) * 0.8], 1.9, 1);
}
export function ringsRunning(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.3, 0.6);
  ringLine(pen, arcRing(0.84, SEGMENTS, t * 3.2, 2.3), flat, 1, rising);
  const lean = turnOf(0.9);
  ringLine(pen, arcRing(0.46, 24, -t * 2.3, 2), p => rx(lean, p), 0.85, falling);
}
export function ringsWeb(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.35);
  const drift = turnOf(t * 0.25), lean = turnOf(0.3);
  const globe = (p: V3) => ry(drift, rz(lean, p));
  ringLine(pen, fullRing(0.84, SEGMENTS), globe, 0.5, solidLine);
  for (const y of [0.5, -0.5]) ringLine(pen, fullRing(0.68, SEGMENTS), p => globe(atLevel(p, y)), 0.32, solidLine);
  const quarter = turnOf(HALF_PI);
  for (let i = 0; i < 3; i++) {
    const spin = turnOf(i * PI / 3 + t * 0.5);
    ringLine(pen, fullRing(0.84, SEGMENTS), p => globe(ry(spin, rx(quarter, p))), 0.75, solidLine);
  }
}
export function ringsTool(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.5, 0.95);
  ringLine(pen, arcRing(0.84, 64, t * 0.9, TAU), flat, 1, f => frac(f * 8) < 0.62 ? 1 : 0);
  ringLine(pen, arcRing(0.46, 48, -t * 1.6, TAU), flat, 0.9, f => frac(f * 5) < 0.62 ? 1 : 0);
  dot(pen, [0, 0, 0], 1.3, 1);
}
export function ringsAgents(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.5);
  ringLine(pen, fullRing(0.56, SEGMENTS), flat, 0.18, solidLine);
  for (let a = 0; a < AGENTS; a++) {
    const ph = t * 0.9 + a * TAU / AGENTS;
    const c: V3 = [Math.cos(ph) * 0.56, 0, Math.sin(ph) * 0.56];
    const roll = turnOf(t * 2 + a);
    ringLine(pen, fullRing(0.3, 20), p => add(c, rx(roll, p)), 1, solidLine);
  }
}
export function ringsCompacting(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.85);
  for (let j = 0; j < 3; j++) {
    const f = frac(t * 0.5 + j / 3);
    const r = 0.9 * (1 - f);
    ringLine(pen, fullRing(Math.max(0.02, r), SEGMENTS), flat, clamp01(r / 0.6) * fadedEnds(f, SWEEP_EDGE), solidLine);
  }
  dot(pen, [0, 0, 0], 1.3, 1);
}
export function ringsQuestion(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.5 + 0.08 * Math.sin(t * 0.6));
  for (const [y, r, a] of [[-0.62, 0.3, 0.6], [-0.3, 0.62, 0.8], [0.05, 0.8, 1]] as const) ringLine(pen, fullRing(r, SEGMENTS), p => atLevel(p, y), a, solidLine);
  dot(pen, [0, hover(t), 0], 2.2, 1);
}
export function ringsLimit(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.42 + 0.06 * Math.sin(t * 0.5));
  for (const [y, r, a] of [[0.8, 0.6, 0.5], [0.42, 0.32, 0.5], [-0.42, 0.32, 0.95], [-0.8, 0.6, 0.95]] as const) ringLine(pen, fullRing(r, SEGMENTS), p => atLevel(p, y), a, solidLine);
  dot(pen, [0, 0, 0], 0.9, 1);
  grains(pen, t);
}
export function ringsRetry(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.4, 0.3);
  const q = turnCycle(t) * PI;
  const roll = turnOf(q), quarter = turnOf(HALF_PI), back = turnOf(-q);
  ringLine(pen, fullRing(0.82, SEGMENTS), p => rx(roll, p), 1, solidLine);
  ringLine(pen, fullRing(0.46, 28), p => rz(back, rx(quarter, p)), 0.7, solidLine);
  dot(pen, rx(roll, [0, 0, 0.82]), 1.8, 1);
}
export function ringsReconnect(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const g = gapOf(t);
  const quarter = turnOf(HALF_PI);
  for (const s of [-1, 1]) {
    const face = turnOf(s * 0.7);
    ringLine(pen, fullRing(0.5, 28), p => add(ry(face, rx(quarter, p)), [s * (0.3 + g), 0, 0]), 0.9, solidLine);
  }
  dot(pen, [0, 0, 0.6], 1.3, gapSignal(g));
}
export function ringsStopped(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.45 + 0.03 * Math.sin(t * 0.5));
  const r = 0.62 * pulse(t, 0.02, 0.8);
  for (const y of [-0.5, 0, 0.5]) ringLine(pen, fullRing(r, SEGMENTS), p => atLevel(p, y), 0.95, solidLine);
}
function ends(ring: Ring): V3[] {
  'worklet';
  return [ring.from, ring.from + ring.len].map((a): V3 => [Math.cos(a) * ring.r, 0, Math.sin(a) * ring.r]);
}
export function ringsInterrupted(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.3 + sway(t, 0.25, 0.35), 0.3);
  const lean = turnOf(0.5), twist = turnOf(1.3);
  const first = arcRing(0.82, 26, 0, TAU * 0.62);
  const second = arcRing(0.82, 20, 1, TAU * 0.45);
  ringLine(pen, first, p => rx(lean, p), 1, solidLine);
  ringLine(pen, second, p => rz(twist, rx(lean, p)), 0.8, solidLine);
  for (const p of ends(first)) dot(pen, rx(lean, p), 1, 1);
  for (const p of ends(second)) dot(pen, rz(twist, rx(lean, p)), 1, 1);
}
