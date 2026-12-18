import { act, render } from '@testing-library/react-native';
import { Linking } from 'react-native';
import App from '../../App';

jest.mock('react', () => {
  const actual = jest.requireActual('react');
  // Jest ESM execution requires VM modules: https://jestjs.io/docs/ecmascript-modules.
  return { ...actual, lazy: () => actual.lazy(async () => jest.requireMock('../demo/DemoApp')) };
});
jest.mock('../live/LiveApp', () => {
  const { Text } = jest.requireActual('react-native');
  return { InstalledApp: () => <Text>Installed live</Text> };
});
jest.mock('../demo/DemoApp', () => {
  const { Text } = jest.requireActual('react-native');
  return { __esModule: true, default: ({ link }: { link?: string }) => <Text>{link ? new URL(link).searchParams.get('scenario') : 'Missing scenario'}</Text> };
});

test('the demo root accepts a delegated hot link without relying on the process initial URL', async () => {
  jest.spyOn(Linking, 'getInitialURL').mockResolvedValue(null);
  const { Root } = jest.requireActual<typeof import('./Root')>('./Root');
  const view = await render(<Root devLink="minibot://dev?scenario=offline" />);
  expect(view.getByText('Desk Mac is offline')).toBeOnTheScreen();
  await view.unmount();
});

afterEach(() => jest.restoreAllMocks());

test('a hot dev scenario link passes the requested scenario across the lazy demo boundary', async () => {
  const listeners = new Set<(event: { url: string }) => void>();
  jest.spyOn(Linking, 'getInitialURL').mockResolvedValue(null);
  jest.spyOn(Linking, 'addEventListener').mockImplementation((_name, listener) => { listeners.add(listener); return { remove() { listeners.delete(listener); } } as ReturnType<typeof Linking.addEventListener>; });
  const view = await render(<App />);
  expect(view.getByText('Installed live')).toBeOnTheScreen();
  await act(async () => { for (const listener of listeners) listener({ url: 'minibot://dev?scenario=offline' }); });
  expect(await view.findByText('offline')).toBeOnTheScreen();
  await view.unmount();
});
