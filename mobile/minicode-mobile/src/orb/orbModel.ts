import { dotsAgents, dotsAttention, dotsBackground, dotsBackgroundCommand, dotsCompacting, dotsDone, dotsEditing, dotsError, dotsExploring, dotsIdle, dotsInterrupted, dotsLimit, dotsQuestion, dotsReading, dotsReconnect, dotsRetry, dotsRunning, dotsSending, dotsStopped, dotsTool, dotsWeb, dotsWorking } from './dots';
import { latticeAgents, latticeAttention, latticeBackground, latticeBackgroundCommand, latticeCompacting, latticeDone, latticeEditing, latticeError, latticeExploring, latticeIdle, latticeInterrupted, latticeLimit, latticeQuestion, latticeReading, latticeReconnect, latticeRetry, latticeRunning, latticeSending, latticeStopped, latticeTool, latticeWeb, latticeWorking } from './lattice';
import { ringsAgents, ringsAttention, ringsBackground, ringsBackgroundCommand, ringsCompacting, ringsDone, ringsEditing, ringsError, ringsExploring, ringsIdle, ringsInterrupted, ringsLimit, ringsQuestion, ringsReading, ringsReconnect, ringsRetry, ringsRunning, ringsSending, ringsStopped, ringsTool, ringsWeb, ringsWorking } from './rings';
import { drawMatrix } from './matrix';
import { extent, newPen, penScale, resetPen, resolve, type Nib, type OrbFamily, type Pen, type Prims } from './pen';

export type { Prims } from './pen';
export { DEFAULT_ORB_FAMILY, ORB_FAMILIES, ORB_FAMILY_LABEL, type OrbFamily } from './family';
export type OrbState =
  | 'working' | 'sending' | 'background' | 'attention' | 'error' | 'done' | 'idle' | 'thinking' | 'writing' | 'reading' | 'exploring' | 'editing'
  | 'running' | 'web' | 'tool' | 'agents' | 'compacting' | 'question' | 'limit' | 'retry' | 'reconnect' | 'stopped' | 'interrupted' | 'backgroundCommand';
export const ORB_STATES: readonly OrbState[] = [
  'working', 'sending', 'background', 'attention', 'error', 'done', 'idle', 'thinking', 'writing', 'reading', 'exploring', 'editing',
  'running', 'web', 'tool', 'agents', 'compacting', 'question', 'limit', 'retry', 'reconnect', 'stopped', 'interrupted', 'backgroundCommand',
];

export const TUNED_MIN = 20;
export const PIXEL_MIN = 14;
export const MORPH = 0.75;
export const STILL_T = 1.3;
export const SETTLED_AGE = 5;

export type Fit = { radius: number; shift: [number, number] };
export type OrbInk = 'active' | 'needs' | 'failed' | 'done' | 'rest';

export function orbInk(state: OrbState): OrbInk {
  'worklet';
  switch (state) {
    case 'attention': case 'question': case 'limit': case 'retry': return 'needs';
    case 'error': return 'failed';
    case 'done': return 'done';
    case 'idle': return 'rest';
    default: return 'active';
  }
}
export function orbInkAlpha(state: OrbState): number {
  'worklet';
  return state === 'reconnect' ? 0.85 : state === 'stopped' || state === 'interrupted' ? 0.7 : 1;
}

export function nibOf(family: OrbFamily, state: OrbState): Nib {
  'worklet';
  return family === 'dots' && state !== 'running' ? 'pixel' : 'soft';
}
export function tunedSize(nib: Nib, slot: number): number {
  'worklet';
  return Math.max(slot, nib === 'soft' ? TUNED_MIN : PIXEL_MIN);
}
export function atRowSize(slot: number): boolean {
  'worklet';
  return slot < TUNED_MIN;
}

