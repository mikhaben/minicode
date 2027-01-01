import { expect, it } from "vitest";
import { Clock, flush, setup, welcome } from "./socket.testHelpers";
import { pairWithHost } from "../pairing";

async function live() {
  const state = setup();
  const socket = await state.open(welcome);
  return { ...state, socket };
}

it("probes_after_silence_and_drops", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(9_999);
  expect(socket.frames().some(frame => frame.method === "backend.ping")).toBe(false);
  clock.advance(1);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.advance(5_999); expect(connector.status.kind).toBe("open");
  clock.advance(1); expect(connector.status.kind).toBe("reconnecting");
  expect(socket.readyState).toBe(3); connector.close();
});

it("inbound_frame_counts_as_life", async () => {
  const { connector, clock, socket } = await live();
  const sub = connector.subscribe("terminal", { terminalId: "terminal" }, { snapshot() {}, event() {} });
  const id = socket.frames().find(frame => frame.topic === "terminal")!.id as number;
  clock.advance(15_000);
  // terminal output: binary header (kind, id, offset), followed by data.
  const bytes = new ArrayBuffer(18); const view = new DataView(bytes);
  view.setUint8(0, 1); view.setBigUint64(1, BigInt(id), true);
  socket.onmessage?.({ data: bytes });
  clock.advance(1_000); expect(connector.status.kind).toBe("open");
  clock.advance(9_000);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(2);
  sub.close(); connector.close();
});

it("wake_probes_silent_socket", async () => {
  const { connector, clock, socket } = await live();
  clock.now = 20_000; // suspended timers, as when a webview sleeps
  connector.wake();
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  connector.close();
});

it("a quick wake probes an open socket at once and drops it after its deadline", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(1_000);
  connector.wake({ probeMs: 3_000 });
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.advance(2_999); expect(connector.status.kind).toBe("open");
  clock.advance(1); expect(connector.status.kind).toBe("reconnecting");
  connector.close();
});

it("a quick wake shortens a probe in flight without a second ping, and never lengthens one", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(10_000);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.advance(1_000);
  connector.wake({ probeMs: 3_000 });
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.advance(2_999); expect(connector.status.kind).toBe("open");
  clock.advance(1); expect(connector.status.kind).toBe("reconnecting");
  connector.close();
  const second = await live();
  second.clock.advance(10_000 + 5_000);
  second.connector.wake({ probeMs: 3_000 });
  second.clock.advance(1_000); expect(second.connector.status.kind).toBe("reconnecting");
  second.connector.close();
});

// The default wake is the desktop's: an open socket that heard something recently is left alone.
it("a plain wake does not probe a socket that heard something within 10 s", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(9_000);
  connector.wake();
  expect(socket.frames().some(frame => frame.method === "backend.ping")).toBe(false);
  connector.close();
});

it("a plain wake after a suspend, too soon to probe, runs the silence timer again so a socket that died meanwhile is dropped", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(5_000);
  connector.suspend();
  connector.wake();
  expect(socket.frames().some(frame => frame.method === "backend.ping")).toBe(false);
  clock.advance(10_000);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.advance(6_000);
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "unresponsive" } });
  connector.close();
});

it("wake_redials_now", async () => {
  const { connector, socket, sockets } = await live();
  socket.drop(); connector.wake(); await flush();
  expect(sockets).toHaveLength(2); connector.close();
});

it("offline_pauses_redial", async () => {
  const { connector, socket, sockets, clock } = await live();
  connector.setOnline(false); socket.drop(); clock.advance(60_000); await flush();
  expect(sockets).toHaveLength(1);
  connector.setOnline(true); await flush(); expect(sockets).toHaveLength(2); connector.close();
});

// Defect: an open socket kept reading as open for up to 16 s after the device lost its network
// (10 s of silence, then the probe), so sends went into a dead socket and became uncertain
// (t3code probes the session on an offline report, supervisor.ts:640-648).
it("an offline report probes an open connection, which then waits for the network", async () => {
  const { connector, socket, sockets, clock } = await live();
  connector.setOnline(false);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.advance(5_999);
  expect(connector.status.kind).toBe("open");
  clock.advance(1); await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", nextRetryAt: null });
  clock.advance(60_000); await flush();
  expect(sockets).toHaveLength(1);
  connector.close();
});

