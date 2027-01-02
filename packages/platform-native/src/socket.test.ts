import { requireOptionalNativeModule } from 'expo';
import { NativeEventEmitter, TurboModuleRegistry } from 'react-native';
import { openNativeSocket } from './socket';

jest.mock('expo', () => ({ requireOptionalNativeModule: jest.fn(() => null) }));
test('the native socket forwards ticket protocols and receives binary frames as arrays', () => {
  const original = globalThis.WebSocket;
  const socket = { binaryType: 'blob' };
  const constructor = jest.fn(() => socket); globalThis.WebSocket = constructor as unknown as typeof WebSocket;
  try {
    expect(openNativeSocket('wss://synthetic.test/ws', ['minicode.1', 'ticket.synthetic'])).toBe(socket);
    expect(constructor).toHaveBeenCalledWith('wss://synthetic.test/ws', ['minicode.1', 'ticket.synthetic']); expect(socket.binaryType).toBe('arraybuffer');
  } finally { globalThis.WebSocket = original; }
});
test('the native socket sends a direct dial\'s headers with the upgrade', () => {
  const original = globalThis.WebSocket;
  const constructor = jest.fn(() => ({ binaryType: 'blob' })); globalThis.WebSocket = constructor as unknown as typeof WebSocket;
  try {
    openNativeSocket('wss://synthetic.test/ws', ['minicode.1'], { Authorization: 'Bearer synthetic-token' });
    expect(constructor).toHaveBeenCalledWith('wss://synthetic.test/ws', ['minicode.1'], { headers: { Authorization: 'Bearer synthetic-token' } });
  } finally { globalThis.WebSocket = original; }
});

describe('on a build with the native text decoder', () => {
  const listeners: Record<string, ((event: Record<string, unknown>) => void)[]> = {};
  const native = { connect: jest.fn(), send: jest.fn(), sendBinary: jest.fn(), close: jest.fn(), addListener: jest.fn(), removeListeners: jest.fn() };
  const inflateBase64 = jest.fn((frame: string) => frame === btoa('\x03deflated') ? '{"t":"evt"}' : null);
  const emit = (event: string, body: Record<string, unknown>) => { for (const listener of [...listeners[event] ?? []]) listener(body); };
  function open(headers?: Record<string, string>) {
    const socket = openNativeSocket('wss://synthetic.test/ws', ['minicode.1'], headers);
    const handlers = { onopen: jest.fn(), onmessage: jest.fn(), onclose: jest.fn(), onerror: jest.fn() };
    Object.assign(socket, handlers);
    return { socket, handlers, id: native.connect.mock.calls.at(-1)![3] as number };
  }
  beforeEach(() => {
    jest.clearAllMocks();
    for (const event of Object.keys(listeners)) delete listeners[event];
    jest.mocked(requireOptionalNativeModule).mockReturnValue({ inflateBase64 });
    jest.spyOn(TurboModuleRegistry, 'get').mockReturnValue(native);
    jest.spyOn(NativeEventEmitter.prototype, 'addListener').mockImplementation((event: string, listener: (body: never) => void) => {
      const entry = listener as (event: Record<string, unknown>) => void;
      (listeners[event] ??= []).push(entry);
      return { remove: () => { listeners[event] = listeners[event]!.filter(known => known !== entry); } } as never;
    });
  });
  afterEach(() => { jest.restoreAllMocks(); jest.mocked(requireOptionalNativeModule).mockReturnValue(null); });

  test('a deflated frame arrives as its text, and any other binary frame as its exact bytes', () => {
    const { handlers, id } = open({ Authorization: 'Bearer synthetic-token' });
    expect(native.connect).toHaveBeenCalledWith('wss://synthetic.test/ws', ['minicode.1'], { headers: { Authorization: 'Bearer synthetic-token' } }, id);
    emit('websocketMessage', { id, type: 'text', data: 'early' });
    emit('websocketOpen', { id });
    emit('websocketMessage', { id, type: 'text', data: '{"t":"welcome"}' });
    emit('websocketMessage', { id, type: 'binary', data: btoa('\x03deflated') });
    emit('websocketMessage', { id, type: 'binary', data: btoa('\x01\xff\x00') });
    const seen = handlers.onmessage.mock.calls.map(([{ data }]) => typeof data === 'string' ? data : [...new Uint8Array(data)]);
    expect(seen).toEqual(['{"t":"welcome"}', '{"t":"evt"}', [1, 255, 0]]);
  });

  test('two sockets never see each other\'s events', () => {
    const first = open(), second = open();
    expect(first.id).not.toBe(second.id);
    emit('websocketOpen', { id: second.id });
    emit('websocketClosed', { id: first.id, code: 4410, reason: 'replaced' });
    expect(first.handlers.onopen).not.toHaveBeenCalled();
    expect(first.handlers.onclose).toHaveBeenCalledWith({ code: 4410, reason: 'replaced' });
    expect(second.handlers.onclose).not.toHaveBeenCalled();
    expect(second.socket.readyState).toBe(1);
  });

  test('a failed dial reports its error, then an abnormal close with the system\'s reason', () => {
    const { socket, handlers, id } = open();
    emit('websocketFailed', { id, message: 'Host unreachable' });
    expect(handlers.onerror.mock.invocationCallOrder[0]).toBeLessThan(handlers.onclose.mock.invocationCallOrder[0]!);
    expect(handlers.onclose).toHaveBeenCalledWith({ code: 1006, reason: 'Host unreachable' });
    expect(socket.readyState).toBe(3);
  });

  test('sends go out as they are, a close is sent once, and nothing arrives after it', () => {
    const { socket, handlers, id } = open();
    expect(() => socket.send('early')).toThrow('not open');
    emit('websocketOpen', { id });
    socket.send('{"t":"req"}');
    socket.send(new Uint8Array([1, 255, 0]).buffer);
    expect(native.send).toHaveBeenCalledWith('{"t":"req"}', id);
    expect(native.sendBinary).toHaveBeenCalledWith(btoa('\x01\xff\x00'), id);
    socket.close(1000); socket.close(1000);
    expect(native.close.mock.calls).toEqual([[1000, '', id]]);
    emit('websocketMessage', { id, type: 'text', data: 'late' });
    emit('websocketClosed', { id, code: 1000, reason: null });
    expect(handlers.onmessage).not.toHaveBeenCalled();
    expect(handlers.onclose).not.toHaveBeenCalled();
    expect(Object.values(listeners).flat()).toEqual([]);
  });
});