function drawDots(pen: Pen, state: OrbState, t: number, age: number) {
  'worklet';
  switch (state) {
    case 'working': case 'thinking': case 'writing': return dotsWorking(pen, t);
    case 'sending': return dotsSending(pen, t);
    case 'background': return dotsBackground(pen, t);
    case 'backgroundCommand': return dotsBackgroundCommand(pen, t);
    case 'attention': return dotsAttention(pen, t);
    case 'error': return dotsError(pen, t);
    case 'done': return dotsDone(pen, t, age);
    case 'idle': return dotsIdle(pen, t);
    case 'reading': return dotsReading(pen, t);
    case 'exploring': return dotsExploring(pen, t);
    case 'editing': return dotsEditing(pen, t);
    case 'running': return dotsRunning(pen, t);
    case 'web': return dotsWeb(pen, t);
    case 'tool': return dotsTool(pen, t);
    case 'agents': return dotsAgents(pen, t);
    case 'compacting': return dotsCompacting(pen, t);
    case 'question': return dotsQuestion(pen, t);
    case 'limit': return dotsLimit(pen, t);
    case 'retry': return dotsRetry(pen, t);
    case 'reconnect': return dotsReconnect(pen, t);
    case 'stopped': return dotsStopped(pen, t);
    case 'interrupted': return dotsInterrupted(pen, t);
  }
}
function drawRings(pen: Pen, state: OrbState, t: number, age: number) {
  'worklet';
  switch (state) {
    case 'working': case 'thinking': case 'writing': return ringsWorking(pen, t);
    case 'sending': return ringsSending(pen, t);
    case 'background': return ringsBackground(pen, t);
    case 'backgroundCommand': return ringsBackgroundCommand(pen, t);
    case 'attention': return ringsAttention(pen, t);
    case 'error': return ringsError(pen, t);
    case 'done': return ringsDone(pen, t, age);
    case 'idle': return ringsIdle(pen, t);
    case 'reading': return ringsReading(pen, t);
    case 'exploring': return ringsExploring(pen, t);
    case 'editing': return ringsEditing(pen, t);
    case 'running': return ringsRunning(pen, t);
    case 'web': return ringsWeb(pen, t);
    case 'tool': return ringsTool(pen, t);
    case 'agents': return ringsAgents(pen, t);
    case 'compacting': return ringsCompacting(pen, t);
    case 'question': return ringsQuestion(pen, t);
    case 'limit': return ringsLimit(pen, t);
    case 'retry': return ringsRetry(pen, t);
    case 'reconnect': return ringsReconnect(pen, t);
    case 'stopped': return ringsStopped(pen, t);
    case 'interrupted': return ringsInterrupted(pen, t);
  }
}
function drawLattice(pen: Pen, state: OrbState, t: number, age: number) {
  'worklet';
  switch (state) {
    case 'working': case 'thinking': case 'writing': return latticeWorking(pen, t);
    case 'sending': return latticeSending(pen, t);
    case 'background': return latticeBackground(pen, t);
    case 'backgroundCommand': return latticeBackgroundCommand(pen, t);
    case 'attention': return latticeAttention(pen, t);
    case 'error': return latticeError(pen, t);
    case 'done': return latticeDone(pen, t, age);
    case 'idle': return latticeIdle(pen, t);
    case 'reading': return latticeReading(pen, t);
    case 'exploring': return latticeExploring(pen, t);
    case 'editing': return latticeEditing(pen, t);
    case 'running': return latticeRunning(pen, t);
    case 'web': return latticeWeb(pen, t);
    case 'tool': return latticeTool(pen, t);
    case 'agents': return latticeAgents(pen, t);
    case 'compacting': return latticeCompacting(pen, t);
    case 'question': return latticeQuestion(pen, t);
    case 'limit': return latticeLimit(pen, t);
    case 'retry': return latticeRetry(pen, t);
    case 'reconnect': return latticeReconnect(pen, t);
    case 'stopped': return latticeStopped(pen, t);
    case 'interrupted': return latticeInterrupted(pen, t);
  }
}
export function drawShape(pen: Pen, family: OrbFamily, state: OrbState, t: number, age: number) {
  'worklet';
  if (family === 'dots') drawDots(pen, state, t, age);
  else if (family === 'rings') drawRings(pen, state, t, age);
  else drawLattice(pen, state, t, age);
}

