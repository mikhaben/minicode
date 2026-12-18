import type { SocketFactory, SocketLike } from '@minicode/host/connector';

type HeaderSocket = new (url: string, protocols: string[], options?: { headers: Record<string, string> }) => SocketLike;

export const openNativeSocket: SocketFactory = (url, protocols, headers) => {
  const NativeSocket = WebSocket as unknown as HeaderSocket;
  const socket = headers ? new NativeSocket(url, protocols, { headers }) : new NativeSocket(url, protocols);
  socket.binaryType = 'arraybuffer';
  return socket;
};
