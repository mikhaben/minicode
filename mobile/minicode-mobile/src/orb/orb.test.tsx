import { Profiler } from 'react';
import { act, render, screen } from '@testing-library/react-native';
import { backgroundWaitStatus, type AgentTurnView, type WorkStatus } from '@minicode/core';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { MotionProvider } from '../motion/MotionProvider';
import { feedOrbState } from './feedOrb';
import { lerpPrims, matchPrims } from './morph';
import { Orb, ORB_HOLD_MS, orbFrame, orbPhase } from './Orb';
import { MORPH, ORB_FAMILIES, ORB_STATES, orbPrims, type OrbState, type Prims } from './orbModel';

const live = ORB_STATES.filter(state => state !== 'done' && state !== 'idle');

function inside(prims: Prims) {
  const room = prims.size;
  return [...prims.dots.map(dot => [dot.x - dot.r, dot.y - dot.r, dot.x + dot.r, dot.y + dot.r]),
    ...prims.strokes.map(stroke => [Math.min(stroke.x1, stroke.x2), Math.min(stroke.y1, stroke.y2), Math.max(stroke.x1, stroke.x2), Math.max(stroke.y1, stroke.y2)])]
    .every(([left, top, right, bottom]) => left! >= -0.5 && top! >= -0.5 && right! <= room + 0.5 && bottom! <= room + 0.5);
}
const visible = (prims: Prims) => prims.dots.filter(dot => dot.a > 0.05).length + prims.strokes.filter(stroke => stroke.a > 0.05).length;
const pose = (prims: Prims) => JSON.stringify([prims.dots.map(dot => [dot.x.toFixed(2), dot.y.toFixed(2), dot.a.toFixed(2)]), prims.strokes.map(stroke => [stroke.x1.toFixed(2), stroke.y1.toFixed(2)])]);

test.each(ORB_FAMILIES)('every %s state draws visible marks inside its box at the row and feed sizes, so no status shows a blank or clipped orb', family => {
  for (const state of ORB_STATES) {
    for (const size of [14, 28]) {
      const prims = orbPrims(family, state, size, 2.3);
      expect({ state, size, marks: visible(prims) > 0 }).toEqual({ state, size, marks: true });
      expect({ state, size, inside: inside(prims) }).toEqual({ state, size, inside: true });
    }
  }
});

test('a 14 pt Sending orb and a 14 pt Rings failure draw the bold row rendition, so a row never shows a faint speck, while 20 pt keeps the feed pose', () => {
  const widest = (prims: Prims) => Math.max(...prims.strokes.map(stroke => stroke.w));
  for (const [family, state] of [['rings', 'sending'], ['rings', 'error'], ['lattice', 'sending']] as const) {
    for (const t of [0.6, 3]) expect({ family, state, t, bolder: widest(orbPrims(family, state, 14, t)) >= 1.3 * widest(orbPrims(family, state, 20, t)) }).toEqual({ family, state, t, bolder: true });
  }
  for (const t of [0.6, 3]) {
    expect(orbPrims('dots', 'sending', 14, t).dots.length).toBeLessThanOrEqual(6);
    expect(orbPrims('dots', 'sending', 20, t).dots.length).toBeGreaterThan(6);
  }
});

test.each(ORB_FAMILIES)('every live %s state moves over time, so a working orb is never frozen', family => {
  for (const state of live) expect({ state, moves: pose(orbPrims(family, state, 28, 1.1)) !== pose(orbPrims(family, state, 28, 2.4)) }).toEqual({ state, moves: true });
});

test('every family draws different marks for the same state, so the setting changes what shows', () => {
  const poses = ORB_FAMILIES.map(family => pose(orbPrims(family, 'working', 28, 1)));
  expect(new Set(poses).size).toBe(ORB_FAMILIES.length);
});

test('the Matrix family lights 5 × 5 LEDs below 24 pt and 7 × 7 at the feed head, so agent rows stay legible and the head keeps its detail', () => {
  for (const [size, leds] of [[14, 25], [21, 25], [28, 49]] as const) expect([size, orbPrims('matrix', 'working', size, 1).dots.length]).toEqual([size, leds]);
});

