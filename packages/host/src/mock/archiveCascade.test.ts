import { expect, it } from 'vitest';
import type { HostSessionSummary, SessionSync, SessionsListEvent } from '@minicode/protocol';
import { createManualScheduler, createMockHost } from './index';
import { createWireValidator } from './validate.testHelpers';
import { domains } from './registry';
import type { MockDomain } from './state';

it('archive and restore update attached descendants, preserve metadata and publish only changed descendant revisions', async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: 'agents', scheduler, validate: createWireValidator() });
  const tree = ['agent-parent', 'agent-token-fixer', 'agent-fixture-builder', 'agent-docs-updater', 'agent-test-writer'];
  const changes: SessionsListEvent[] = [], child: SessionSync[] = [];
  host.subscribe('sessions.list', { projectId: 'project-atlas' }, { snapshot() {}, event: value => changes.push(value) });
  host.subscribe('session', { sessionId: 'agent-fixture-builder', view: 'chat' }, { snapshot: value => child.push(value), event: value => child.push(value) });
  scheduler.advance(0);
  await host.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-token-fixer', archived: true, stopWorking: true });
  scheduler.advance(0);
  await host.call('sessions.cancel', { sessionId: 'agent-parent', agents: true }, { commandId: 'stop-tree' });
  scheduler.advance(0);
  const before = new Map((await host.call('sessions.list', { projectId: 'project-atlas' })).map(row => [row.id, row]));
  changes.length = 0; child.length = 0;
  const root = await host.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-parent', archived: true, title: 'Parent only' });
  scheduler.advance(0);
  const archived = await host.call('sessions.list', { projectId: 'project-atlas' });
  expect(archived.filter(row => tree.includes(row.id)).map(row => [row.id, row.archived])).toEqual(expect.arrayContaining(tree.map(id => [id, true])));
  expect(root).toMatchObject({ id: 'agent-parent', title: 'Parent only' });
  const upserts = changes.flatMap(event => event.kind === 'upsert' ? [event.session] : []);
  expect(upserts.map(row => row.id)).toEqual(['agent-parent', 'agent-docs-updater', 'agent-test-writer']);
  expect(child).toEqual([]);
  for (const row of archived.filter(row => tree.includes(row.id) && row.id !== 'agent-parent')) {
    expect(row).toMatchObject({ title: before.get(row.id)!.title, attributes: before.get(row.id)!.attributes, updatedAt: before.get(row.id)!.updatedAt });
  }
  const unrelated = archived.find(row => row.id === 'agent-wake')!;
  expect(unrelated).toEqual(before.get(unrelated.id));
  changes.length = 0;
  await host.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-parent', archived: false });
  scheduler.advance(0);
  const restored = new Map((await host.call('sessions.list', { projectId: 'project-atlas' })).map(row => [row.id, row]));
  expect(changes.flatMap(event => event.kind === 'upsert' ? [event.session.id] : [])).toEqual(tree);
  for (const id of tree) {
    expect(restored.get(id)?.archived).toBe(false);
    const old = archived.find(row => row.id === id)!;
    expect(restored.get(id)?.revision).toBe(old.revision + 1);
    expect(restored.get(id)?.updatedAt).toBe(old.updatedAt);
  }
  expect(child).toMatchObject([{ kind: 'delta', value: { archived: false } }]);
  const operator = (await host.call('sessions.list', { projectId: 'project-notes' })).find(row => row.id === 'agent-operator');
  expect(operator?.archived).not.toBe(true);
  const values: HostSessionSummary[] = changes.flatMap(event => event.kind === 'upsert' ? [event.session] : []);
  expect(values.filter(row => row.id !== 'agent-parent').every(row => row.title !== 'Parent only')).toBe(true);
});

it('publishes cross-project descendants on their own list and cancels held descendant messages without copying parent metadata', async () => {
  const moved: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize(ctx) {
    const child = ctx.slice('sessions').get('agent-fixture-builder');
    if (child) child.projectId = 'project-notes';
  } };
  domains.push(moved);
  try {
    const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', scheduler, validate: createWireValidator() });
    const notes: SessionsListEvent[] = [];
    host.subscribe('sessions.list', { projectId: 'project-notes' }, { snapshot() {}, event: event => notes.push(event) });
    scheduler.advance(0);
    await host.call('sessions.send', { sessionId: 'agent-token-fixer', text: 'Must not start after archive', undoMs: 5000 }, { commandId: 'held-cascade' });
    await host.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-parent', title: 'No cascade yet', attributes: { mascot: 'fox' } });
    scheduler.advance(0);
    expect(notes).toEqual([]);
    await host.call('sessions.cancel', { sessionId: 'agent-parent', agents: true }, { commandId: 'stop-tree' });
    scheduler.advance(0);
    notes.length = 0;
    await host.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-parent', archived: true });
    scheduler.advance(0);
    expect(notes).toMatchObject([{ kind: 'upsert', session: { id: 'agent-fixture-builder', projectId: 'project-notes', archived: true, title: 'Fixture builder' } }]);
    scheduler.advance(5000);
    const child = (await host.call('sessions.list', { projectId: 'project-atlas' })).find(row => row.id === 'agent-token-fixer');
    expect(child).toMatchObject({ status: 'idle', archived: true });
    expect(child?.sending).toBeUndefined();
    expect(child?.attributes?.['app:minicode']).toBeUndefined();
  } finally { domains.splice(domains.indexOf(moved), 1); }
});
