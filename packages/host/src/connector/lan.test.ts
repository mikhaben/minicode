import { expect, it, vi } from "vitest";
import type { LanOptions } from "./connector";
import { lanRoute } from "./lan";
import { FakeSocket, flush, setup, welcome } from "./socket.testHelpers";

const route = { host: "atlas.local", port: 3784, certSha256: "ab".repeat(32) };
const direct = () => ({ url: "wss://paired.test/ws", token: "device-token" });
const upgraded = { ...welcome, capabilities: [...welcome.capabilities, "device-upgrade-v1"] };
const hellos = (sockets: FakeSocket[]) => sockets.flatMap(socket => socket.frames().filter(frame => frame.t === "hello"));

async function lanSetup(overrides: Partial<LanOptions> = {}) {
  const lanSockets: FakeSocket[] = [];
  const learned = vi.fn();
  const lan: LanOptions = {
    open: () => { const socket = new FakeSocket(); lanSockets.push(socket); return { url: "wss://atlas.local:3784/ws", socket }; },
    learned, headStartMs: 150, deadlineMs: 3_000, ...overrides,
  };
  const state = setup({ direct, lan, expectEnvironmentId: "local" });
  const statuses: string[] = [];
  state.connector.onStatus(status => statuses.push(status.kind));
  await flush();
  const advance = async (ms: number) => { state.clock.advance(ms); await flush(); };
  return { ...state, lanSockets, learned, statuses, advance };
}
type State = Awaited<ReturnType<typeof lanSetup>>;
function accept(socket: FakeSocket, frame: unknown = upgraded) { socket.open(); socket.frame({ t: "welcome", ...frame as object }); }

it("a local link that is accepted within its head start never dials the saved origin", async () => {
  const s = await lanSetup();
  accept(s.lanSockets[0]);
  await s.advance(5_000);
  expect(s.connector.status.kind).toBe("open");
  expect(s.sockets).toHaveLength(0);
  expect(s.lanSockets[0].frames()[0]).toMatchObject({ t: "hello", dial: { attempt: 1, waitedMs: 0 } });
  s.connector.close();
});

it("a silent local address delays the saved dial by its head start only and never gets a hello", async () => {
  const s = await lanSetup();
  await s.advance(149);
  expect(s.sockets).toHaveLength(0);
  await s.advance(1);
  accept(s.sockets[0]);
  expect(s.connector.status.kind).toBe("open");
  expect(s.lanSockets[0].readyState).toBe(3);
  s.lanSockets[0].open(); s.lanSockets[0].frame({ t: "welcome", ...upgraded });
  expect(hellos(s.lanSockets)).toEqual([]);
  expect(s.sockets[0].frames()[0]).toMatchObject({ t: "hello", dial: { attempt: 1 } });
  s.connector.close();
});

it.each(["refused", "unavailable", "throws"])("a local dial that is %s starts the saved dial at once with the device token", async failure => {
  const s = await lanSetup(failure === "unavailable" ? { open: () => undefined } : failure === "throws" ? { open: () => { throw new Error("no module"); } } : {});
  if (failure === "refused") { s.lanSockets[0].drop(); await flush(); }
  expect(s.clock.now).toBe(0);
  expect(s.dials).toEqual([{ url: "wss://paired.test/ws", protocols: ["minicode.1"], headers: { Authorization: "Bearer device-token" } }]);
  await s.advance(150);
  expect(s.sockets).toHaveLength(1);
  s.connector.close();
});

