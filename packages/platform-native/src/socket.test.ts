import { openNativeSocket } from './socket';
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
