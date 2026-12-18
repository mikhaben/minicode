import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { AgentModel } from '@minicode/protocol';
import { settleSheets } from '@minicode/modals/testing';
import { MotionProvider } from '../motion/MotionProvider';
import { SheetsProvider } from './SheetsHost';
import { openSheet } from './sheetContext';

const option = (value: string, label: string) => ({ value, label });
const CODEX: AgentModel = { harness: 'codex', id: 'codex:gpt-6', name: 'GPT-6', settings: [
  { id: 'serviceTier', label: 'Service Tier', kind: 'select', value: 'default', options: [option('default', 'Standard'), option('fast', 'Fast')] },
  { id: 'reasoningEffort', label: 'Reasoning', kind: 'select', value: 'medium', options: [option('low', 'Low'), option('medium', 'Medium'), option('high', 'High')] },
] };
const OPENCODE: AgentModel = { harness: 'opencode', id: 'opencode:glm', name: 'GLM', settings: [
  { id: 'variant', label: 'Variant', kind: 'select', value: 'default', options: [option('default', 'Default'), option('high', 'High')] },
  { id: 'agent', label: 'Agent', kind: 'select', value: 'build', options: [option('build', 'Build'), option('plan', 'Plan')] },
] };

async function open(model: AgentModel, settings: Record<string, string> = {}) {
  const changes: Record<string, string>[] = [];
  await render(<MotionProvider><SheetsProvider>{null}</SheetsProvider></MotionProvider>);
  let done: Promise<unknown> = Promise.resolve();
  await act(async () => { done = openSheet('effort', { model, settings, onChange: next => { changes.push(next); } }); });
  await act(async () => { for (let frame = 0; frame < 3; frame++) await new Promise(resolve => setTimeout(resolve, 0)); });
  await act(async () => { settleSheets(); });
  return { changes, done: () => done };
}

test('the options sheet lists every select, effort first, and a tier pick keeps the effort', async () => {
  const { changes } = await open(CODEX, { reasoningEffort: 'high' });
  expect(screen.getByRole('header', { name: 'Reasoning' })).toBeOnTheScreen();
  expect(screen.getByRole('header', { name: 'Service Tier' })).toBeOnTheScreen();
  const radios = screen.getAllByRole('radio').map(radio => radio.props.accessibilityLabel ?? '');
  expect(radios.slice(0, 3)).toEqual([expect.stringMatching(/^Low/), expect.stringMatching(/^Medium/), expect.stringMatching(/^High/)]);
  expect(screen.getByRole('radio', { name: /^High/ })).toBeChecked();
  expect(screen.getByRole('radio', { name: /^Standard/ })).toBeChecked();
  await fireEvent.press(screen.getByRole('radio', { name: /^Fast/ }));
  expect(changes.at(-1)).toEqual({ serviceTier: 'fast', reasoningEffort: 'high' });
});

test('Astra presents raw Codex efforts as names and sends the original value', async () => {
  const { changes } = await open({ harness: 'codex', id: 'codex:gpt-6.3-astra', name: 'GPT-6.3-Astra', settings: [
    { id: 'reasoningEffort', label: 'Reasoning', kind: 'select', value: 'high', options: [
      option('high', 'High'), option('ultra', 'ultra'), option('persistent', 'persistent'), option('future', 'custom label'),
    ] },
  ] });
  expect(screen.getByText('Ultra')).toBeOnTheScreen();
  expect(screen.getByText('custom label')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: /^Persistent/ }));
  expect(changes.at(-1)).toEqual({ reasoningEffort: 'persistent' });
});

test("OpenCode's agent never shows in the options sheet", async () => {
  await open(OPENCODE);
  expect(screen.getByRole('header', { name: 'Variant' })).toBeOnTheScreen();
  expect(screen.queryByRole('radio', { name: /^Build/ })).not.toBeOnTheScreen();
  expect(screen.queryByRole('header', { name: 'Agent' })).not.toBeOnTheScreen();
});
