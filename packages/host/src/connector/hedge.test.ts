import { expect, it, vi } from "vitest";
import type { ConnectInfo, ConnectRefusal } from "./connector";
import { flush, setup, welcome } from "./socket.testHelpers";

function deferred() {
  let resolve!: (info: ConnectInfo | ConnectRefusal) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<ConnectInfo | ConnectRefusal>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const info = { url: "wss://paired.test/ws", ticket: "fresh" };

it.each([0, 1])("only the first socket to open sends a hello: winner %s", async winner => {
  const state = setup();
  await flush();
  state.clock.advance(2_999); await flush();
  expect(state.sockets).toHaveLength(1);
  state.clock.advance(1); await flush();
  expect(state.dials.map(dial => dial.protocols[1])).toEqual(["ticket.ticket-1", "ticket.ticket-2"]);
  const won = state.sockets[winner], lost = state.sockets[1 - winner];
  const close = vi.spyOn(lost, "close");
  won.open();
  expect(close).toHaveBeenCalledWith(1000);
  expect(lost.sent).toEqual([]);
  lost.open(); lost.frame({ t: "welcome", ...welcome });
  expect(lost.sent).toEqual([]);
  expect(state.connector.status.kind).toBe("connecting");
  won.frame({ t: "welcome", ...welcome });
  expect(state.connector.status.kind).toBe("open");
  expect(won.frames().filter(frame => frame.t === "hello")).toHaveLength(1);
  won.drop(4410);
  expect(state.connector.status).toMatchObject({ kind: "failed", reason: "replaced" });
  state.connector.close();
});

it("a rejected first ticket leaves the second dial running without a drop or backoff", async () => {
  const a = deferred();
  const connectInfo = vi.fn().mockReturnValueOnce(a.promise).mockResolvedValue(info);
  const { connector, clock, sockets } = setup({ connectInfo });
  const statuses: string[] = [];
  connector.onStatus(status => statuses.push(status.kind));
  clock.advance(3_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  a.reject(new Error("ticket failed")); await flush();
  expect(statuses).toEqual([]);
  sockets[0].open(); sockets[0].frame({ t: "welcome", ...welcome });
  sockets[0].drop();
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, nextRetryAt: 3_250 });
  connector.close();
});

it.each(["ticket", "error", "close", "deadline"])("both dials must fail before one drop and backoff: %s", async failure => {
  const a = deferred(), b = deferred();
  const connectInfo = vi.fn().mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
  const { connector, clock, sockets } = setup({ connectInfo });
  const statuses: string[] = [];
  connector.onStatus(status => statuses.push(status.kind));
  if (failure !== "ticket") { a.resolve(info); await flush(); }
  clock.advance(3_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  if (failure !== "ticket") { b.resolve(info); await flush(); }
  if (failure === "ticket") { a.reject(new Error("A")); await flush(); }
  else if (failure === "error") sockets[0].onerror?.();
  else if (failure === "close") sockets[0].drop();
  else clock.advance(9_000);
  expect(statuses).toEqual([]);
  if (failure === "ticket") { b.reject(new Error("B")); await flush(); }
  else if (failure === "error") sockets[1].onerror?.();
  else if (failure === "close") sockets[1].drop();
  else clock.advance(3_000);
  expect(statuses).toEqual(["reconnecting"]);
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, nextRetryAt: clock.now + 250 });
  expect([...clock.tasks.values()].map(task => task.ms)).toEqual([250]);
  connector.close();
});

it("an early open cancels the hedge even while waiting for its welcome", async () => {
  const { connector, sockets, clock } = setup(); await flush();
  clock.advance(2_999); sockets[0].open();
  clock.advance(3_001); await flush();
  expect(sockets).toHaveLength(1);
  sockets[0].frame({ t: "welcome", ...welcome });
  expect(connector.status.kind).toBe("open"); connector.close();
});

it("going offline prevents the hedge from starting another ticket", async () => {
  const { connector, sockets, clock } = setup(); await flush();
  connector.setOnline(false);
  clock.advance(3_000); await flush();
  expect(sockets).toHaveLength(1);
  sockets[0].onerror?.();
  clock.advance(12_000); await flush();
  expect(sockets).toHaveLength(1);
  connector.setOnline(true); await flush();
  expect(sockets).toHaveLength(2);
  connector.close();
});

it.each(["suspend", "reconnect", "close"] as const)("%s abandons both sockets and their old hedge", async action => {
  const { connector, sockets, clock } = setup(); await flush();
  clock.advance(3_000); await flush();
  expect(sockets).toHaveLength(2);
  connector[action](); await flush();
  expect(sockets.slice(0, 2).map(socket => socket.readyState)).toEqual([3, 3]);
  for (const socket of sockets.slice(0, 2)) { socket.open(); socket.frame({ t: "welcome", ...welcome }); expect(socket.sent).toEqual([]); }
  if (action === "reconnect") {
    expect(sockets).toHaveLength(3);
    sockets[2].open(); sockets[2].frame({ t: "welcome", ...welcome });
    connector.suspend();
  }
  clock.advance(120_000); await flush();
  expect(sockets).toHaveLength(action === "reconnect" ? 3 : 2);
  connector.close();
});

it.each(["suspend", "reconnect", "close"] as const)("%s ignores outstanding tickets when they settle", async action => {
  const a = deferred(), b = deferred();
  const connectInfo = vi.fn().mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise).mockResolvedValue(info);
  const { connector, sockets, clock } = setup({ connectInfo });
  clock.advance(3_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  connector[action](); await flush();
  a.resolve(info); b.resolve({ reason: "unpaired", message: "stale refusal" }); await flush();
  expect(sockets).toHaveLength(action === "reconnect" ? 1 : 0);
  if (action === "reconnect") { sockets[0].open(); sockets[0].frame({ t: "welcome", ...welcome }); connector.suspend(); }
  clock.advance(120_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(action === "reconnect" ? 3 : 2);
  connector.close();
});

it("starts at most two tickets per round, including when the hedge fails first", async () => {
  const a = deferred(), b = deferred();
  const connectInfo = vi.fn().mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
  const { connector, clock } = setup({ connectInfo });
  clock.advance(3_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  b.reject(new Error("hedge failed")); await flush();
  clock.advance(6_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  expect(connector.status.kind).toBe("connecting");
  connector.close();
});

it("a ticket refusal fails the connector immediately and closes the competing socket", async () => {
  const a = deferred();
  const connectInfo = vi.fn().mockReturnValueOnce(a.promise).mockResolvedValue(info);
  const { connector, sockets, clock } = setup({ connectInfo });
  clock.advance(3_000); await flush();
  expect(sockets).toHaveLength(1);
  a.resolve({ reason: "unpaired", message: "No longer paired" }); await flush();
  expect(connector.status).toEqual({ kind: "failed", reason: "unpaired", message: "No longer paired" });
  expect(sockets[0].readyState).toBe(3);
  expect(sockets[0].sent).toEqual([]);
  clock.advance(120_000); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2); connector.close();
});
