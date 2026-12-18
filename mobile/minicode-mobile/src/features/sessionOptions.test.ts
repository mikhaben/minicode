import type { HostModelCatalog } from '@minicode/protocol';
import { configureHost } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { createParams, effortSetting, selectSettings, settingsFor } from './sessionOptions';
import { ClientCommands, draftKey } from '../data/commands';

const catalog: HostModelCatalog = { errors: {}, models: {
  a: [{ harness: 'a', id: 'same', name: 'A', settings: [{ id: 'mode', label: 'Mode', kind: 'toggle', value: 'off', options: [{ value: 'off', label: 'Off' }, { value: 'on', label: 'On' }] }, { id: 'future', label: 'Future', kind: 'unknown', value: 'opaque', options: [{ value: 'opaque', label: 'Opaque' }] }] }],
  b: [{ harness: 'b', id: 'same', name: 'B' }],
} };

// Root D29: switching models keeps a setting the new model offers. Defects: a value the model refuses
// sent anyway, the other harness's settings carried over, or an unknown setting sent.
test("a model's settings keep the values it offers and fall back to its own otherwise", () => {
  expect(settingsFor(catalog.models.a[0]!, { mode: 'on', future: 'opaque' })).toEqual({ mode: 'on' });
  expect(settingsFor(catalog.models.a[0]!, { mode: 'invalid', other: 'x' })).toEqual({ mode: 'off' });
  expect(settingsFor(catalog.models.b[0]!, { mode: 'on' })).toEqual({});
});

// D24. Defects: an empty attachment list or an absent note sent as fields the daemon must ignore.
test('the first message carries only what the draft holds', () => {
  const config = { harness: 'a', model: 'same', modelSettings: {}, runtimeMode: 'supervised' };
  expect(createParams({ projectId: 'p', config, worktreeCwd: '/p', text: 'Hi', attachments: [] }))
    .toEqual({ projectId: 'p', harness: 'a', model: 'same', modelSettings: {}, runtimeMode: 'supervised', worktreeCwd: '/p', initialMessage: { text: 'Hi' } });
  expect(createParams({ projectId: 'p', config, worktreeCwd: '/w', autoWorktreeBranch: 'mc/abcd1234', text: '', attachments: [{ blobId: 'b', name: 'a.png', mimeType: 'image/png', kind: 'image', size: 1 }], noteCard: { id: 'n', slug: 'n', title: 'N', body: 'B' } }))
    .toMatchObject({ autoWorktreeBranch: 'mc/abcd1234', initialMessage: { text: '', attachments: [{ blobId: 'b' }], presentation: { noteCard: { id: 'n' } } } });
});

test('draft objectives reach session creation normalized and disappear when cleared', () => {
  configureHost(createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }));
  const client = new ClientCommands();
  const key = draftKey('machine', { projectId: 'p' });
  client.setObjectives(key, ['\u0085# Goal\r\nkeep context\u2003', 'Protect the cache']);
  const params = () => createParams({ projectId: 'p', config: { harness: 'a', model: 'same', modelSettings: {}, runtimeMode: 'supervised' },
    worktreeCwd: '/p', text: 'Start', attachments: [], objectives: client.getSnapshot().drafts.get(key)?.objectives });
  expect(params().objectives).toEqual(['# Goal\nkeep context', 'Protect the cache']);
  client.setObjectives(key, []);
  expect(params()).not.toHaveProperty('objectives');
});

// Review L3, desktop `modelEffortSetting`. Defects: a service tier (or any select without an effort
// id) named as the effort in the New chats row, or the tier dropped from the options sheet.
test('only an effort-id select is the effort; other selects stay in the options sheet', () => {
  const tier = { id: 'serviceTier', label: 'Service Tier', kind: 'select' as const, value: 'default', options: [{ value: 'default', label: 'Standard' }, { value: 'fast', label: 'Fast' }] };
  const tierOnly: HostModelCatalog = { errors: {}, models: { codex: [{ harness: 'codex', id: 'codex:tier', name: 'Tier only', settings: [tier] }] } };
  const model = tierOnly.models.codex![0]!;
  expect(effortSetting(model)).toBeUndefined();
  expect(selectSettings(model).map(setting => setting.id)).toEqual(['serviceTier']);
});
