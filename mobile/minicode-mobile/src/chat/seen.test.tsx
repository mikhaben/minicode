import 'expo';
import '../app/runtime';
import { AppState } from 'react-native';
import { act } from '@testing-library/react-native';
import { type HostDataSource } from '@minicode/host';
import { createConnector, type SocketLike } from '@minicode/host/connector';
import { createManualScheduler } from '@minicode/host/mock';
import { METHOD_ATTRS, PROTOCOL_GENERATION, TOPIC_ATTRS, type Welcome } from '@minicode/protocol';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync } from '../data/prefs';
import { launchChat } from '../testing/chatWorld';
import { settle } from '../testing/home';
import { swipeBack } from '../testing/navigation';
import { serveDemo } from '../testing/machines';

class Socket implements SocketLike {
  binaryType = 'arraybuffer' as const;
  readyState = 0;
  onopen: SocketLike['onopen'] = null;
  onmessage: SocketLike['onmessage'] = null;
  onclose: SocketLike['onclose'] = null;
  onerror: SocketLike['onerror'] = null;
  sent: Record<string, unknown>[] = [];
  send(data: string | ArrayBuffer) { if (typeof data === 'string') this.sent.push(JSON.parse(data) as Record<string, unknown>); }
  close() { this.readyState = 3; this.onclose?.({ code: 1006, reason: 'dropped' }); }
  frame(value: unknown) { this.onmessage?.({ data: JSON.stringify(value) }); }
  open() { this.readyState = 1; this.onopen?.(); }
}
const welcome: Welcome = { protocol: PROTOCOL_GENERATION, bootId: 'boot', environmentId: 'local', namespace: 'dev', build: 'test', methods: Object.keys(METHOD_ATTRS), topics: Object.keys(TOPIC_ATTRS), capabilities: [] };
const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

test('opening and leaving a loaded chat while reconnecting never sends a delayed seen mark', async () => {
  const world = await launchChat();
  await world.openChat('session-3');
  await swipeBack(); await settle(world.scheduler);
  const clock = createManualScheduler();
  const sockets: Socket[] = [];
  const connector = createConnector({
    openSocket: () => { const socket = new Socket(); sockets.push(socket); return socket; },
    connectInfo: async () => ({ url: 'wss://paired.test/ws', ticket: 'test' }),
    client: { id: 'phone', name: 'Phone', kind: 'mobile', app: 'minicode' }, features: [], random: () => 1,
    scheduler: { ...clock, clearTimeout: handle => { if (typeof handle === 'function') handle(); } },
  });
  async function open() {
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
    const socket = sockets[sockets.length - 1]!;
    socket.open(); socket.frame({ t: 'welcome', ...welcome });
    return socket;
  }
  const source: HostDataSource = Object.assign(Object.create(world.host) as HostDataSource, {
    call: ((method, params, options) => method === 'sessions.markSeen' ? connector.call(method, params, options) : world.host.call(method, params, options)) as HostDataSource['call'],
    onStatus: connector.onStatus,
  });
  Object.defineProperty(source, 'status', { get: () => connector.status });
  try {
    const first = await open();
    await act(async () => { serveDemo(source); first.close(); });
    expect(connector.status.kind).toBe('reconnecting');
    await world.openChat('session-3');
    await swipeBack(); await settle(world.scheduler);
    await act(async () => { clock.advance(250); });
    let next!: Socket;
    await act(async () => { next = await open(); });
    expect(next.sent.filter(frame => frame.method === 'sessions.markSeen')).toEqual([]);
    await world.openChat('session-3');
    expect(next.sent.filter(frame => frame.method === 'sessions.markSeen')).toHaveLength(1);
    const request = next.sent.find(frame => frame.method === 'sessions.markSeen')!;
    next.frame({ t: 'res', id: request.id, ok: { seenAt: 1000 } });
  } finally { await act(async () => { serveDemo(world.host); connector.close(); }); }
});

test('opening and leaving a chat while backgrounded does not mark it seen', async () => {
  const world = await launchChat();
  Object.defineProperty(AppState, 'currentState', { value: 'background', configurable: true, writable: true });
  await world.openChat('session-3');
  await swipeBack(); await settle(world.scheduler);
  expect(world.called('sessions.markSeen')).toHaveLength(0);
});
