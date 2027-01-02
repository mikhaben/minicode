import { requireOptionalNativeModule } from 'expo';
import type { OpenedSocket, SocketLike } from '@minicode/host/connector';
import type { LanRoute } from '@minicode/protocol';

type NativeEvents = { open: () => void; text: (data: string) => void; binary: (data: Uint8Array) => void; close: (event: { code: number; reason: string }) => void };
type NativeLanSocket = {
  addListener<Name extends keyof NativeEvents>(event: Name, listener: NativeEvents[Name]): unknown;
  connect(url: string, certSha256: string, subprotocol: string, token: string): void;
  sendText(data: string): void;
  sendBinary(data: Uint8Array): void;
  delivered(): void;
  close(code: number, reason: string): void;
};
export type LanSocketFactory = (route: LanRoute, token: string) => OpenedSocket | undefined;

export const openLanSocket: LanSocketFactory = ({ host, port, certSha256 }, token) => {
  const module = requireOptionalNativeModule<{ LanSocket: new () => NativeLanSocket }>('LanSocket');
  if (!module) return undefined;
  const native = new module.LanSocket();
  let readyState = 0;
  const socket: SocketLike = {
    binaryType: 'arraybuffer', onopen: null, onmessage: null, onclose: null, onerror: null,
    get readyState() { return readyState; },
    send(data) {
      if (readyState !== 1) throw new Error('The local socket is not open');
      if (typeof data === 'string') native.sendText(data); else native.sendBinary(new Uint8Array(data));
    },
    close(code = 1000, reason = '') {
      if (readyState === 3) return;
      readyState = 3;
      native.close(code, reason);
    },
  };
  const receive = (data: string | ArrayBuffer) => {
    if (readyState !== 1) return;
    try { socket.onmessage?.({ data }); } finally { native.delivered(); }
  };
  native.addListener('open', () => {
    if (readyState !== 0) return;
    readyState = 1;
    socket.onopen?.();
  });
  native.addListener('text', receive);
  native.addListener('binary', bytes => receive(new Uint8Array(bytes).buffer));
  native.addListener('close', event => {
    if (readyState === 3) return;
    readyState = 3;
    socket.onclose?.(event);
  });
  const url = `wss://${host}:${port}/ws`;
  native.connect(url, certSha256, 'minicode.1', token);
  return { url, socket };
};
