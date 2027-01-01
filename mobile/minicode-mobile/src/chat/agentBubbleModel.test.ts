import { builtinRunsOf } from '@minicode/core';
import type { HostSession, NativeAgent } from '@minicode/protocol';
import { agentsPill, anchorPoint, blockTransform, bubbleFrame, bubbleRowOverDock, clearBesideBubbles, crewOf, nearestAnchor, orbitLight, orbitSegments, stadiumPoint, type BubbleFrame, type ChatLines } from './agentBubbleModel';

type Status = 'idle' | 'running';
const agent = (id: string, updatedAt: number, status: Status = 'idle', needsInput = false) => ({ id, updatedAt, createdAt: 0, status, needsInput });

// The desktop's Overview pill. Defects: finished or waiting agents counted as working, the waiting
// count shown while one works, a pill with no number when nothing works, or a pill without agents.
test('the pill counts working agents, else those waiting on the user, out of all of them', () => {
  const done = Array.from({ length: 4 }, (_, index) => agent(`done-${index}`, index));
  expect(agentsPill([...done, agent('ask', 9, 'idle', true), agent('a', 10, 'running'), agent('b', 11, 'running')])).toEqual({ tone: 'working', active: 2, total: 7 });
  expect(agentsPill([...done, agent('ask', 9, 'idle', true), agent('ask-2', 9, 'running', true)])).toEqual({ tone: 'needs', active: 2, total: 6 });
  expect(agentsPill(done)).toEqual({ tone: 'quiet', active: 0, total: 4 });
  expect(agentsPill([])).toBeUndefined();
});

// Owner ruling 2026-10-23 (backend D278). Defects: an agent left with only background commands
// counts as working, one whose own subagent runs doesn't, or a pending interaction does.
test("background commands, background subagents and sending children count as working once while waiting agents keep needs tone", () => {
  const agents = { ...agent('task', 1), backgroundTasks: 2, backgroundAgents: 1 };
  expect(agentsPill([agents])).toEqual({ tone: 'working', active: 1, total: 1 });
  expect(agentsPill([{ ...agents, backgroundAgents: 0 }])).toEqual({ tone: 'working', active: 1, total: 1 });
  expect(agentsPill([{ ...agents, needsInput: true }])).toEqual({ tone: 'needs', active: 1, total: 1 });
  expect(agentsPill([
    agent('run-0', 1, 'running'),
    agent('run-0', 1, 'running'),
    ...Array.from({ length: 7 }, (_, i) => ({ ...agent(`bg-${i}`, i + 2), backgroundTasks: 1 })),
  ])).toEqual({ tone: 'working', active: 8, total: 8 });
  expect(agentsPill([
    { ...agent('bg-0', 1), backgroundTasks: 0 },
    { ...agent('bg-1', 2), backgroundTasks: 0 },
  ])).toEqual({ tone: 'quiet', active: 0, total: 2 });
});

