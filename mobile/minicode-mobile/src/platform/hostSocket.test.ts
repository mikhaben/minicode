import { openNativeSocket } from './hostSocket';

test('RN socket receives URL and protocols without Origin and exposes arraybuffer payloads', () => {
  const original = globalThis.WebSocket;
  const socket = { binaryType: 'blob' };
  const construct = jest.fn(() => socket);
  globalThis.WebSocket = construct as unknown as typeof WebSocket;
  try {
    expect(openNativeSocket('wss://host.example/ws', ['minicode.1', 'ticket.abc'])).toBe(socket);
    expect(construct).toHaveBeenCalledWith('wss://host.example/ws', ['minicode.1', 'ticket.abc']);
    expect(socket.binaryType).toBe('arraybuffer');
  } finally { globalThis.WebSocket = original; }
});