const refusals: [string, (s: State) => void | Promise<void>][] = [
  ["stalls", s => s.advance(2_850)],
  ["closes 1006", s => s.lanSockets[0].drop()],
  ["closes 4400", s => s.lanSockets[0].drop(4400)],
  ["closes 4401", s => s.lanSockets[0].drop(4401)],
  ["closes 4410", s => s.lanSockets[0].drop(4410)],
  ["closes 4426", s => s.lanSockets[0].drop(4426)],
  ["says revoked", s => s.lanSockets[0].frame({ t: "bye", reason: "revoked", message: "no", supported: [1] })],
  ["is another machine", s => s.lanSockets[0].frame({ t: "welcome", ...upgraded, environmentId: "other" })],
  ["speaks another protocol", s => s.lanSockets[0].frame({ t: "welcome", ...upgraded, protocol: welcome.protocol + 1 })],
  ["sends garbage", s => s.lanSockets[0].onmessage?.({ data: "not json" })],
];
it.each(refusals)("a local socket that opens and then %s hands over to the waiting saved socket", async (_, refuse) => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  await s.advance(150);
  s.sockets[0].open();
  expect(s.sockets[0].sent).toEqual([]);
  await refuse(s);
  expect(s.lanSockets[0].readyState).toBe(3);
  expect(hellos(s.sockets)).toHaveLength(1);
  s.sockets[0].frame({ t: "welcome", ...upgraded });
  expect(s.statuses).toEqual(["open"]);
  s.sockets[0].drop();
  await s.advance(250);
  expect(s.dials.map(dial => dial.protocols)).toEqual([["minicode.1"], ["minicode.1"]]);
  s.connector.close();
});

it("a failed saved dial waits for the local one, and only the failure of both backs off, naming the saved error", async () => {
  const s = await lanSetup();
  await s.advance(150);
  s.sockets[0].onerror?.();
  expect(s.statuses).toEqual([]);
  await s.advance(2_850);
  expect(s.connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, lastError: { message: "Socket error" } });
  expect([...s.clock.tasks.values()].map(task => task.ms)).toEqual([250]);
  s.connector.close();
});

it("a machine that wakes up while the saved origin stays unreachable is reached on a later backoff round", async () => {
  const s = await lanSetup();
  for (let round = 1; round <= 4; round++) {
    expect(s.lanSockets).toHaveLength(round);
    s.lanSockets[round - 1].drop(); await flush();
    s.sockets[round - 1].onerror?.(); await flush();
    expect(s.connector.status).toMatchObject({ kind: "reconnecting", attempt: round });
    await s.advance(Math.min(250 * 2 ** (round - 1), 5_000));
  }
  accept(s.lanSockets[4]);
  expect(s.connector.status.kind).toBe("open");
  expect(s.lanSockets[4].frames()[0]).toMatchObject({ dial: { attempt: 5 } });
  s.connector.close();
});

it("a local link that drops before it is stable yields the next round to the saved origin, then returns to local", async () => {
  const s = await lanSetup();
  accept(s.lanSockets[0]);
  await s.advance(1_000);
  s.lanSockets[0].drop();
  await s.advance(250);
  expect([s.lanSockets.length, s.sockets.length]).toEqual([1, 1]);
  s.sockets[0].onerror?.();
  await s.advance(500);
  expect([s.lanSockets.length, s.sockets.length]).toEqual([2, 1]);
  s.connector.close();
});

it("a saved origin that hangs after an unstable local link gives local its turn with the hedge", async () => {
  const s = await lanSetup();
  accept(s.lanSockets[0]);
  s.lanSockets[0].drop();
  await s.advance(250);
  await s.advance(3_000);
  expect(s.lanSockets).toHaveLength(2);
  accept(s.lanSockets[1]);
  expect(s.connector.status.kind).toBe("open");
  expect(s.sockets.every(socket => socket.readyState === 3)).toBe(true);
  expect(hellos(s.sockets)).toEqual([]);
  s.connector.close();
});

it.each(["stable link", "reconnect"])("local goes first again after a %s", async reason => {
  const s = await lanSetup();
  accept(s.lanSockets[0]);
  if (reason === "reconnect") s.connector.reconnect();
  else {
    for (let waited = 0; waited < 60_000; waited += 5_000) { await s.advance(5_000); s.lanSockets[0].frame({ t: "res", id: 0, ok: null }); }
    s.lanSockets[0].drop();
  }
  await s.advance(250);
  expect(s.lanSockets).toHaveLength(2);
  s.connector.close();
});

it.each(["close", "bye"])("a revocation by %s on an accepted local link is final", async ending => {
  const s = await lanSetup();
  accept(s.lanSockets[0]);
  if (ending === "close") s.lanSockets[0].drop(4401);
  else s.lanSockets[0].frame({ t: "bye", reason: "revoked", message: "Device revoked", supported: [1] });
  expect(s.connector.status).toMatchObject({ kind: "failed", reason: "unpaired" });
  await s.advance(60_000);
  expect([s.lanSockets.length, s.sockets.length]).toEqual([1, 0]);
});

