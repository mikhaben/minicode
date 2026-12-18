import { vi } from "vitest";
import { METHOD_ATTRS, PROTOCOL_GENERATION, TOPIC_ATTRS } from "@minicode/protocol";
import type { Welcome } from "@minicode/protocol";
import { createConnector } from "./index";
import type { ConnectorOptions, SocketLike } from "./index";

export class FakeSocket implements SocketLike {
  binaryType = "arraybuffer" as const;
  readyState = 0;
  onopen: SocketLike["onopen"] = null;
  onmessage: SocketLike["onmessage"] = null;
  onclose: SocketLike["onclose"] = null;
  onerror: SocketLike["onerror"] = null;
  sent: (string | ArrayBuffer)[] = [];
  send(data: string | ArrayBuffer) { this.sent.push(data); }
  close() { this.readyState = 3; this.onclose?.({ code: 1000, reason: "closed" }); }
  open() { this.readyState = 1; this.onopen?.(); }
  frame(frame: unknown) { this.onmessage?.({ data: JSON.stringify(frame) }); }
  frames() { return this.sent.filter((data): data is string => typeof data === "string").map(data => JSON.parse(data) as Record<string, unknown>); }
  drop(code = 1006) { this.readyState = 3; this.onclose?.({ code, reason: "dropped" }); }
}

export class Clock {
  now = 0;
  tasks = new Map<number, { at: number; fn: () => void; ms: number }>();
  next = 0;
  scheduler = {
    now: () => this.now,
    setTimeout: (fn: () => void, ms: number) => { const id = ++this.next; this.tasks.set(id, { at: this.now + ms, fn, ms }); return id; },
    clearTimeout: (handle: unknown) => { this.tasks.delete(handle as number); },
  };
  advance(ms = 0) {
    const end = this.now + ms;
    while (true) {
      const ready = [...this.tasks].filter(([, task]) => task.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!ready) break;
      this.tasks.delete(ready[0]); this.now = ready[1].at; ready[1].fn();
    }
    this.now = end;
  }
  /** The process sleeps `ms`: no timer runs meanwhile, and every one that came due runs late on waking. */
  freeze(ms: number) {
    this.now += ms;
    while (true) {
      const ready = [...this.tasks].filter(([, task]) => task.at <= this.now).sort((a, b) => a[1].at - b[1].at)[0];
      if (!ready) break;
      this.tasks.delete(ready[0]); ready[1].fn();
    }
  }
}

// Browsers throw "Illegal invocation" when a timer runs with a `this` other than the global object.
export function stubBrowserTimers() {
  const realSetTimeout = globalThis.setTimeout, realClearTimeout = globalThis.clearTimeout;
  const check = (self: unknown) => { if (self !== undefined && self !== globalThis) throw new TypeError("Illegal invocation"); };
  vi.stubGlobal("setTimeout", function (this: unknown, fn: () => void, ms: number) { check(this); return realSetTimeout(fn, ms); });
  vi.stubGlobal("clearTimeout", function (this: unknown, handle: number) { check(this); realClearTimeout(handle); });
}

export const welcome: Welcome = { protocol: PROTOCOL_GENERATION, bootId: "boot", environmentId: "local", namespace: "dev", build: "test", methods: Object.keys(METHOD_ATTRS), topics: Object.keys(TOPIC_ATTRS), capabilities: ["gateway-stream-v1"] };
export const flush = async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); };
export function setup(overrides: Partial<ConnectorOptions> = {}) {
  const sockets: FakeSocket[] = [];
  const dials: { url: string; protocols: string[]; headers?: Record<string, string> }[] = [];
  const clock = new Clock();
  let ticket = 0;
  const connector = createConnector({
    openSocket: (url, protocols, headers) => { dials.push(headers === undefined ? { url, protocols } : { url, protocols, headers }); const socket = new FakeSocket(); sockets.push(socket); return socket; },
    connectInfo: async () => ({ url: "wss://paired.test/ws", ticket: `ticket-${++ticket}` }),
    client: { id: "main:nonce", name: "Minicode", kind: "desktop", app: "minicode" },
    features: ["binary", "terminal-v1", "gateway-stream-v1"], scheduler: clock.scheduler, random: () => 1, ...overrides,
  });
  async function open(frame = welcome) { await flush(); const socket = sockets[sockets.length - 1]; socket.open(); socket.frame({ t: "welcome", ...frame }); return socket; }
  return { connector, sockets, dials, clock, open };
}
