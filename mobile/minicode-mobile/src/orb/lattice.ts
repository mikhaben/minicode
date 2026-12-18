import {
  add, breath, cam, clamp01, comet, count, CUBE, dot, ease, edges, fadedEnds, fading, fibWeb, frac, fullRing, gapOf, gapSignal, grains, hover, ICOSA, line, mix,
  mul, OCTA, orbitRing, pulse, rest, restYaw, ringDots, ROW_LINE_SCALE, rx, ry, settle, solid, sway, SWEEP_EDGE, TETRA, turnCycle, turnOf, type Pen, type Solid, type V3,
} from './pen';

const PI = Math.PI, TAU = Math.PI * 2;
const AGENTS = 2;
const ICOSA_FROM = 28;
const LOOSE = 5;
const FLASH_RISE = 0.15;

function body(pen: Pen): Solid {
  'worklet';
  return pen.size >= ICOSA_FROM ? ICOSA : OCTA;
}
function tumble(t: number, a: number, b: number): (p: V3) => V3 {
  'worklet';
  const yaw = turnOf(t * a), pitch = turnOf(t * b);
  return p => rx(pitch, ry(yaw, p));
}
function walk(v: V3[], order: number[], t: number, speed: number): V3 {
  'worklet';
  const f = t * speed;
  const i = Math.floor(f) % order.length;
  return mix(v[order[i]!]!, v[order[(i + 1) % order.length]!]!, ease(frac(f)));
}
function square(e: number, y: number): V3[] {
  'worklet';
  return [[-e, y, -e], [e, y, -e], [e, y, e], [-e, y, e]];
}
function flash(age: number): number {
  'worklet';
  return fading(age, 2) * ease(clamp01(age / FLASH_RISE));
}