it("a dead socket suspended before the network loss is checked on return even while the device is still offline", async () => {
  const { connector, socket, sockets, clock } = await live();
  connector.suspend();
  connector.setOnline(false);
  clock.advance(2_000);
  connector.wake({ probeMs: 2_000 });
  clock.advance(2_000);
  expect(connector.status).toMatchObject({ kind: "reconnecting", nextRetryAt: null });
  expect(socket.readyState).toBe(3);
  expect(sockets).toHaveLength(1);
  connector.setOnline(true);
  await flush();
  expect(sockets).toHaveLength(2);
  connector.close();
});

it("a send during the return probe reaches only the replacement socket after a silent route loss", async () => {
  const { connector, socket, sockets, clock } = await live();
  connector.suspend();
  connector.wake({ probeMs: 2_000 });
  const reply = connector.call("sessions.send", { sessionId: "s", text: "After return" }, { commandId: "one-send" });
  expect(socket.frames().filter(frame => frame.commandId === "one-send")).toEqual([]);
  clock.advance(2_000);
  connector.wake();
  await flush();
  const next = sockets.at(-1)!;
  next.open();
  next.frame({ t: "welcome", ...welcome });
  const sent = next.frames().filter(frame => frame.commandId === "one-send");
  expect(sent).toHaveLength(1);
  next.frame({ t: "res", id: sent[0]!.id, ok: {} });
  await reply;
  connector.close();
});

it("a goodbye received during a probe never releases a waiting message onto the closing socket", async () => {
  const { connector, open } = setup({
    onProbeChange(pending) {
      if (!pending && connector.status.kind === "open") {
        void connector.call("sessions.send", { sessionId: "s", text: "After return" }, { commandId: "waiting" }).catch(() => {});
      }
    },
  });
  const socket = await open();
  connector.wake({ probeMs: 3_000 });
  socket.frame({ t: "bye", reason: "shutdown", message: "stopping", supported: [1] });
  expect(connector.status.kind).toBe("reconnecting");
  expect(socket.frames().some(frame => frame.commandId === "waiting")).toBe(false);
  connector.close();
});

it("open_deadline", async () => {
  const { connector, sockets, clock } = setup(); await flush();
  clock.advance(3_000); await flush();
  clock.advance(8_999); expect(sockets[0].readyState).toBe(0);
  clock.advance(1); expect(sockets[0].readyState).toBe(3);
  expect(connector.status.kind).toBe("connecting");
  clock.advance(3_000); expect(sockets[1].readyState).toBe(3);
  expect(connector.status.kind).toBe("reconnecting"); connector.close();
});

it("a path change during a stalled hello replaces the dial and ignores its late welcome", async () => {
  const { connector, sockets, clock } = setup();
  await flush();
  const first = sockets[0]!;
  first.open();
  clock.advance(2_000);
  connector.wake({ probeMs: 3_000 });
  await flush();
  expect(first.readyState).toBe(3);
  first.frame({ t: "welcome", ...welcome });
  expect(connector.status.kind).not.toBe("open");
  const replacement = sockets[1]!;
  replacement.open();
  replacement.frame({ t: "welcome", ...welcome });
  expect(connector.status.kind).toBe("open");
  connector.close();
});

it("a path change right after a slow dial opened keeps its socket, which delivers the queued send once", async () => {
  const { connector, sockets, clock } = setup({ hedgeAfterMs: 60_000 });
  const sent = connector.call("sessions.send", { sessionId: "s", text: "While dialing" }, { commandId: "queued-send" });
  await flush();
  clock.advance(4_300);
  const first = sockets[0]!;
  first.open();
  connector.wake({ probeMs: 3_000 });
  clock.advance(40);
  connector.wake({ probeMs: 3_000 });
  await flush();
  expect(sockets).toHaveLength(1);
  first.frame({ t: "welcome", ...welcome });
  expect(connector.status.kind).toBe("open");
  clock.advance(9_000);
  expect(connector.status.kind).toBe("open");
  const sends = first.frames().filter(frame => frame.commandId === "queued-send");
  expect(sends).toHaveLength(1);
  first.frame({ t: "res", id: sends[0]!.id, ok: {} });
  await sent;
  connector.close();
});

it("a just-opened dial the new path silenced is dropped at the probe deadline, which later path changes never extend", async () => {
  const { connector, sockets, clock } = setup({ hedgeAfterMs: 60_000 });
  await flush();
  clock.advance(4_300);
  sockets[0]!.open();
  connector.wake({ probeMs: 3_000 });
  clock.advance(1_900);
  connector.wake({ probeMs: 3_000 });
  clock.advance(1_099);
  expect(sockets[0]!.readyState).toBe(1);
  clock.advance(1);
  expect(sockets[0]!.readyState).toBe(3);
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "welcome_timeout" } });
  clock.advance(250); await flush();
  expect(sockets).toHaveLength(2);
  connector.close();
});

