import { requireOptionalNativeModule } from 'expo';
import { NativeEventEmitter, TurboModuleRegistry, type TurboModule } from 'react-native';
import type { SocketFactory, SocketLike } from '@minicode/host/connector';
import { base64 } from './files';

type HeaderSocket = new (url: string, protocols: string[], options?: { headers: Record<string, string> }) => SocketLike;
type WireText = { inflateBase64(frame: string): string | null };
type NativeWebSockets = TurboModule & {
  connect(url: string, protocols: string[], options: { headers: Record<string, string> }, socketId: number): void;
  send(text: string, socketId: number): void;
  sendBinary(data: string, socketId: number): void;
  close(code: number, reason: string, socketId: number): void;
  addListener(event: string): void;
  removeListeners(count: number): void;
};

const FIRST_INFLATING_SOCKET_ID = 1_000_000_000;
const ABNORMAL_CLOSURE = 1006;
let nextSocketId = FIRST_INFLATING_SOCKET_ID;

function bytesOf(data: string): ArrayBuffer {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);
  return bytes.buffer;
}

function openInflatingSocket(wire: WireText, native: NativeWebSockets, url: string, protocols: string[], headers: Record<string, string>): SocketLike {
  const id = nextSocketId++;
  const events = new NativeEventEmitter(native);
  let readyState = 0;
  const socket: SocketLike = {
    binaryType: 'arraybuffer', onopen: null, onmessage: null, onclose: null, onerror: null,
    get readyState() { return readyState; },
    send(data) {
      if (readyState !== 1) throw new Error('The socket is not open');
      if (typeof data === 'string') native.send(data, id); else native.sendBinary(base64(new Uint8Array(data)), id);
    },
    close(code = 1000, reason = '') {
      if (readyState === 3) return;
      end();
      native.close(code, reason, id);
    },
  };
  const subscriptions = [
    events.addListener('websocketOpen', (event: { id: number }) => {
      if (event.id !== id || readyState !== 0) return;
      readyState = 1;
      socket.onopen?.();
    }),
    events.addListener('websocketMessage', (event: { id: number; type: string; data: string }) => {
      if (event.id !== id || readyState !== 1) return;
      socket.onmessage?.({ data: event.type === 'binary' ? wire.inflateBase64(event.data) ?? bytesOf(event.data) : event.data });
    }),
    events.addListener('websocketClosed', (event: { id: number; code: number; reason: string | null }) => {
      if (event.id !== id) return;
      end();
      socket.onclose?.({ code: event.code, reason: event.reason ?? '' });
    }),
    events.addListener('websocketFailed', (event: { id: number; message: string }) => {
      if (event.id !== id) return;
      end();
      socket.onerror?.();
      socket.onclose?.({ code: ABNORMAL_CLOSURE, reason: event.message });
    }),
  ];
  function end() {
    readyState = 3;
    for (const subscription of subscriptions) subscription.remove();
  }
  native.connect(url, protocols, { headers }, id);
  return socket;
}

export const openNativeSocket: SocketFactory = (url, protocols, headers) => {
  const wire = requireOptionalNativeModule<WireText>('WireText');
  const native = wire && TurboModuleRegistry.get<NativeWebSockets>('WebSocketModule');
  if (wire && native) return openInflatingSocket(wire, native, url, protocols, headers ?? {});
  const NativeSocket = WebSocket as unknown as HeaderSocket;
  const socket = headers ? new NativeSocket(url, protocols, { headers }) : new NativeSocket(url, protocols);
  socket.binaryType = 'arraybuffer';
  return socket;
};