it("a stalled local hello that lands late evicts the saved link once, and the saved origin takes the id back", async () => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  await s.advance(3_000);
  accept(s.sockets[0]);
  s.sockets[0].drop(4410);
  expect(s.connector.status).toMatchObject({ kind: "reconnecting" });
  await s.advance(250);
  expect(s.lanSockets).toHaveLength(1);
  accept(s.sockets[1]);
  s.sockets[1].drop(4410);
  expect(s.connector.status).toMatchObject({ kind: "failed", reason: "replaced" });
});

it.each(["local", "saved"])("a command queued while both paths dial is sent once, on the accepted %s link", async winner => {
  const s = await lanSetup();
  const call = s.connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "once" }).catch(() => {});
  s.lanSockets[0].open();
  await s.advance(150);
  s.sockets[0].open();
  if (winner === "local") s.lanSockets[0].frame({ t: "welcome", ...upgraded });
  else { s.lanSockets[0].drop(); s.sockets[0].frame({ t: "welcome", ...upgraded }); }
  const sent = (sockets: FakeSocket[]) => sockets.flatMap(socket => socket.frames().filter(frame => frame.commandId === "once")).length;
  expect([sent(s.lanSockets), sent(s.sockets)]).toEqual(winner === "local" ? [1, 0] : [0, 1]);
  s.connector.close(); await call;
});

it.each(["suspend", "reconnect", "close", "offline"] as const)("%s abandons both paths and their late answers", async action => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  await s.advance(150);
  if (action === "offline") s.connector.setOnline(false); else s.connector[action]();
  expect([s.lanSockets[0].readyState, s.sockets[0].readyState]).toEqual([3, 3]);
  s.lanSockets[0].frame({ t: "welcome", ...upgraded }); accept(s.sockets[0]);
  expect(s.connector.status.kind).not.toBe("open");
  await s.advance(0);
  expect(s.lanSockets).toHaveLength(action === "reconnect" ? 2 : 1);
  s.connector.close();
});

it("a resume after a suspended local hello tries local first", async () => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  s.connector.suspend();
  s.connector.wake(); await flush();
  expect([s.lanSockets.length, s.sockets.length]).toEqual([2, 0]);
  s.connector.close();
});

it("a path change right after the local hello keeps that socket, still within its three seconds", async () => {
  const s = await lanSetup();
  await s.advance(2_300);
  s.lanSockets[0].open();
  s.connector.wake({ probeMs: 3_000 }); await flush();
  expect([s.lanSockets.length, s.lanSockets[0].readyState]).toEqual([1, 1]);
  await s.advance(699);
  expect(s.lanSockets[0].readyState).toBe(1);
  await s.advance(1);
  expect(s.lanSockets[0].readyState).toBe(3);
  await s.advance(150);
  accept(s.sockets[1]);
  expect(s.connector.status.kind).toBe("open");
  expect([...hellos(s.lanSockets), ...hellos(s.sockets)]).toHaveLength(2);
  s.connector.close();
});

it("a path change keeps a just-opened saved socket that waits behind the local hello", async () => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  await s.advance(2_300);
  s.sockets[0].open();
  s.connector.wake({ probeMs: 3_000 }); await flush();
  await s.advance(700);
  expect(s.sockets).toHaveLength(1);
  s.sockets[0].frame({ t: "welcome", ...upgraded });
  expect(s.connector.status.kind).toBe("open");
  s.connector.close();
});

it("a path change restarts a silent local dial left alone by a failed saved one", async () => {
  const s = await lanSetup();
  await s.advance(150);
  s.sockets[0].onerror?.();
  await s.advance(1_850);
  s.connector.wake({ probeMs: 3_000 }); await flush();
  expect(s.lanSockets.map(socket => socket.readyState)).toEqual([3, 0]);
  s.connector.close();
});