it("welcome_deadline", async () => {
  const { connector, sockets, clock } = setup(); await flush(); sockets[0].open();
  clock.advance(9_999); expect(sockets[0].readyState).toBe(1);
  clock.advance(1); expect(sockets[0].readyState).toBe(3); connector.close();
});

it("pairing_fetch_deadline", async () => {
  const clock = new Clock(); let signal: AbortSignal | undefined; let result: unknown;
  const request = pairWithHost(async (_url, init) => {
    signal = init.signal;
    return new Promise((_resolve, reject) => signal?.addEventListener("abort", () => reject(new Error("aborted"))));
  }, "https://peer.test/pair#code=code", { name: "Phone", kind: "mobile" }, { scheduler: clock.scheduler });
  void request.catch(error => { result = error; }); await flush();
  clock.advance(12_000); await flush();
  expect(signal?.aborted).toBe(true);
  expect(result).toBeInstanceOf(Error); expect((result as Error).message).toBe("timeout: 12000 ms");
});

// Defect: iOS runs a suspended app's timers late on return, so a probe deadline armed before the
// app left drops a healthy socket before the return can probe it afresh.
it("a probe deadline that passes while suspended never drops the connection; wake probes afresh", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(10_000);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  connector.suspend();
  clock.advance(60_000);
  expect(connector.status.kind).toBe("open");
  connector.wake({ probeMs: 3_000 });
  const pings = socket.frames().filter(frame => frame.method === "backend.ping");
  expect(pings).toHaveLength(2);
  clock.advance(2_999);
  socket.frame({ t: "res", id: pings[1].id, ok: {} });
  clock.advance(10_000);
  expect(connector.status.kind).toBe("open");
  connector.close();
});

// Defect: a dial or retry left running into the suspension times out on return, or a drop seen
// while suspended redials in the background.
it("a suspended connector abandons its dial and dials nothing until woken", async () => {
  const { connector, clock, sockets } = setup(); await flush();
  connector.suspend();
  expect(sockets[0].readyState).toBe(3);
  clock.advance(120_000); await flush();
  expect(sockets).toHaveLength(1);
  connector.wake(); await flush();
  expect(sockets).toHaveLength(2);
  sockets[1].open(); sockets[1].frame({ t: "welcome", ...welcome });
  connector.suspend();
  sockets[1].drop();
  clock.advance(120_000); await flush();
  expect(sockets).toHaveLength(2);
  connector.wake(); await flush();
  expect(sockets).toHaveLength(3); connector.close();
});

// Defect: a connector made while the device is offline dials anyway, and after that failure
// waits out a backoff instead of dialing when the network returns.
it("a connector started offline dials once online", async () => {
  const { connector, sockets } = setup({ online: false }); await flush();
  expect(sockets).toHaveLength(0);
  connector.setOnline(true); await flush();
  expect(sockets).toHaveLength(1); connector.close();
});

// A deadline that runs more than three times its length after it was armed ran late because the
// process was frozen (a laptop asleep, an app stalled or suspended without notice), and the reply
// it waits for may be queued behind it. Defect: such a deadline dropped a healthy connection on
// wake before its queued frames were read.
it("a deadline that runs late after a freeze waits once more before it drops", async () => {
  const { connector, clock, socket } = await live();
  clock.advance(10_000);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(1);
  clock.freeze(60_000);
  expect(connector.status.kind).toBe("open");
  socket.frame({ t: "res", id: 999_999, ok: {} });
  clock.advance(10_000);
  expect(socket.frames().filter(frame => frame.method === "backend.ping")).toHaveLength(2);
  clock.freeze(60_000);
  clock.advance(5_999); expect(connector.status.kind).toBe("open");
  clock.advance(1); expect(connector.status.kind).toBe("reconnecting");
  connector.close();
});