test('crewOf counts distinct running native agents, excludes waiting ones, and preserves unlinked tool runs', () => {
  const native = (id: string, patch: Partial<NativeAgent> = {}): NativeAgent => ({
    id,
    name: `Agent ${id}`,
    sourceCallIds: ['call-1'],
    profile: 'stop_only',
    availability: 'addressable',
    execution: { id: `exec-${id}`, state: 'running', startedAt: 10 },
    ...patch,
  });
  const session = (status: HostSession['status'], nativeAgents: NativeAgent[], extraBlocks: NonNullable<HostSession['session']['blocks']> = []): HostSession => ({
    app: 'minicode',
    projectId: 'p1',
    revision: 1,
    status,
    createdAt: 1,
    updatedAt: 20,
    session: {
      id: 's1',
      cwd: '/repo',
      harness: 'codex',
      model: 'gpt-5',
      modelSettings: {},
      runtimeMode: 'supervised',
      title: 'Parent',
      blocks: [
        { id: 'u1', role: 'user', text: 'Fan out', startedAt: 5 },
        { id: 't1', role: 'tool', callId: 'call-1', kind: 'agent', title: 'Spawn', status: 'in_progress' },
        ...extraBlocks,
      ],
      nativeAgents,
    },
  });

  const twoRunningIdleParent = builtinRunsOf(session('idle', [native('na-1'), native('na-2')]));
  expect(agentsPill(crewOf([], twoRunningIdleParent))).toEqual({ tone: 'working', active: 2, total: 2 });

  const oneRunningOneApproval = builtinRunsOf(session('running', [
    native('na-1'),
    native('na-2', { interactions: [{ requestId: 'req-1', executionId: 'exec-na-2', kind: 'approval', title: 'Run shell' }] }),
  ]));
  expect(agentsPill(crewOf([], oneRunningOneApproval))).toEqual({ tone: 'working', active: 1, total: 2 });

  const onlyWaiting = builtinRunsOf(session('running', [
    native('na-2', { interactions: [{ requestId: 'req-1', executionId: 'exec-na-2', kind: 'approval', title: 'Run shell' }] }),
  ]));
  expect(agentsPill(crewOf([], onlyWaiting))).toEqual({ tone: 'needs', active: 1, total: 1 });

  const waitingStateOnly = builtinRunsOf(session('running', [
    native('na-3', { execution: { id: 'exec-3', state: 'waiting', startedAt: 10 } }),
  ]));
  expect(agentsPill(crewOf([], waitingStateOnly))).toEqual({ tone: 'needs', active: 1, total: 1 });

  const unlinkedToolOnly = builtinRunsOf(session('running', [], [
    { id: 't2', role: 'tool', callId: 'call-2', kind: 'task', title: 'Task: audit', status: 'in_progress' },
  ]));
  expect(agentsPill(crewOf([], unlinkedToolOnly))).toEqual({ tone: 'working', active: 2, total: 2 });
});

// The desktop's glass_pill.rs tests. Defects: the light shows outside its 55-90 % window, peaks
// anywhere but three quarters round, or a rotation past the start fails to wrap.
test('the orbit lights only its window, peaking three quarters round', () => {
  expect(orbitLight(0)).toBe(0);
  expect(orbitLight(0.55)).toBe(0);
  expect(orbitLight(0.65)).toBeCloseTo(0.5);
  expect(orbitLight(0.75)).toBeCloseTo(1);
  expect(orbitLight(0.825)).toBeCloseTo(0.5);
  expect(orbitLight(0.9)).toBe(0);
  expect(orbitLight(0.95)).toBe(0);
  expect(orbitLight(-0.25)).toBeCloseTo(1);
});

// Defects: the outline starts elsewhere than the top edge, runs anticlockwise, or misses the caps.
test('the orbit runs clockwise from the top edge around the whole stadium', () => {
  expect(stadiumPoint(100, 30, 0, 0)).toEqual({ x: 15, y: 0 });
  const right = stadiumPoint(100, 30, 0, (70 + Math.PI * 15 / 2) / (70 * 2 + Math.PI * 30));
  expect(right.x).toBeCloseTo(100);
  expect(right.y).toBeCloseTo(15);
  expect(stadiumPoint(100, 30, 0, 0.5).y).toBeCloseTo(30);
  const turns = orbitSegments(100, 30, 0, 160).map(segment => segment.turn);
  expect(turns.every(turn => turn >= 0 && turn < 1)).toBe(true);
  expect(turns.filter((turn, index) => turn < turns[index === 0 ? turns.length - 1 : index - 1]!)).toHaveLength(1);
});

const frame: BubbleFrame = { width: 390, top: 115, bottom: 700, margin: 12, bubbleWidth: 96, bubbleHeight: 44 };

// Defects: a right anchor ignores the bubble's width, a composer anchor sits on the composer, or
// a tall keyboard pushes it above the header.
test('anchors sit in the four corners between the header and the composer', () => {
  expect(anchorPoint('top-left', frame)).toEqual({ x: 12, y: 115 });
  expect(anchorPoint('top-right', frame)).toEqual({ x: 282, y: 115 });
  expect(anchorPoint('bottom-left', frame)).toEqual({ x: 12, y: 656 });
  expect(anchorPoint('bottom-right', frame)).toEqual({ x: 282, y: 656 });
  expect(anchorPoint('bottom-right', { ...frame, bottom: 140 })).toEqual({ x: 282, y: 115 });
});