it("only an accepted welcome from the saved origin teaches or clears the route", async () => {
  const s = await lanSetup();
  accept(s.lanSockets[0], { ...upgraded, lan: { ...route, host: "evil.local" } });
  expect(s.learned).not.toHaveBeenCalled();
  s.lanSockets[0].drop();
  await s.advance(250);
  accept(s.sockets[0], { ...upgraded, lan: route });
  expect(s.learned.mock.calls).toEqual([[route]]);
  s.sockets[0].drop();
  await s.advance(1_000);
  s.lanSockets[1]?.drop(); await flush();
  accept(s.sockets[1], { ...upgraded, lan: { ...route, port: 0 } });
  expect(s.learned.mock.calls).toEqual([[route], [undefined]]);
  s.connector.close();
  const other = await lanSetup();
  await other.advance(150);
  accept(other.sockets[0], { ...upgraded, environmentId: "other", lan: route });
  expect(other.connector.status).toMatchObject({ kind: "failed", reason: "environment_mismatch" });
  expect(other.learned).not.toHaveBeenCalled();
});

it.each([
  ["atlas.local", true], ["Mishas-Mac-2.local", true], ["10.0.0.4", true], ["172.16.3.1", true], ["172.31.255.255", true], ["192.168.1.20", true],
  ["atlas", false], ["a.b.local", false], ["-a.local", false], ["atlas.local.evil.com", false], ["8.8.8.8", false], ["172.32.0.1", false], ["100.64.0.1", false],
  ["127.0.0.1", false], ["192.168.1.256", false], ["192.168.1", false], ["fe80::1", false], ["atlas.local/x", false], ["atlas.local\n", false],
])("a local route to %s is accepted: %s", (host, accepted) => {
  expect(lanRoute({ ...route, host })).toEqual(accepted ? { ...route, host } : undefined);
});

it.each([null, "x", {}, { ...route, port: 1.5 }, { ...route, port: 65_536 }, { ...route, certSha256: "AB".repeat(32) }, { ...route, certSha256: "ab" }])("a malformed local route %# is dropped", value => {
  expect(lanRoute(value)).toBeUndefined();
});

const permitted = { ...upgraded, capabilities: [...upgraded.capabilities, "lan-enabled-v1"].sort() };
it.each([
  ["permitted without a route", permitted, []],
  ["permitted with a malformed route", { ...permitted, lan: { ...route, host: "evil.example.com" } }, []],
  ["permitted with a route", { ...permitted, lan: route }, [[route]]],
  ["off", upgraded, [[undefined]]],
  ["off with an empty route", { ...upgraded, lan: null }, [[undefined]]],
])("a saved welcome that says local access is %s teaches exactly that", async (_, frame, calls) => {
  const s = await lanSetup();
  await s.advance(150);
  accept(s.sockets[0], frame);
  expect(s.learned.mock.calls).toEqual(calls);
  s.connector.close();
});

it.each([[250, 3_250], [2_900, 5_900]])("a saved socket waiting behind a local hello keeps the deadline a path change at %i ms gave it", async (changedAt, due) => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  await s.advance(150);
  if (changedAt > 2_000) await s.advance(changedAt - 1_000 - 150);
  s.sockets[0].open();
  await s.advance(changedAt - s.clock.now);
  s.connector.wake({ probeMs: 3_000 });
  await s.advance(3_000 - s.clock.now);
  expect(hellos(s.sockets)).toHaveLength(1);
  await s.advance(due - 1 - s.clock.now);
  expect(s.sockets[0].readyState).toBe(1);
  await s.advance(1);
  expect(s.sockets[0].readyState).toBe(3);
  expect(s.connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "welcome_timeout" } });
  s.connector.close();
});

it("the deadline of a waiting saved socket never ends the local link that won", async () => {
  const s = await lanSetup();
  s.lanSockets[0].open();
  await s.advance(150);
  s.sockets[0].open();
  s.connector.wake({ probeMs: 3_000 });
  s.lanSockets[0].frame({ t: "welcome", ...upgraded });
  await s.advance(5_000);
  expect(s.connector.status.kind).toBe("open");
  expect(s.lanSockets[0].readyState).toBe(1);
  s.connector.close();
});

async function returned(from: "local" | "saved" = "local") {
  const s = await lanSetup();
  const first = from === "local" ? s.lanSockets[0] : s.sockets;
  if (from === "saved") await s.advance(150);
  const old = Array.isArray(first) ? first[0] : first;
  accept(old);
  s.connector.suspend();
  await s.advance(5_000);
  s.connector.wake({ probeMs: 3_000, replaceAfterMs: 150 });
  return { ...s, old, locals: s.lanSockets.length, saves: s.sockets.length };
}
const fresh = (s: Awaited<ReturnType<typeof returned>>) => [s.lanSockets.length - s.locals, s.sockets.length - s.saves];

