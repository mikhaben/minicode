import 'expo';
import '../app/runtime';
import { MODEL_SEARCH_FROM } from '@minicode/core';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { AgentModel, HostModelCatalog } from '@minicode/protocol';
import { settleSheets } from '@minicode/modals/testing';
import { pump } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { readProjectCatalog } from '../data/modelCatalog';
import { MotionProvider } from '../motion/MotionProvider';
import { modelKey } from '../features/sessionOptions';
import { SheetsProvider } from './SheetsHost';
import { openSheet } from './sheetContext';
import App from '../../App';

/** Claude lists one model past the threshold, Codex one short of it. */
function catalogOf(demo: HostModelCatalog): HostModelCatalog {
  const named = (harness: 'claude' | 'codex', count: number): AgentModel[] => Array.from({ length: count }, (_, index) => ({
    ...demo.models[harness]![0]!, id: `${harness}:model-${index + 1}`, name: `${harness === 'claude' ? 'Claude' : 'GPT'} Model ${index + 1}`,
  }));
  return { ...demo, models: { ...demo.models, claude: named('claude', MODEL_SEARCH_FROM + 1), codex: named('codex', MODEL_SEARCH_FROM - 1) } };
}

beforeEach(async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const call: HostDataSource['call'] = async (method, params, options) => {
    const result = method === 'models.list' ? await source.call('models.list', { projectId: (params as { projectId?: string }).projectId }, options) : await source.call(method, params, options);
    return (method === 'models.list' ? catalogOf(result as HostModelCatalog) : result) as never;
  };
  const served: HostDataSource = { ...source, call };
  Object.defineProperty(served, 'status', { get: () => source.status });
  serveDemo(served);
  const catalog = readProjectCatalog('mock-local', 'project-minicode');
  scheduler.advance(0);
  await catalog;
});

// Owner 2026-10-12 (shot 05), threshold 2026-10-29. Defects: a long list without search, a search field under the
// threshold, a case-sensitive match, the chosen model's check lost under a filter, or no word when
// nothing matches.
test('a CLI with at least the threshold of models gets a case-insensitive search that keeps the check', async () => {
  await render(<MotionProvider><SheetsProvider>{null}</SheetsProvider></MotionProvider>);
  const selected = modelKey({ harness: 'claude', id: 'claude:model-12' });
  await act(async () => { void openSheet('model', { projectId: 'project-minicode', machine: 'mock-local', selected }); });
  await act(async () => { for (let frame = 0; frame < 3; frame++) await new Promise(resolve => setTimeout(resolve, 0)); });
  await act(async () => { settleSheets(); });
  expect(await screen.findByRole('radio', { name: 'Claude Model 16, claude' })).toBeOnTheScreen();

  await fireEvent.changeText(screen.getByLabelText('Search models'), '  model 1');
  expect(screen.queryByRole('radio', { name: 'Claude Model 2, claude' })).not.toBeOnTheScreen();
  expect(screen.getAllByRole('radio', { name: /^Claude Model 1\d?, claude$/ })).toHaveLength(8);
  expect(screen.getByRole('radio', { name: 'Claude Model 12, claude' })).toBeChecked();

  await fireEvent.changeText(screen.getByLabelText('Search models'), 'Opus');
  expect(screen.getByText('No models match “Opus”')).toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  expect(screen.queryByLabelText('Search models')).not.toBeOnTheScreen();
  expect(screen.getAllByRole('radio', { name: /, codex$/ })).toHaveLength(MODEL_SEARCH_FROM - 1);
});

