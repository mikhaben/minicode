import {
  add, backAndForth, breath, cam, clamp01, comet, count, dist, dot, ease, fadedEnds, fibPoints, frac, fullRing, gapOf, gapSignal, grains, hover, line, mark, mul,
  pulse, rest, restYaw, ringDots, rx, ry, rz, steadyDot, sway, SWEEP_EDGE, turnCycle, turnOf, wrap, type Pen, type V3,
} from './pen';

const PI = Math.PI, TAU = Math.PI * 2;
const AGENTS = 2;
const ORBITER_CORE_DEPTH = 2.4;
const ONE_TURN = 1.1;

export function dotsWorking(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.4);
  const n = count(pen, 72, 12);
  const axis = rz(turnOf(0.6), ry(turnOf(t * 0.7), [1, 0, 0]));
  const spin = turnOf(t * 0.9);
  for (const raw of fibPoints(n)) {
    const p = ry(spin, raw);
    const along = p[0] * axis[0] + p[1] * axis[1] + p[2] * axis[2];
    const b = Math.exp(-(along ** 2) / 0.07);
    dot(pen, p, 0.85 + 0.45 * b, 0.72 + 0.28 * b);
  }
}
function orbiter(pen: Pen, t: number, rate: number) {
  'worklet';
  cam(pen, 0, 1.15);
  const n = count(pen, 18, 8);
  const spin = turnOf(t * 0.6);
  pen.zk = ORBITER_CORE_DEPTH;
  for (const p of fibPoints(n)) dot(pen, mul(ry(spin, p), 0.82), 1, 0.9);
  pen.zk = 1;
  if (pen.size >= 20) ringDots(pen, fullRing(0.82, count(pen, 22, 8)), 0.5, 0.6);
  for (let j = 0; j < 3; j++) {
    const a = t * rate - j * 0.3;
    mark(pen, [Math.cos(a) * 0.82, 0, Math.sin(a) * 0.82], 1.7 - j * 0.45, 1 - j * 0.2);
  }
}
export function dotsBackground(pen: Pen, t: number) {
  'worklet';
  orbiter(pen, t, 1.5);
}
const ROW_SENDING_DOTS = 6;
export function dotsSending(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.25);
  const n = pen.row ? ROW_SENDING_DOTS : count(pen, 34, 9);
  const bead = pen.row ? 1.9 : 1.25, fade = pen.row ? 0.15 : 0.25;
  for (let i = 0; i < n; i++) {
    const f = frac(i / n + t * 0.55);
    const r = (1 - f) * 0.64 + 0.03;
    const a = i * 2.4 + f * 5;
    dot(pen, [Math.cos(a) * r, f * 1.8 - 0.9, Math.sin(a) * r], bead - 0.6 * f, fadedEnds(f, fade));
  }
}
export function dotsBackgroundCommand(pen: Pen, t: number) {
  'worklet';
  orbiter(pen, t, 0.9);
}
export function dotsAttention(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.22, 0.3);
  const n = count(pen, 46, 10);
  const r = 0.84 * breath(t);
  for (const p of fibPoints(n)) dot(pen, mul(p, r), 0.85, 0.62);
  mark(pen, [0, 0, 0], 2.3 + 0.3 * Math.sin(t * 1.5), 1);
}
export function dotsError(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.3 + sway(t, 0.3, 0.35), 0.3);
  const n = count(pen, 72, 14);
  const d: V3 = [0.58, 0.74, 0.34];
  const drift = mul(d, 0.26 + 0.05 * Math.sin(t * 0.6));
  const crack = turnOf(-0.35);
  for (const p of fibPoints(n)) {
    const cap = p[0] * d[0] + p[1] * d[1] + p[2] * d[2] > 0.35;
    if (cap) dot(pen, add(rz(crack, mul(p, 0.78)), drift), 0.9, 0.75);
    else dot(pen, mul(p, 0.78), 0.9, 1);
  }
  mark(pen, mul(d, 0.3), 0.8, 0.8);
  mark(pen, add(mul(d, 0.42), [-0.3, 0.12, 0]), 0.7, 0.6);
}
function oneTurn(age: number): number {
  'worklet';
  return 1 - (1 - Math.min(1, Math.max(0, age / ONE_TURN))) ** 3;
}
export function dotsDone(pen: Pen, _t: number, age: number) {
  'worklet';
  cam(pen, 0, 0.35);
  const n = count(pen, 72, 12);
  const spin = turnOf(0.6 + TAU * oneTurn(age));
  for (const p of fibPoints(n)) dot(pen, ry(spin, p), 0.9, 1);
}
export function dotsIdle(pen: Pen, t: number) {
  'worklet';
  cam(pen, restYaw(t), 0.35);
  const n = count(pen, 72, 12);
  const s = rest(t);
  for (const p of fibPoints(n)) dot(pen, mul(p, s), 0.9, 0.8);
}
function latitudes(pen: Pen, each: (p: V3, lon: number, y: number) => void) {
  'worklet';
  const rings = count(pen, 11, 4);
  const per = count(pen, 24, 7);
  for (let i = 0; i <= rings; i++) {
    const lat = -PI / 2 + i / rings * PI;
    const sl = Math.sin(lat), cl = Math.cos(lat);
    const n = Math.max(1, Math.round(cl * per));
    for (let j = 0; j < n; j++) {
      const lon = j / n * TAU;
      each([cl * Math.cos(lon), sl, cl * Math.sin(lon)], lon, sl);
    }
  }
}
export function dotsReading(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.45, 0.3);
  const f = frac(t * 0.4);
  const s = 1.1 - f * 2.2;
  const shown = fadedEnds(f, SWEEP_EDGE);
  latitudes(pen, (p, _lon, y) => {
    const b = shown * Math.exp(-((y - s) ** 2) / 0.06);
    dot(pen, p, 0.85 + 0.6 * b, 0.55 + 0.45 * b);
  });
}
export function dotsExploring(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.3, 0.4);
  latitudes(pen, (p, lon) => {
    const d = wrap(lon - t * 1.5);
    const b = Math.exp(-(d * d) / 0.3);
    dot(pen, p, 0.85 + 0.6 * b, 0.55 + 0.45 * b);
  });
}
export function dotsEditing(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.3, 0.2);
  const n = count(pen, 30, 8);
  const head = backAndForth(t * 0.4);
  const lean = turnOf(-0.6);
  for (let strand = 0; strand < 2; strand++) {
    for (let i = 0; i < n; i++) {
      const f = i / (n - 1);
      const env = Math.sin(PI * f) * 0.46 + 0.1;
      const a = f * TAU * 1.5 + t * 1.8 + strand * PI;
      const behind = clamp01(Math.sign(head.at - f) * head.heading);
      const b = Math.exp(-((f - head.at) ** 2) / (0.02 * (1 + 2 * behind)));
      dot(pen, rz(lean, [Math.cos(a) * env, (f - 0.5) * 1.75, Math.sin(a) * env]), 0.9 + 0.7 * b, 0.6 + 0.4 * b);
    }
  }
}
export function dotsRunning(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.3);
  const n = count(pen, 36, 8);
  const spin = turnOf(t * 0.3);
  for (const p of fibPoints(n)) dot(pen, ry(spin, p), 0.65, 0.34);
  const steps = count(pen, 7, 3);
  for (let i = 0; i < 3; i++) {
    const roll = turnOf(i * 1.05), pitch = turnOf(0.5 + i * 0.4);
    comet(pen, back => {
      const a = t * (2.6 + i * 0.5) + i * 2 - back;
      return rx(pitch, rz(roll, [Math.cos(a), 0, Math.sin(a)]));
    }, steps, 1.6);
  }
}
export function dotsWeb(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.5, 0.35);
  const n = count(pen, 24, 7);
  const v = fibPoints(n);
  const reach = 2.75 / Math.sqrt(n);
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) if (dist(v[i]!, v[j]!) <= reach) line(pen, v[i]!, v[j]!, 0.6, 0.8);
    dot(pen, v[i]!, 1.05, 0.95);
  }
}
export function dotsTool(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.5, 1);
  const around = count(pen, 13, 6), across = count(pen, 8, 4);
  for (let i = 0; i < around; i++) {
    const u = i / around * TAU;
    for (let j = 0; j < across; j++) {
      const v = j / across * TAU + t * 0.9;
      const r = 0.62 + 0.28 * Math.cos(v);
      dot(pen, [r * Math.cos(u), 0.28 * Math.sin(v), r * Math.sin(u)], 0.9, 1);
    }
  }
}
export function dotsAgents(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0, 0.45);
  const n = count(pen, 26, 6);
  for (let a = 0; a < AGENTS; a++) {
    const ph = t * 0.9 + a * TAU / AGENTS;
    const c: V3 = [Math.cos(ph) * 0.54, Math.sin(t * 0.6 + a) * 0.12, Math.sin(ph) * 0.54];
    const spin = turnOf(t * 1.5 + a);
    for (const p of fibPoints(n)) steadyDot(pen, add(c, mul(ry(spin, p), 0.33)), 0.8, 1);
  }
}
export function dotsCompacting(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.5, 0.35);
  const n = count(pen, 80, 14);
  const s = ease(0.5 + 0.5 * Math.sin(t * 1.2));
  for (const p of fibPoints(n)) dot(pen, [p[0] * (0.5 + 0.5 * s), p[1] * (0.22 + 0.78 * s), p[2] * (0.5 + 0.5 * s)], 0.9, 1);
}
export function dotsQuestion(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.25, 0.5);
  const n = count(pen, 90, 18);
  for (const p of fibPoints(n)) if (p[1] < 0.12) dot(pen, add(mul(p, 0.8), [0, -0.12, 0]), 0.9, 1);
  mark(pen, [0, hover(t), 0], 2.2, 1);
}
export function dotsLimit(pen: Pen, t: number) {
  'worklet';
  cam(pen, t * 0.22, 0.32);
  const rings = count(pen, 6, 3);
  const widest = count(pen, 16, 6);
  for (const s of [1, -1]) {
    for (let i = 1; i <= rings; i++) {
      const f = i / rings;
      const m = Math.max(3, Math.round(f * widest));
      for (let j = 0; j < m; j++) {
        const a = j / m * TAU + i * 0.5;
        dot(pen, [Math.cos(a) * f * 0.6, s * f * 0.82, Math.sin(a) * f * 0.6], 0.85, s > 0 ? 0.5 : 0.95);
      }
    }
  }
  dot(pen, [0, 0, 0], 0.9, 1);
  grains(pen, t);
}
export function dotsRetry(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.5, 0.3);
  const n = count(pen, 36, 10);
  const q = turnCycle(t);
  const squeeze = 1 - 0.45 * Math.sin(PI * frac(q));
  for (let i = 0; i < n; i++) {
    const f = i / (n - 1);
    const a = f * TAU * 2.5 + q * TAU;
    const p: V3 = [Math.cos(a) * 0.55, (f - 0.5) * 1.6 * squeeze, Math.sin(a) * 0.55];
    if (i === n - 1) mark(pen, p, 1.9, 1);
    else dot(pen, p, 0.9, 0.45 + 0.55 * f);
  }
}
export function dotsReconnect(pen: Pen, t: number) {
  'worklet';
  cam(pen, sway(t, 0.25, 0.3), 0.3);
  const n = count(pen, 64, 12);
  const g = gapOf(t);
  for (const p of fibPoints(n)) dot(pen, add(mul(p, 0.72), [p[0] < 0 ? -g : g, 0, 0]), 0.9, 0.85);
  mark(pen, [0, 0, 0.6], 1.3, gapSignal(g));
}
export function dotsStopped(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.78 + sway(t, 0.1, 0.3), 0.6);
  const m = pen.k < 0.45 ? 2 : 3;
  const s = 0.6 * pulse(t, 0.02, 0.8);
  const at = (i: number) => m === 2 ? (i === 0 ? -0.8 : 0.8) : i - 1;
  for (let x = 0; x < m; x++) for (let y = 0; y < m; y++) for (let z = 0; z < m; z++) dot(pen, mul([at(x), at(y), at(z)], s), 1, 1);
}
export function dotsInterrupted(pen: Pen, t: number) {
  'worklet';
  cam(pen, 0.9 + sway(t, 0.3, 0.35), 0.3);
  const n = count(pen, 100, 18);
  for (const p of fibPoints(n)) if (Math.abs(wrap(Math.atan2(p[2], p[0]) - 2)) > 0.85) dot(pen, mul(p, 0.84), 0.9, 1);
}
