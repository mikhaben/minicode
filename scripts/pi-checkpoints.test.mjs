import assert from 'node:assert/strict';
import test from 'node:test';
import register from '../backend/crates/core/integrations/src/pi/assets/minicode-checkpoints.ts';

test('Pi checkpoints each edit and write on both sides of execution when a UI is available', async () => {
  const handlers = new Map();
  register({ on: (name, handler) => handlers.set(name, handler) });
  for (const type of ['tool_call', 'tool_result']) {
    for (const toolName of ['read', 'edit', 'write']) {
      for (const hasUI of [true, false]) {
        const event = { type, toolName, toolCallId: 'example' };
        const requests = [];
        await handlers.get(type)(event, { hasUI, ui: { input: (name, text) => requests.push([name, JSON.parse(text)]) } });
        assert.deepEqual(requests, hasUI && toolName !== 'read' ? [['minicode.checkpoint', { phase: type, event }]] : []);
      }
    }
  }
});
