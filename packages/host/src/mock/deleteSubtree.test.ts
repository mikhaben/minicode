import { expect, it } from 'vitest';
import { createMockHost, createManualScheduler } from './index';
import { createWireValidator } from './validate.testHelpers';

it('deleting an attached parent also deletes its grandchild, leaving its own parent intact', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', scheduler, validate: createWireValidator() }); scheduler.advance(0);
  await host.call('sessions.delete', { sessionId: 'agent-token-fixer', projectId: 'project-atlas' }); scheduler.advance(0);
  const rows = await host.call('sessions.list', { projectId: 'project-atlas' });
  expect(rows.find(row => row.id === 'agent-fixture-builder')).toBeUndefined();
  expect(rows.some(row => row.id === 'agent-parent')).toBe(true);
  expect(rows.some(row => row.id === 'agent-docs-updater')).toBe(true);
});

it('deletes the attached subtree rather than detaching descendants', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', scheduler, validate: createWireValidator() });
  const members = ['agent-parent', 'agent-token-fixer', 'agent-fixture-builder', 'agent-docs-updater', 'agent-test-writer'];
  const ended: string[] = [];
  const held = members.map(sessionId => host.subscribe('session', { sessionId }, { snapshot() {}, event() {}, end(reason) { if (reason === 'not_found') ended.push(sessionId); } }));
  scheduler.advance(0);
  try {
    await host.call('sessions.delete', { projectId: 'project-atlas', sessionId: 'agent-parent' }); scheduler.advance(0);
    const rows = await host.call('sessions.list', { projectId: 'project-atlas' });
    expect(rows.filter(row => members.includes(row.id))).toEqual([]);
    expect(ended.sort()).toEqual([...members].sort());
    expect(rows.some(row => row.id === 'agent-wake')).toBe(true);
  } finally { for (const lease of held) lease.close(); }
});