it.each(["open", "welcome"])("a late %s deadline after a freeze waits once more before it drops", async kind => {
  const { connector, clock, sockets } = setup(); await flush();
  if (kind === "welcome") sockets[0].open();
  clock.freeze(120_000);
  expect(sockets[0].readyState).not.toBe(3);
  if (kind === "open") sockets[0].open();
  sockets[0].frame({ t: "welcome", ...welcome });
  expect(connector.status.kind).toBe("open");
  connector.close();
  const second = setup(); await flush();
  second.clock.freeze(120_000);
  second.clock.advance(kind === "open" ? 11_999 : 9_999);
  if (kind === "welcome") { second.sockets[0].open(); second.clock.advance(9_999); }
  expect(second.sockets[0].readyState).not.toBe(3);
  second.clock.advance(1); expect(second.sockets[0].readyState).toBe(3);
  second.connector.close();
});

it("cancels raced replacement when the existing socket answers before replaceAfterMs", async () => {
  const { connector, clock, socket, sockets } = await live();
  connector.wake({ probeMs: 3_000, replaceAfterMs: 150 });
  clock.advance(100);
  socket.frame({ t: "res", id: socket.frames().at(-1)!.id, ok: {} });
  clock.advance(500);
  await flush();
  expect(sockets).toHaveLength(1);
  expect(connector.status.kind).toBe("open");
  connector.close();
});

it("swaps seamlessly to the raced replacement when it welcomes before the silent socket answers", async () => {
  const probing: boolean[] = [];
  const { connector, clock, sockets, open } = setup({ onProbeChange: value => probing.push(value) });
  const first = await open();
  connector.subscribe("machines", {}, { snapshot() {}, event() {} });
  connector.wake({ probeMs: 3_000, replaceAfterMs: 150 });
  const pendingSend = connector.call("sessions.send", { sessionId: "s", text: "after wake" }, { commandId: "raced-send" });
  expect(first.frames().some(frame => frame.commandId === "raced-send")).toBe(false);
  clock.advance(149); await flush();
  expect(sockets).toHaveLength(1);
  clock.advance(1); await flush();
  expect(sockets).toHaveLength(2);
  const replacement = sockets[1]!;
  replacement.open();
  replacement.frame({ t: "welcome", ...welcome, bootId: "boot-2" });
  expect(first.readyState).toBe(3);
  expect(connector.status).toMatchObject({ kind: "open", welcome: { bootId: "boot-2" } });
  expect(probing).toEqual([true, false]);
  expect(replacement.frames().some(frame => frame.t === "sub" && frame.topic === "machines")).toBe(true);
  const req = replacement.frames().find(frame => frame.commandId === "raced-send")!;
  expect(req).toBeDefined();
  replacement.frame({ t: "res", id: req.id, ok: {} });
  await pendingSend;
  connector.close();
});

it("falls back to the probe deadline when a raced replacement fails while the old socket is still open", async () => {
  const { connector, clock, socket, sockets } = await live();
  connector.wake({ probeMs: 3_000, replaceAfterMs: 150 });
  clock.advance(150); await flush();
  expect(sockets).toHaveLength(2);
  sockets[1]!.onerror?.();
  expect(connector.status.kind).toBe("open");
  expect(socket.readyState).toBe(1);
  clock.advance(2_849);
  expect(connector.status.kind).toBe("open");
  clock.advance(1);
  expect(connector.status.kind).toBe("reconnecting");
  connector.close();
});

it("recovers cleanly when the old socket receives bye replaced from a raced replacement hello", async () => {
  const { connector, clock, socket, sockets } = await live();
  connector.wake({ probeMs: 3_000, replaceAfterMs: 150 });
  clock.advance(150); await flush();
  const replacement = sockets[1]!;
  replacement.open();
  socket.frame({ t: "bye", reason: "replaced", message: "Replaced by newer hello", supported: [1] });
  expect(connector.status.kind).toBe("open");
  replacement.frame({ t: "welcome", ...welcome, bootId: "boot-replacement" });
  expect(connector.status).toMatchObject({ kind: "open", welcome: { bootId: "boot-replacement" } });
  connector.close();
});

it("tracks abandonedHellos when the old socket wins after a raced replacement already sent hello", async () => {
  const { connector, clock, socket, sockets } = await live();
  connector.wake({ probeMs: 3_000, replaceAfterMs: 150 });
  clock.advance(150); await flush();
  const replacement = sockets[1]!;
  replacement.open();
  socket.frame({ t: "res", id: socket.frames().at(-1)!.id, ok: {} });
  expect(replacement.readyState).toBe(3);
  socket.frame({ t: "bye", reason: "replaced", message: "Late hello arrived", supported: [1] });
  expect(connector.status.kind).toBe("reconnecting");
  connector.close();
});