test('a small Matrix orb draws a question as attention while the feed head draws its own question mark', () => {
  for (const t of [0.1, 0.6, 1.1]) {
    expect(pose(orbPrims('matrix', 'question', 14, t))).toBe(pose(orbPrims('matrix', 'attention', 14, t)));
    expect(pose(orbPrims('matrix', 'question', 28, t))).not.toBe(pose(orbPrims('matrix', 'attention', 28, t)));
  }
});

test('only a Matrix frame paints the white layer for its hot LEDs, so the 3D families never flash white', () => {
  expect(orbFrame(orbPrims('matrix', 'attention', 28, 0.1), 28, true).hot[0]).not.toBe('');
  expect(orbFrame(orbPrims('lattice', 'working', 28, 1), 28).hot[0]).toBe('');
});

test('a morph starts on the old pose and ends on the new one, so a status change never jumps', () => {
  const from = orbPrims('rings', 'thinking', 28, 1), to = orbPrims('rings', 'reading', 28, 1);
  const matches = matchPrims(from, to);
  const start = lerpPrims(from, to, matches, 0), end = lerpPrims(from, to, matches, 1);
  const marks = (prims: Prims) => new Set(prims.strokes.filter(stroke => stroke.a > 0.01).map(stroke => [`${stroke.x1.toFixed(1)},${stroke.y1.toFixed(1)}`, `${stroke.x2.toFixed(1)},${stroke.y2.toFixed(1)}`].sort().join(' ')));
  for (const mark of marks(from)) expect(marks(start).has(mark)).toBe(true);
  for (const mark of marks(to)) expect(marks(end).has(mark)).toBe(true);
  expect(MORPH).toBeGreaterThan(0);
});

test('a frame groups marks by opacity into filled paths, and skips invisible ones', () => {
  const frame = orbFrame({ size: 20, dots: [{ x: 10, y: 10, z: 0, r: 2, a: 1 }, { x: 5, y: 5, z: 0, r: 1, a: 0.01 }], strokes: [{ x1: 2, y1: 2, x2: 8, y2: 2, z: 0, w: 1, a: 0.5 }] }, 40);
  expect(frame.dots.at(-1)).toMatch(/^M16 20a4 4 0 1 0 8 0/);
  expect(frame.dots.filter(Boolean)).toHaveLength(1);
  expect(frame.strokes.filter(Boolean)).toHaveLength(1);
});

const turn = (blocks: AgentTurnView['blocks'], extra: Partial<AgentTurnView> = {}): AgentTurnView =>
  ({ kind: 'agent', id: 'agent:a', state: 'running', harness: 'claude', model: 'claude:x', parts: [], streaming: false, copyText: '', blocks, ...extra });
const status = (key: string): WorkStatus => ({ key, label: '', live: true, wave: true });

test('the feed orb follows what the agent does, as the desktop feed orb does', () => {
  const blocks = [
    { id: 'r', role: 'reasoning', text: 'hm' }, { id: 'w', role: 'assistant', text: 'hi' },
    { id: 'read', role: 'tool', title: 'Read src/main.ts', kind: 'read', status: 'in_progress' },
    { id: 'edit', role: 'tool', title: 'Edit src/main.ts', kind: 'edit', status: 'in_progress' },
    { id: 'run', role: 'tool', title: 'pnpm test', kind: 'execute', status: 'in_progress' },
    { id: 'web', role: 'tool', title: 'Search', kind: 'web_search', status: 'in_progress' },
  ] as AgentTurnView['blocks'];
  const cases: [string, OrbState][] = [['r', 'thinking'], ['w', 'writing'], ['read', 'reading'], ['edit', 'editing'], ['run', 'running'], ['web', 'web'], ['thinking', 'thinking'],
    ['approval:x', 'attention'], ['question', 'question'], ['background', 'backgroundCommand'], ['background-agents', 'agents']];
  for (const [key, state] of cases) expect([key, feedOrbState(turn(blocks), status(key))]).toEqual([key, state]);
  const settled = (background: AgentTurnView['background']) => feedOrbState(turn([], { state: 'done', background }), backgroundWaitStatus(background!));
  expect(settled({ tasks: 1 })).toBe('backgroundCommand');
  expect(settled({ tasks: 2, agents: 2 })).toBe('agents');
  expect(feedOrbState(turn(blocks, { retry: 'Retrying in 3s' }), status('w'))).toBe('retry');
  expect(feedOrbState(turn(blocks, { compact: true }), status('w'))).toBe('compacting');
});