// Owner 2026-10-14 (shots IMG_2666, 9.51.08). Defects: no Favorites on the phone, or Favorites
// that aren't the machine's `models.favorites`; Pi's models as one flat list instead of under their
// providers in the daemon's order; a CLI the machine hides still offered; a star that stays on the phone.
test('opens a favorite on Favorites, groups Pi by provider, hides hidden CLIs and stars on the machine', async () => {
  const pi = (id: string, name: string, provider: { id: string; name: string }): AgentModel => ({ id: `pi:${id}`, harness: 'pi', name, nativeId: id, provider });
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const call: HostDataSource['call'] = async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method !== 'models.list') return result as never;
    const catalog = result as HostModelCatalog;
    return { ...catalog, models: { ...catalog.models, pi: [
      pi('openai-codex/gpt-6-astra', 'GPT-6 Astra', { id: 'openai-codex', name: 'OpenAI Codex' }),
      pi('openrouter/aion-3.5', 'AionLabs: Aion 3.5', { id: 'openrouter', name: 'OpenRouter' }),
      pi('openai-codex/gpt-6-luna', 'GPT-6 Luna', { id: 'openai-codex', name: 'OpenAI Codex' }),
    ] } } as never;
  };
  const served: HostDataSource = { ...source, call };
  Object.defineProperty(served, 'status', { get: () => source.status });
  await source.call('settings.set', { key: 'models.favorites', value: [{ harness: 'pi', model: 'pi:openrouter/aion-3.5' }] });
  await source.call('settings.set', { key: 'models.pickerHidden', value: ['codex'] });
  serveDemo(served);

  // The app holds the machine's settings, as it does from launch.
  await render(<App />);
  await pump(scheduler);
  const selected = modelKey({ harness: 'pi', id: 'pi:openrouter/aion-3.5' });
  await act(async () => { void openSheet('model', { projectId: 'project-minicode', machine: 'mock-local', selected }); });
  await pump(scheduler);
  await act(async () => { settleSheets(); });

  expect(await screen.findByRole('radio', { name: 'Favorites' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'AionLabs: Aion 3.5, pi' })).toBeChecked();
  expect(screen.queryByRole('radio', { name: 'Codex' })).not.toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('radio', { name: 'Pi' }));
  expect(screen.getAllByRole('header').map(header => header.props.children).slice(-3)).toEqual(['Model', 'OpenAI Codex', 'OpenRouter']);
  expect(screen.getAllByRole('radio', { name: /, pi$/ }).map(row => row.props.accessibilityLabel)).toEqual(['GPT-6 Astra, pi', 'GPT-6 Luna, pi', 'AionLabs: Aion 3.5, pi']);

  await fireEvent.press(screen.getByRole('button', { name: 'Add GPT-6 Luna to favorites' }));
  await pump(scheduler);
  expect((await source.call('settings.get', { keys: ['models.favorites'] })).values).toEqual([{ key: 'models.favorites', value: [
    { harness: 'pi', model: 'pi:openrouter/aion-3.5' }, { harness: 'pi', model: 'pi:openai-codex/gpt-6-luna' },
  ] }]);
});

test('a failed harness is absent until its next catalog arrives on the open picker', async () => {
  const message = "Antigravity isn't signed in on this machine.";
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  let recover = false;
  let changes: SubscriptionHandlers<'models.changed'> | undefined;
  const call: HostDataSource['call'] = async (method, params, options) => {
    if (method === 'models.list') {
      const { harnesses } = params as { harnesses: string[] };
      if (harnesses.includes('antigravity') && !recover) {
        return { ...await source.call('models.list', { harnesses: ['antigravity'] }), errors: { antigravity: message } } as never;
      }
      if (harnesses.includes('pi')) return { models: {}, errors: {} } as never;
    }
    return source.call(method, params, options);
  };
  const subscribe: HostDataSource['subscribe'] = (topic, params, handlers, options) => {
    if (topic === 'models.changed') changes = handlers as SubscriptionHandlers<'models.changed'>;
    return source.subscribe(topic, params, handlers, options);
  };
  serveDemo(Object.create(source, { call: { value: call }, subscribe: { value: subscribe } }) as HostDataSource);
  const ready = readProjectCatalog('mock-local', 'project-minicode');
  scheduler.advance(0);
  await ready;
  await render(<MotionProvider><SheetsProvider>{null}</SheetsProvider></MotionProvider>);
  const selected = modelKey({ harness: 'claude', id: 'claude:opus-5-5' });
  await act(async () => { void openSheet('model', { projectId: 'project-minicode', machine: 'mock-local', selected }); });
  await pump(scheduler);
  await act(async () => { settleSheets(); });
  expect(await screen.findByRole('radio', { name: 'Claude Opus 5.5, claude' })).toBeOnTheScreen();
  expect(screen.queryByText(message)).not.toBeOnTheScreen();
  expect(screen.queryByRole('radio', { name: 'Pi' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('radio', { name: 'Antigravity' })).not.toBeOnTheScreen();
  recover = true;
  await act(async () => changes!.event({ harnesses: ['antigravity'] }, '1'));
  await pump(scheduler);
  expect(screen.queryByText(message)).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Antigravity' }));
  expect(screen.getByRole('radio', { name: /Gemini.*antigravity/ })).toBeOnTheScreen();
});
