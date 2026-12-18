import { expect, it } from "vitest";
import { Clock, flush, setup } from "./socket.testHelpers";

it("reports ticket and socket wait from connector creation", async () => {
  const clock = new Clock(); clock.now = 5_000;
  let ticket!: (info: { url: string; ticket: string }) => void;
  const { connector, open } = setup({ scheduler: clock.scheduler, connectInfo: () => new Promise(resolve => { ticket = resolve; }) });
  clock.advance(1_000);
  ticket({ url: "wss://paired.test/ws", ticket: "once" }); await flush();
  clock.advance(500);
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 1, waitedMs: 1_500 });
  connector.close();
});

it.each([true, false])("keeps failed rounds and backoff in the episode, racing=%s", async racing => {
  const { connector, clock, sockets, open } = setup({ hedgeAfterMs: racing ? 3_000 : 20_000 });
  const first = await open();
  clock.advance(1_000); first.drop();
  clock.advance(250); await flush();
  clock.advance(3_000); await flush();
  clock.advance(9_000);
  if (racing) sockets.at(-1)!.drop();
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: racing ? "disconnected" : "open_timeout" } });
  clock.advance(500);
  const recovered = await open();
  expect(recovered.frames()[0].dial).toEqual({ attempt: racing ? 3 : 2, waitedMs: 12_750 });
  clock.advance(1_000); recovered.drop();
  clock.advance(1_000);
  const next = await open();
  expect(next.frames()[0].dial).toEqual({ attempt: 1, waitedMs: 1_000 });
  connector.close();
});

it("explicit reconnect measures from the call, not from the next dial or creation", async () => {
  const { connector, clock, open } = setup();
  await open(); clock.advance(2_000);
  connector.reconnect(); await flush();
  clock.advance(750);
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 1, waitedMs: 750 });
  connector.close();
});

it.each(["suspend", "offline", "offline-suspend", "initial-offline"])("a waiting resume starts a new episode after %s", async pause => {
  const { connector, clock, sockets, open } = setup({ online: pause !== "initial-offline" });
  await flush();
  if (pause === "suspend") connector.suspend();
  else if (pause !== "initial-offline") {
    connector.setOnline(false); sockets[0].drop();
    if (pause === "offline-suspend") { connector.suspend(); connector.setOnline(true); }
  }
  clock.advance(30_000);
  if (pause === "suspend" || pause === "offline-suspend") connector.wake();
  else connector.setOnline(true);
  await flush(); clock.advance(500);
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 1, waitedMs: 500 });
  connector.close();
});

it("an ordinary wake and a rejected ticket keep the current episode", async () => {
  let tickets = 0;
  const { connector, clock, open } = setup({ connectInfo: async () => {
    if (++tickets === 1) throw new Error("Ticket unavailable");
    return { url: "wss://paired.test/ws", ticket: "once" };
  } });
  await flush(); clock.advance(100);
  connector.wake(); await flush(); clock.advance(200);
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 2, waitedMs: 300 });
  connector.close();
});

it("a welcome timeout continues the episode until a welcome arrives", async () => {
  const { connector, clock, sockets, open } = setup(); await flush();
  sockets[0].open();
  clock.advance(10_000); clock.advance(250);
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 2, waitedMs: 10_250 });
  connector.close();
});

it("network return after a dial the offline report abandoned starts a new episode", async () => {
  const { connector, clock, open } = setup(); await flush();
  clock.advance(1_000); connector.setOnline(false);
  clock.advance(500); connector.setOnline(true);
  clock.advance(500);
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 1, waitedMs: 500 });
  connector.close();
});

// Defect: a dial in flight when the device went offline kept its socket and ticket request, so the
// network's return waited out their 12 s deadlines (t3code interrupts establishment on offline,
// packages/client-runtime/src/connection/supervisor.ts:572-583).
it("an offline report abandons a dial in flight, and the network's return redials at once", async () => {
  const { connector, clock, sockets, open } = setup(); await flush();
  connector.setOnline(false);
  expect(sockets[0].readyState).toBe(3);
  clock.advance(30_000); await flush();
  expect(sockets).toHaveLength(1);
  connector.setOnline(true);
  await open();
  expect(sockets).toHaveLength(2);
  expect(connector.status.kind).toBe("open");
  connector.close();
});

// Defect: a dial that started before the device changed networks (Wi-Fi to cellular, a VPN's route,
// a desktop waking from sleep) held the connection until its 12 s deadline, because a wake left a
// dial in flight alone (orca abandons a dial older than 2 s on a network or foreground nudge,
// mobile/src/transport/rpc-stale-dial.ts).
it("a path change replaces a dial older than 2 s and keeps its attempt count", async () => {
  const { connector, clock, sockets } = setup({ hedgeAfterMs: 60_000 }); await flush();
  sockets[0].drop();
  clock.advance(250); await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1 });
  expect(sockets).toHaveLength(2);
  clock.advance(1_999);
  connector.wake({ probeMs: 3_000 }); await flush();
  expect(sockets).toHaveLength(2);
  clock.advance(1);
  connector.wake({ probeMs: 3_000 }); await flush();
  expect(sockets[1].readyState).toBe(3);
  expect(sockets).toHaveLength(3);
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1 });
  connector.wake(); await flush();
  expect(sockets).toHaveLength(3);
  connector.close();
});

it.each([0, 1])("counts both raced tickets even when socket %s wins", async winner => {
  const { connector, clock, sockets } = setup(); await flush();
  clock.advance(3_000); await flush();
  sockets[winner].open();
  expect(sockets[winner].frames()[0].dial).toEqual({ attempt: 2, waitedMs: 3_000 });
  expect(sockets[1 - winner].sent).toEqual([]);
  connector.close();
});

it.each([[1.6, 2], [-10, 0]])("reports a non-negative rounded wait for elapsed=%s", async (elapsed, waitedMs) => {
  const { connector, clock, open } = setup();
  clock.now = elapsed;
  const socket = await open();
  expect(socket.frames()[0].dial).toEqual({ attempt: 1, waitedMs });
  connector.close();
});

// Defect: an abandoned dial's ticket request kept running up to its 12 s deadline beside the
// replacement's, costing a request and a minted ticket on the daemon each time.
it.each(["path change", "offline", "suspend", "close"] as const)("abandoning a dial on %s aborts its ticket request", async cause => {
  const signals: AbortSignal[] = [];
  const { connector, clock } = setup({ connectInfo: signal => { signals.push(signal); return new Promise(() => {}); } });
  await flush();
  clock.advance(2_000);
  if (cause === "path change") connector.wake({ probeMs: 3_000 });
  else if (cause === "offline") connector.setOnline(false);
  else connector[cause]();
  await flush();
  expect(signals[0].aborted).toBe(true);
  if (cause === "path change") expect(signals.slice(1).map(signal => signal.aborted)).toEqual([false]);
  connector.close();
});