// Owner, 2026-10-30, a pill cut off by the screen's edge after coming back to the app. Defect: the
// block's transform depends on a width measured before it grew, so the copy React redraws once
// Reanimated drops the settled one misplaces the wider block.
test.each([44, 100, 156])('a right corner holds the screen margin at any block width: %i pt', blockWidth => {
  const atFirstMeasure = blockTransform('top-right', { ...frame, bubbleWidth: 44 }, 0, 0);
  const left = atFirstMeasure.reduce((x, step) => 'translateX' in step ? x + (typeof step.translateX === 'number' ? step.translateX : parseFloat(step.translateX!) / 100 * blockWidth) : x, 0);
  expect(left + blockWidth).toBe(frame.width - frame.margin);
});

// Defects: a left corner taking the width-relative step; a drag's distance or a bottom corner's height dropped.
test('a left corner ignores the block width and a drag moves the block from its anchor', () => {
  expect(blockTransform('bottom-left', frame, 5, -7)).toEqual([{ translateX: 17 }, { translateX: '0%' }, { translateY: 649 }]);
});

// Defects: a release snaps to a far corner, or the halfway lines split the screen wrongly.
test('a released bubble snaps to the nearest anchor', () => {
  expect(nearestAnchor(40, 150, frame)).toBe('top-left');
  expect(nearestAnchor(200, 300, frame)).toBe('top-right');
  expect(nearestAnchor(100, 500, frame)).toBe('bottom-left');
  expect(nearestAnchor(300, 680, frame)).toBe('bottom-right');
  expect(nearestAnchor(140, 380, frame)).toBe('top-left');
  expect(nearestAnchor(140, 390, frame)).toBe('bottom-left');
});

const lines: ChatLines = { width: 390, height: 844, header: 103, keyboardHeight: 0, keyboardProgress: 0, keyboardOffset: 22, composerHeight: 96 };

test('the top anchors sit under the header and the composer anchors follow the composer and the keyboard', () => {
  expect(bubbleFrame(lines, 44)).toMatchObject({ top: 111, bottom: 844 - 96 - 20 - 8, margin: 12, bubbleWidth: 44, bubbleHeight: 44 });
  expect(bubbleFrame({ ...lines, keyboardHeight: -336, keyboardProgress: 1 }, 44).bottom).toBe(844 - 336 + 22 - 96 - 20 - 8);
  expect(bubbleFrame({ ...lines, composerHeight: 140 }, 44).bottom).toBe(844 - 140 - 20 - 8);
});

test('the bubbles row over the composer band: top anchors stay under the header however high the band rises, composer anchors rest just over the band', () => {
  expect(bubbleRowOverDock('top-right', lines, 96)).toEqual({ x: 390 - 12 - 96, y: 111 - (844 - 96), width: 96, height: 44 });
  expect(bubbleRowOverDock('top-right', { ...lines, keyboardHeight: -336, keyboardProgress: 1, composerHeight: 300 }, 96).y).toBe(111 - (844 - 336 + 22 - 300));
  expect(bubbleRowOverDock('bottom-left', lines, 44)).toEqual({ x: 12, y: -20 - 8 - 44, width: 44, height: 44 });
  expect(bubbleRowOverDock('bottom-left', { ...lines, composerHeight: 700 }, 44).y).toBe(111 - (844 - 700));
});

const clearRest = { x: 308, y: -42, width: 70, height: 34 };

test('Clear under the bubbles moves into their row, a bubble gap left of the leftmost and centred on them', () => {
  expect(clearBesideBubbles(clearRest, { x: 282, y: -60, width: 96, height: 44 })).toEqual({ x: 282 - 8 - 378, y: -60 + 5 + 42 });
  expect(clearBesideBubbles(clearRest, { x: 334, y: -36, width: 44, height: 44 })).toEqual({ x: 334 - 8 - 378, y: -36 + 5 + 42 });
});

test('Clear stays where it rests without bubbles, beside them, or with only an edge in common', () => {
  expect(clearBesideBubbles(clearRest, null)).toEqual({ x: 0, y: 0 });
  expect(clearBesideBubbles(clearRest, { x: 282, y: -86, width: 96, height: 44 })).toEqual({ x: 0, y: 0 });
  expect(clearBesideBubbles(clearRest, { x: 282, y: -8, width: 96, height: 44 })).toEqual({ x: 0, y: 0 });
  expect(clearBesideBubbles(clearRest, { x: 12, y: -60, width: 296, height: 44 })).toEqual({ x: 0, y: 0 });
});