export function latticeWorking(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const yaw = turnOf(t * 0.7), pitch = turnOf(t * 0.45);
  solid(pen, body(pen), p => mul(rx(pitch, ry(yaw, p)), 0.9), 1, 1);
}
export function latticeBackground(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 1.15);
  const spin = turnOf(t * 0.3);
  solid(pen, OCTA, p => mul(ry(spin, p), 0.6), 0.9, 0.9);
  ringDots(pen, fullRing(0.9, count(pen, 24, 8)), 0.4, 0.6);
  comet(pen, back => orbitRing(t, back, 1.4, 1.3, 0.9), count(pen, 6, 3), 2.4);
}
export function latticeSending(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.3);
  const lean = turnOf(0.6), spin = turnOf(t * 1.5);
  const row = pen.row;
  if (row) pen.lineScale = ROW_LINE_SCALE;
  const riseBy = row ? 0.9 : 1.3, size = row ? 0.75 : 0.5, shrink = row ? 0.3 : 0.5, vertex = row ? 1.5 : 0.9;
  for (let j = 0; j < 2; j++) {
    const f = frac(t * 0.7 + j / 2);
    const rise: V3 = [0, f * riseBy - riseBy / 2, 0];
    const scale = size * (1 - shrink * f);
    solid(pen, TETRA, p => add(rise, mul(ry(spin, rx(lean, p)), scale)), row ? fadedEnds(f, 0.3) : Math.sin(PI * f), vertex);
  }
}
export function latticeBackgroundCommand(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.95);
  const spin = turnOf(t * 0.25);
  solid(pen, CUBE, p => mul(ry(spin, p), 0.9), 0.5, 0.8);
  comet(pen, back => orbitRing(t, back, 0.8, 1, 0.82), count(pen, 5, 2), 1.7);
}
export function latticeAttention(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.25);
  const s = 0.9 * breath(t);
  const yaw = turnOf(t * 0.25), pitch = turnOf(0.2);
  solid(pen, OCTA, p => mul(rx(pitch, ry(yaw, p)), s), 0.9, 1);
  dot(pen, [0, 0, 0], 2.2 + 0.3 * Math.sin(t * 1.5), 1);
}
export function latticeError(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.5 + sway(t, 0.3, 0.35), 0.4);
  const out = 1.42 + 0.06 * Math.sin(t * 0.6);
  const v = CUBE.v.map((p, i) => mul(p, i === LOOSE ? 0.76 * out : 0.76));
  for (const [i, j] of CUBE.e) if (i !== LOOSE && j !== LOOSE) line(pen, v[i]!, v[j]!, 0.6, 0.85);
  v.forEach((p, i) => dot(pen, p, i === LOOSE ? 1.5 : 1, 1));
  const home = mul(CUBE.v[LOOSE]!, 0.76);
  for (const [i, j] of CUBE.e) {
    if (i !== LOOSE && j !== LOOSE) continue;
    const other = i === LOOSE ? j : i;
    line(pen, v[other]!, mix(v[other]!, home, 0.4), 0.45, 0.85);
  }
}
export function latticeDone(pen: Pen, t: number, age: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const s = 0.9 * (1 + 0.06 * settle(age));
  const yaw = turnOf(PI * (1 - fading(age, 1.5)) + t * 0.15), pitch = turnOf(0.35);
  solid(pen, body(pen), p => mul(rx(pitch, ry(yaw, p)), s), 1, 1 + 0.6 * flash(age));
}
export function latticeIdle(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const s = 0.9 * rest(t);
  const yaw = turnOf(restYaw(t)), pitch = turnOf(0.35);
  solid(pen, body(pen), p => mul(rx(pitch, ry(yaw, p)), s), 0.85, 1);
}
export function latticeReading(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.35, 0.42);
  const f = frac(t * 0.5);
  const s = 0.8 - f * 1.6;
  const layers = [0.6, 0, -0.6].map(y => square(0.6, y));
  layers.forEach((q, l) => {
    const b = fadedEnds(f, SWEEP_EDGE) * Math.exp(-((q[0]![1] - s) ** 2) / 0.07);
    const a = 0.32 + 0.68 * b;
    for (let i = 0; i < 4; i++) {
      line(pen, q[i]!, q[(i + 1) % 4]!, a * 0.7, 0.85);
      dot(pen, q[i]!, 0.9 + 0.5 * b, a);
      const below = layers[l + 1];
      if (below) line(pen, q[i]!, below[i]!, 0.22, 0.7);
    }
  });
}
export function latticeExploring(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.25);
  const spin = tumble(t, 0.5, 0.3);
  const v = solid(pen, CUBE, p => mul(spin(p), 0.92), 0.5, 0.9);
  dot(pen, walk(v, [0, 1, 2, 3, 4, 5, 6, 7], t, 1.6), 2, 1);
}
export function latticeEditing(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const pull = 1 + 0.5 * Math.sin(t * 2.2);
  const spin = tumble(t, 0.5, 0.25);
  const v = TETRA.v.map((p, i) => mul(spin(i === 0 ? mul(p, pull) : p), 0.72));
  for (const [i, j] of TETRA.e) line(pen, v[i]!, v[j]!, i === 0 ? 0.9 : 0.5, 0.85);
  v.forEach((p, i) => { if (i === 0) dot(pen, p, 1.9, 1); else dot(pen, p, 1, 0.7); });
}
export function latticeRunning(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.3);
  const spin = turnOf(t * 2.2);
  const v = solid(pen, OCTA, p => mul(ry(spin, p), 0.9), 0.6, 0.9);
  dot(pen, walk(v, [0, 1, 5, 3, 0, 2, 5, 4], t, 2.4), 2, 1);
}
export function latticeWeb(pen: Pen, t: number) {
  'worklet';
  fibWeb(pen, t, count(pen, 18, 6), 0.6, true);
}
export function latticeTool(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.25);
  const outer = tumble(t, 0.5, 0.3), inner = tumble(-t, 0.9, 0.5);
  solid(pen, CUBE, p => mul(outer(p), 0.92), 0.75, 0.9);
  solid(pen, CUBE, p => mul(inner(p), 0.44), 1, 0.8);
}
export function latticeAgents(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.45);
  for (let a = 0; a < AGENTS; a++) {
    const ph = t * 0.9 + a * TAU / AGENTS;
    const c: V3 = [Math.cos(ph) * 0.54, 0, Math.sin(ph) * 0.54];
    const spin = tumble(t + a, 1.6, 1.1);
    solid(pen, TETRA, p => add(c, mul(spin(p), 0.36)), 1, 0.8);
  }
}
export function latticeCompacting(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.2);
  const s = 0.42 + 0.48 * ease(0.5 + 0.5 * Math.sin(t * 1.7));
  const spin = tumble(t, 0.4, 0.25);
  const shape = body(pen);
  solid(pen, shape, p => mul(spin(p), 0.9), 0.22, 0.6);
  solid(pen, shape, p => mul(spin(p), s), 1, 1);
}
export function latticeQuestion(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.25, 0.5);
  const lo = square(0.56, -0.62), hi = square(0.56, 0.1);
  for (let i = 0; i < 4; i++) {
    line(pen, lo[i]!, lo[(i + 1) % 4]!, 0.6, 0.85);
    line(pen, lo[i]!, hi[i]!, 0.6, 0.85);
    dot(pen, lo[i]!, 1, 1);
    dot(pen, hi[i]!, 1, 1);
  }
  dot(pen, [0, hover(t) + 0.03, 0], 2.2, 1);
}
export function latticeLimit(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.22, 0.35);
  for (const [y, a] of [[0.8, 0.5], [-0.8, 0.95]] as const) {
    const q = square(0.52, y);
    for (let i = 0; i < 4; i++) {
      line(pen, q[i]!, q[(i + 1) % 4]!, a * 0.6, 0.85);
      line(pen, q[i]!, [0, 0, 0], a * 0.6, 0.85);
      dot(pen, q[i]!, 1, a);
    }
  }
  dot(pen, [0, 0, 0], 0.9, 1);
  grains(pen, t);
}
export function latticeRetry(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.3, 0.3);
  const q = turnCycle(t);
  const yaw = turnOf(q * TAU / 3), pitch = turnOf(q * TAU / 4);
  const v = TETRA.v.map(p => mul(rx(pitch, ry(yaw, p)), 0.82));
  edges(pen, v, TETRA.e, 1);
  v.forEach((p, i) => { if (i === 0) dot(pen, p, 1.9, 1); else dot(pen, p, 1, 0.8); });
}
export function latticeReconnect(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.25);
  const g = gapOf(t);
  const e = 0.42;
  for (const s of [-1, 1]) {
    const apex: V3 = [s * (g + 0.1), 0, 0];
    const roll = turnOf(s * t * 0.3);
    const base = ([[1, 1], [1, -1], [-1, -1], [-1, 1]] as const).map(([y, z]) => add(rx(roll, [0, y * e, z * e]), [s * (g + 0.74), 0, 0]));
    for (let i = 0; i < 4; i++) {
      line(pen, base[i]!, base[(i + 1) % 4]!, 0.55, 0.85);
      line(pen, base[i]!, apex, 0.55, 0.85);
      dot(pen, base[i]!, 0.9, 0.85);
    }
    dot(pen, apex, 1.1, 1);
  }
  dot(pen, [0, 0, 0.6], 1.3, gapSignal(g));
}
export function latticeStopped(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.78 + sway(t, 0.1, 0.3), 0.6);
  const s = 0.86 * pulse(t, 0.02, 0.8);
  solid(pen, CUBE, p => mul(p, s), 0.95, 1);
}
export function latticeInterrupted(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.4 + sway(t, 0.3, 0.35), 0.3);
  const shape = body(pen);
  const v = shape.v.map(p => mul(p, 0.88));
  const kept = shape.v.map(p => p[0] + 0.3 * p[1] <= 0.25);
  for (const [i, j] of shape.e) {
    if (kept[i] && kept[j]) line(pen, v[i]!, v[j]!, 0.6, 0.85);
    else if (kept[i] || kept[j]) {
      const stays = kept[i] ? i : j, breaks = kept[i] ? j : i;
      const end = mix(v[stays]!, v[breaks]!, 0.45);
      line(pen, v[stays]!, end, 0.4, 0.85);
      dot(pen, end, 0.7, 0.8);
    }
  }
  v.forEach((p, i) => { if (kept[i]) dot(pen, p, 1, 1); });
}