it.each(["local", "saved"] as const)("a brief return over a dead %s link replaces it locally and sends a held command once", async from => {
  const s = await returned(from);
  const call = s.connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "once" });
  await s.advance(150);
  expect(fresh(s)).toEqual([1, 0]);
  const next = s.lanSockets.at(-1)!;
  next.open();
  s.old.frame({ t: "bye", reason: "replaced", message: "Newer hello", supported: [] });
  next.frame({ t: "welcome", ...upgraded });
  const sent = [...s.lanSockets, ...s.sockets].flatMap(socket => socket.frames().filter(frame => frame.commandId === "once"));
  expect(sent).toHaveLength(1);
  next.frame({ t: "res", id: sent[0].id, ok: {} });
  await call;
  await s.advance(5_000);
  expect(s.statuses.filter(kind => kind !== "open")).toEqual([]);
  expect(fresh(s)).toEqual([1, 0]);
  s.connector.close();
});

it.each([149, 200])("an old socket that answers %i ms after a return stays, with nothing left dialing", async at => {
  const s = await returned();
  await s.advance(at);
  s.old.frame({ t: "res", id: 0, ok: null });
  await s.advance(5_000);
  expect(s.old.readyState).toBe(1);
  expect(fresh(s)).toEqual([at < 150 ? 0 : 1, 0]);
  if (at > 150) expect(s.lanSockets.at(-1)!.readyState).toBe(3);
  s.connector.close();
});

it("a return away from home replaces over the saved origin after one head start, or at once when local is refused", async () => {
  const silent = await returned();
  await silent.advance(299);
  expect(fresh(silent)).toEqual([1, 0]);
  await silent.advance(1);
  accept(silent.sockets.at(-1)!);
  expect(silent.lanSockets.at(-1)!.readyState).toBe(3);
  expect(hellos([silent.lanSockets.at(-1)!])).toEqual([]);
  expect(silent.statuses.filter(kind => kind !== "open")).toEqual([]);
  silent.connector.close();
  const refused = await returned();
  await refused.advance(150);
  refused.lanSockets.at(-1)!.drop(); await flush();
  expect(fresh(refused)).toEqual([1, 1]);
  refused.connector.close();
});

it.each([4401, 4410, 1006])("a local replacement refused with %i after its hello hands over to the waiting saved one", async code => {
  const s = await returned();
  await s.advance(150);
  s.lanSockets.at(-1)!.open();
  await s.advance(150);
  const saved = s.sockets.at(-1)!;
  saved.open();
  expect(saved.sent).toEqual([]);
  s.lanSockets.at(-1)!.drop(code);
  expect(hellos([saved])).toHaveLength(1);
  saved.frame({ t: "welcome", ...upgraded });
  expect(s.connector.status.kind).toBe("open");
  expect(fresh(s)).toEqual([1, 1]);
  s.connector.close();
});

it("a local replacement that stalls until the probe ends yields the next round to the saved origin", async () => {
  const s = await returned();
  await s.advance(150);
  s.lanSockets.at(-1)!.open();
  s.old.frame({ t: "bye", reason: "replaced", message: "Newer hello", supported: [] });
  await s.advance(150);
  s.sockets.at(-1)!.drop(); await flush();
  expect(s.connector.status.kind).toBe("open");
  await s.advance(2_700);
  expect(s.connector.status.kind).toBe("reconnecting");
  await s.advance(250);
  expect(fresh(s)).toEqual([1, 2]);
  s.connector.close();
});

it.each(["suspend", "reconnect", "close", "offline"] as const)("%s ends a local replacement", async action => {
  const s = await returned();
  await s.advance(150);
  const next = s.lanSockets.at(-1)!;
  next.open();
  if (action === "offline") s.connector.setOnline(false); else s.connector[action]();
  expect(next.readyState).toBe(3);
  const sent = s.old.sent.length;
  next.frame({ t: "welcome", ...upgraded });
  expect(s.old.sent.length).toBe(sent);
  s.connector.close();
});