test('the feed orb sends, reconnects and ends each turn as the desktop feed does', () => {
  const sent = { id: 'u', role: 'user', text: 'go', turn: { runId: '', state: 'submitted' } } as AgentTurnView['user'];
  const interrupt = [{ id: 'n', role: 'system', text: 'Interrupted', notice: 'interrupt' }] as AgentTurnView['blocks'];
  expect(feedOrbState(turn([], { user: sent }), status('thinking'))).toBe('sending');
  expect(feedOrbState(turn([], { user: sent }), status('thinking'), true)).toBe('reconnect');
  expect(feedOrbState(turn([]), status('error:x'))).toBe('error');
  expect(feedOrbState(turn([], { state: 'done' }), status('w'))).toBe('done');
  expect(feedOrbState(turn([], { state: 'failed' }), status('w'))).toBe('error');
  expect(feedOrbState(turn([], { state: 'stopped' }), status('w'))).toBe('stopped');
  expect(feedOrbState(turn(interrupt, { state: 'stopped' }), status('w'))).toBe('interrupted');
  expect(feedOrbState(turn([], { state: 'done', limit: {} as NonNullable<AgentTurnView['limit']> }), status('w'))).toBe('limit');
  expect(feedOrbState(turn([], { state: 'done' }), status('w'), true)).toBe('done');
});

test('orbs keyed to one session share a phase that another session does not', () => {
  expect(orbPhase('session-a')).toBe(orbPhase('session-a'));
  expect(orbPhase('session-a')).not.toBe(orbPhase('session-b'));
  expect(orbPhase(undefined)).toBe(0);
});

test('a calm status change waits out the hold, while attention shows at once, so fast calls do not flicker the orb', async () => {
  jest.useFakeTimers();
  try {
    loadPrefsSync();
    const view = await render(<MotionProvider><Orb size={14} state="thinking" /></MotionProvider>);
    const shown = () => screen.getByTestId('orb', { includeHiddenElements: true }).props.nativeID;
    await view.rerender(<MotionProvider><Orb size={14} state="reading" /></MotionProvider>);
    expect(shown()).toBe('orb:rings:thinking');
    await act(async () => { jest.advanceTimersByTime(ORB_HOLD_MS); });
    expect(shown()).toBe('orb:rings:reading');
    await view.rerender(<MotionProvider><Orb size={14} state="attention" /></MotionProvider>);
    await act(async () => { jest.advanceTimersByTime(0); });
    expect(shown()).toBe('orb:rings:attention');
  } finally { jest.useRealTimers(); }
});

test('a calm change after the hold shows in the same commit, and a hold running out with nothing waiting commits nothing', async () => {
  jest.useFakeTimers();
  try {
    loadPrefsSync();
    let commits = 0;
    const orb = (state: OrbState) => <Profiler id="orb" onRender={() => { commits += 1; }}><MotionProvider><Orb size={14} state={state} /></MotionProvider></Profiler>;
    const view = await render(orb('thinking'));
    const shown = () => screen.getByTestId('orb', { includeHiddenElements: true }).props.nativeID;
    await act(async () => { jest.advanceTimersByTime(ORB_HOLD_MS); });
    commits = 0;
    await view.rerender(orb('reading'));
    expect([shown(), commits]).toEqual(['orb:rings:reading', 1]);
    await act(async () => { jest.advanceTimersByTime(ORB_HOLD_MS); });
    expect([shown(), commits]).toEqual(['orb:rings:reading', 1]);
    await view.rerender(orb('writing'));
    expect([shown(), commits]).toEqual(['orb:rings:writing', 2]);
  } finally { jest.useRealTimers(); }
});

test('the orb draws the family chosen in Settings and follows a change of it', async () => {
  loadPrefsSync();
  await render(<MotionProvider><Orb state="working" size={28} /></MotionProvider>);
  const shown = () => screen.getByTestId('orb', { includeHiddenElements: true }).props.nativeID;
  expect(shown()).toBe('orb:rings:working');
  await act(async () => { updatePrefs({ orbStyle: 'lattice' }); });
  expect(shown()).toBe('orb:lattice:working');
  await act(async () => { updatePrefs({ orbStyle: 'rings' }); });
});
