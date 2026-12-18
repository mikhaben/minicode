import { PROTOCOL_GENERATION } from "@minicode/protocol";
import { startTestDaemon, DAEMON_WAIT } from "./daemon.ts";

export async function probeOrigin(daemon: Awaited<ReturnType<typeof startTestDaemon>>, origin = "http://localhost:1420") {
  const ticket = await daemon.mintTicket();
  const NativeSocket = WebSocket as unknown as new (url: string, options: { protocols: string[]; headers: Record<string, string> }) => WebSocket;
  const socket = new NativeSocket(`ws://127.0.0.1:${daemon.port}/ws`, { protocols: ["minicode.1", `ticket.${ticket}`], headers: { Origin: origin } });
  try {
    await new Promise<void>((yes, no) => {
      const timer = setTimeout(() => no(new Error("Origin probe exceeded daemon handshake bound")), DAEMON_WAIT);
      socket.onopen = () => socket.send(JSON.stringify({ t: "hello", protocol: PROTOCOL_GENERATION, client: { id: "origin-probe", name: "Origin probe", kind: "cli" }, features: [] }));
      socket.onmessage = event => { clearTimeout(timer); const frame = JSON.parse(String(event.data)); frame.t === "welcome" ? yes() : no(new Error(JSON.stringify(frame))); };
      socket.onerror = () => { clearTimeout(timer); no(new Error("Node WebSocket Origin upgrade refused")); };
    });
  } finally { socket.close(); }
}