export function drawOrb(family: OrbFamily, state: OrbState, slot: number, t: number, age: number, fit: Fit): Prims {
  'worklet';
  if (family === 'matrix') return drawMatrix(state, slot, t, age, orbInkAlpha(state));
  const nib = nibOf(family, state);
  const size = tunedSize(nib, slot);
  const pen = newPen(nib, size, atRowSize(slot));
  drawShape(pen, family, state, t, age);
  const prims = resolve(pen, family, fit.radius, orbInkAlpha(state));
  const [dx, dy] = fit.shift;
  if (dx !== 0 || dy !== 0) {
    for (const d of prims.dots) { d.x += dx; d.y += dy; }
    for (const s of prims.strokes) { s.x1 += dx; s.x2 += dx; s.y1 += dy; s.y2 += dy; }
  }
  return prims;
}

const RUNS = 20, FIRST_T = 0.4, T_STEP = 0.53, NARROWEST_EXTENT = 0.2, EDGE_ROOM = 0.25, REACH_ROOM = 0.5, LEAST_REACH = 0.86, LIFT_STEPS = 4;
const INVISIBLE = 1 / 255, STROKE_LEVELS = 32;
const fits = new Map<string, Fit>();

function computeFit(family: OrbFamily, state: OrbState, size: number, row: boolean): Fit {
  const nib = nibOf(family, state);
  const pen = newPen(nib, size, row);
  const run = (i: number) => { resetPen(pen, nib, size, row); drawShape(pen, family, state, FIRST_T + i * T_STEP, SETTLED_AGE); };
  let reach = NARROWEST_EXTENT;
  for (let i = 0; i < RUNS; i++) { run(i); reach = Math.max(reach, extent(pen)); }
  const c = size / 2;
  const first = (c - REACH_ROOM) / reach;
  const edge = c - EDGE_ROOM;
  let over = 0;
  for (let i = 0; i < RUNS; i++) {
    run(i);
    const out = resolve(pen, family, first, 1);
    for (const d of out.dots) over = Math.max(over, Math.hypot(d.x - c, d.y - c) + d.r - edge);
    for (const s of out.strokes) over = Math.max(over, Math.hypot(s.x1 - c, s.y1 - c) + s.w / 2 - edge, Math.hypot(s.x2 - c, s.y2 - c) + s.w / 2 - edge);
  }
  const radial = first * (1 - over / c);
  let radius = radial;
  const edgesAt = (at: number) => {
    const e = [Infinity, Infinity, -Infinity, -Infinity];
    const take = (x: number, y: number, half: number) => {
      e[0] = Math.min(e[0]!, x - half); e[1] = Math.min(e[1]!, y - half); e[2] = Math.max(e[2]!, x + half); e[3] = Math.max(e[3]!, y + half);
    };
    for (let i = 0; i < RUNS; i++) {
      run(i);
      const out = resolve(pen, family, at, 1);
      for (const d of out.dots) if (d.a >= INVISIBLE) take(d.x, d.y, d.r);
      for (const s of out.strokes) if (Math.round(s.a * STROKE_LEVELS) > 0) { take(s.x1, s.y1, s.w / 2); take(s.x2, s.y2, s.w / 2); }
    }
    return e;
  };
  for (let step = 0; step < LIFT_STEPS; step++) {
    const e = edgesAt(radius);
    const span = Math.max(e[2]! - e[0]!, e[3]! - e[1]!);
    if (span <= 0 || span >= LEAST_REACH * size) break;
    const grow = Math.min(LEAST_REACH * size / span, 2 * edge / span);
    if (grow <= 1) break;
    radius *= grow;
  }
  if (radius <= radial) return { radius, shift: [0, 0] };
  const e = edgesAt(radius);
  return { radius, shift: [c - (e[0]! + e[2]!) / 2, c - (e[1]! + e[3]!) / 2] };
}

const UNFITTED: Fit = { radius: 0, shift: [0, 0] };

export function orbFit(family: OrbFamily, state: OrbState, slot: number): Fit {
  if (family === 'matrix') return UNFITTED;
  const size = tunedSize(nibOf(family, state), slot);
  if (family === 'dots' && state === 'running') return { radius: penScale(family, size).radius, shift: [0, 0] };
  const row = atRowSize(slot);
  const key = `${family}:${state}:${size}:${row}`;
  let fit = fits.get(key);
  if (!fit) { fit = computeFit(family, state, size, row); fits.set(key, fit); }
  return fit;
}

export function orbPrims(family: OrbFamily, state: OrbState, slot: number, t: number, age = SETTLED_AGE): Prims {
  return drawOrb(family, state, slot, t, age, orbFit(family, state, slot));
}
