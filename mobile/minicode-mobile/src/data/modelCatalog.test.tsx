import 'expo';
import '../app/runtime';
import { act, render, screen } from '@testing-library/react-native';
import { Text } from 'react-native';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostModelCatalog } from '@minicode/protocol';
import { forgetProjectCatalogs, readProjectCatalog, useModelCatalog } from './modelCatalog';
import { useProjectModels } from '../chat/ComposerMeta';
import { retained } from '../app/types';
import { DEMO } from '../testing/chat';
import { serveMachines } from '../testing/machines';

afterEach(() => forgetProjectCatalogs());

function CatalogState({ machine }: { machine: string }) {
  const { state } = useModelCatalog(machine);
  return <Text>{state.kind === 'error' ? state.message : state.kind === 'loading' ? 'Loading models' : 'Models'}</Text>;
}

// Defect: a page for a machine that cannot answer spins forever or calls it anyway.
test("a disconnected machine's catalog explains why models cannot load", async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const calls: string[] = [];
  const recorded = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => { calls.push(method); return source.call(method, params, options); }) as HostDataSource['call'],
  });
  Object.defineProperty(recorded, 'status', { get: () => ({ kind: 'failed', reason: 'disconnected', message: 'Fixture machine is disconnected' }) });
  serveMachines({ [DEMO]: recorded });
  await render(<CatalogState machine={DEMO} />);
  expect(screen.getByText('Fixture machine is disconnected')).toBeOnTheScreen();
  expect(screen.queryByText('Loading models')).not.toBeOnTheScreen();
  expect(calls).toEqual([]);
});

test('discovery refusals in answered catalogs do not become a whole-catalog error', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const message = 'Model discovery unavailable';
  const call: HostDataSource['call'] = async (method, params, options) => {
    if (method !== 'models.list') return source.call(method, params, options);
    const [harness] = (params as { harnesses: string[] }).harnesses;
    return { models: {}, errors: { [harness!]: message } } as never;
  };
  serveMachines({ [DEMO]: Object.create(source, { call: { value: call } }) as HostDataSource });
  await render(<CatalogState machine={DEMO} />);
  await act(async () => { scheduler.advance(0); await readProjectCatalog(DEMO); });
  expect(screen.getByText('Models')).toBeOnTheScreen();
  expect(screen.queryByText(message)).not.toBeOnTheScreen();
});

// Defect: a catalog read goes to another machine, or the previous machine's late answer labels the current one.
test("machine catalog reads use their machine's env and discard old-machine answers", async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const pending = new Map<string | undefined, ((catalog: HostModelCatalog) => void)[]>();
  const held = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => method === 'models.list'
      ? new Promise(resolve => { pending.set(options?.env, [...pending.get(options?.env) ?? [], resolve]); }) : source.call(method, params, options)) as HostDataSource['call'],
  });
  serveMachines({ atlas: held, borealis: held });
  function Names({ env }: { env: string }) {
    const { state } = useModelCatalog(env);
    return <Text>{retained(state)?.models.claude[0].name ?? 'Loading'}</Text>;
  }
  const catalog = await source.call('models.list', {});
  const named = (name: string): HostModelCatalog => ({ ...catalog, models: { ...catalog.models, claude: catalog.models.claude.map(model => ({ ...model, name })) } });
  const view = await render(<Names env="atlas" />);
  await act(async () => { scheduler.advance(0); });
  await view.rerender(<Names env="borealis" />);
  await act(async () => { scheduler.advance(0); });
  await act(async () => {
    pending.get('borealis')!.forEach(resolve => resolve(named('Borealis catalog')));
    pending.get('atlas')!.forEach(resolve => resolve(named('Atlas catalog')));
  });
  expect(screen.getByText('Borealis catalog')).toBeOnTheScreen();
  expect(screen.queryByText('Atlas catalog')).not.toBeOnTheScreen();
});

// Owner 2026-10-12. Defects: a chat names its model and effort only once its own catalog read
// answers, although the project's catalog was read when the machine connected; or a catalog read
// for one machine's project names another machine's.
test("a chat's catalog is the project's last read one at once, per machine", async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const catalog = await source.call('models.list', {});
  let hold = false;
  const held = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => method !== 'models.list' ? source.call(method, params, options)
      : hold ? new Promise(() => {}) : Promise.resolve(catalog)) as HostDataSource['call'],
  });
  serveMachines({ atlas: held, borealis: held });
  await act(async () => {
    const read = readProjectCatalog('atlas', 'project-atlas'); scheduler.advance(0); await read;
  });
  hold = true;
  function Name({ env }: { env: string }) {
    return <Text>{useProjectModels('project-atlas', env)?.models.claude[0].name ?? 'Loading'}</Text>;
  }
  const view = await render(<Name env="atlas" />);
  expect(screen.getByText('Claude Opus 5.5')).toBeOnTheScreen();
  await view.rerender(<Name env="borealis" />);
  expect(screen.getByText('Loading')).toBeOnTheScreen();
});
