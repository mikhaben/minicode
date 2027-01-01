import { requireOptionalNativeModule } from 'expo';
import { openLanSocket } from './lanSocket';

jest.mock('expo', () => ({ requireOptionalNativeModule: jest.fn() }));
const route = { host: 'atlas.local', port: 3784, certSha256: 'ab'.repeat(32) };
class NativeSocket {
  static last: NativeSocket;
  listeners: Record<string, (value?: unknown) => void> = {};
  connect = jest.fn(); sendText = jest.fn(); sendBinary = jest.fn(); delivered = jest.fn(); close = jest.fn();
  constructor() { NativeSocket.last = this; }
  addListener(name: string, listener: (value?: unknown) => void) { this.listeners[name] = listener; }
}
function open() {
  jest.mocked(requireOptionalNativeModule).mockReturnValue({ LanSocket: NativeSocket });
  const opened = openLanSocket(route, 'synthetic-token')!;
  const handlers = { onopen: jest.fn(), onmessage: jest.fn(), onclose: jest.fn(), onerror: jest.fn() };
  Object.assign(opened.socket, handlers);
  return { ...opened, handlers, native: NativeSocket.last };
}

test('a build without the native module has no local socket', () => {
  jest.mocked(requireOptionalNativeModule).mockReturnValue(null);
  expect(openLanSocket(route, 'synthetic-token')).toBeUndefined();
});
test('the local socket dials TLS with the saved certificate, the wire subprotocol and the device token', () => {
  const { url, native } = open();
  expect(url).toBe('wss://atlas.local:3784/ws');
  expect(native.connect).toHaveBeenCalledWith('wss://atlas.local:3784/ws', route.certSha256, 'minicode.1', 'synthetic-token');
});
test('frames pass in order both ways, binary as exact array buffers, and each one is released after its handler, throwing or not', () => {
  const { socket, handlers, native } = open();
  expect(() => socket.send('early')).toThrow('not open');
  native.listeners.open(); socket.send('text'); socket.send(new Uint8Array([1, 2]).buffer);
  expect(native.sendText).toHaveBeenCalledWith('text');
  expect(native.sendBinary).toHaveBeenCalledWith(new Uint8Array([1, 2]));
  const seen: unknown[] = [];
  handlers.onmessage.mockImplementation(({ data }: { data: string | ArrayBuffer }) => { expect(native.delivered).toHaveBeenCalledTimes(seen.length); seen.push(typeof data === 'string' ? data : [...new Uint8Array(data)]); });
  native.listeners.text('first'); native.listeners.binary(new Uint8Array([9, 3, 4, 9]).subarray(1, 3)); native.listeners.text('');
  expect(seen).toEqual(['first', [3, 4], '']);
  handlers.onmessage.mockImplementation(() => { throw new Error('handler'); });
  expect(() => native.listeners.text('x')).toThrow('handler');
  expect(native.delivered).toHaveBeenCalledTimes(4);
});
test('the peer close code arrives once, and nothing arrives after a local close', () => {
  const ended = open();
  ended.native.listeners.open(); ended.native.listeners.close({ code: 4410, reason: 'replaced' }); ended.native.listeners.close({ code: 1006, reason: '' });
  expect(ended.handlers.onclose.mock.calls).toEqual([[{ code: 4410, reason: 'replaced' }]]);
  expect(ended.socket.readyState).toBe(3);
  const closed = open();
  closed.socket.close(1000); closed.socket.close(1000);
  closed.native.listeners.open(); closed.native.listeners.text('late'); closed.native.listeners.close({ code: 1000, reason: '' });
  expect(closed.native.close.mock.calls).toEqual([[1000, '']]);
  for (const handler of Object.values(closed.handlers)) expect(handler).not.toHaveBeenCalled();
});
