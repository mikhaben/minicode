import 'expo';
import '../app/runtime';
import { act, renderHook } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';
import { useBackendSetting } from './settings';
import { disposeMachineData } from './sourceData';

afterEach(() => disposeMachineData());

// Root D13, R08 (part 2 F1.2). Defect: a screen that attaches a machine's settings while the machine
// is still connecting never reads or writes `models.lastUsed` there.
test('settings attached while a machine connects are read and written once it opens', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  serveDemo(source);
  expect(source.status.kind).toBe('connecting');
  const { result } = await renderHook(() => useBackendSetting('models.lastUsed', MOCK_MACHINE));
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
  expect(source.status.kind).toBe('open');
  await act(async () => { result.current[1]({ harness: 'codex', model: 'codex:gpt-5.4', settingsByHarness: {} }); });
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
  expect((await source.call('settings.get', { keys: ['models.lastUsed'] })).values).toEqual([{ key: 'models.lastUsed', value: { harness: 'codex', model: 'codex:gpt-5.4', settingsByHarness: {} } }]);
  expect(result.current[0]).toEqual({ harness: 'codex', model: 'codex:gpt-5.4', settingsByHarness: {} });
});
