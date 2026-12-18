import { expect, it } from "vitest";
import { flush, setup, welcome } from "./socket.testHelpers";

it("jittered_delay_bounds", async () => {
  let draw = -1;
  const { connector, clock, open } = setup({ maxDelayMs: 8_000, random: () => draw < 0 ? 1 : draw / 999 });
  for (const ceiling of [250, 500, 1_000, 2_000, 4_000, 8_000]) { const socket = await open(); socket.drop(); clock.advance(ceiling); }
  const delays: number[] = [];
  for (draw = 0; draw < 1_000; draw++) {
    const socket = await open(); socket.drop();
    const delay = [...clock.tasks.values()][0].ms;
    delays.push(delay); expect(delay).toBeGreaterThanOrEqual(4_000); expect(delay).toBeLessThanOrEqual(8_000);
    clock.advance(delay);
  }
  expect(delays[0]).toBe(4_000); expect(delays.at(-1)).toBe(8_000); connector.close();
});

it("peer_delay_cap", async () => {
  const { connector, clock, open } = setup({ maxDelayMs: 60_000, random: () => 1 });
  for (const ceiling of [250, 500, 1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000]) {
    const socket = await open(); socket.drop();
    expect([...clock.tasks.values()].map(task => task.ms)).toEqual([ceiling]); clock.advance(ceiling);
  }
  connector.close();
});

// `attempt` numbers the dial in flight or waiting. Defect: `reconnect()` publishes attempt 1, and the
// failure of that dial publishes attempt 1 again, so a machine that stays down reads "attempt 1"
// for two dial rounds after every Retry.
it("the dial after a failed reconnect() is attempt 2", async () => {
  const { connector, clock, open, sockets } = setup({ random: () => 1 });
  (await open()).drop();
  connector.reconnect();
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1 });
  const attempts: number[] = [];
  for (let round = 0; round < 3; round++) {
    await flush(); sockets.at(-1)!.drop();
    if (connector.status.kind !== "reconnecting") throw new Error("Expected a retry");
    attempts.push(connector.status.attempt);
    clock.advance(connector.status.nextRetryAt! - clock.now);
  }
  expect(attempts).toEqual([2, 3, 4]);
  connector.close();
});

it.each(["unpaired", "protocol_mismatch", "environment_mismatch", "replaced"])("blocked_reasons_do_not_redial: %s", async reason => {
  const { connector, clock, open, sockets } = setup({ expectEnvironmentId: "local" });
  const socket = await open();
  if (reason === "environment_mismatch") { connector.reconnect(); const next = await flush().then(() => sockets.at(-1)!); next.open(); next.frame({ t: "welcome", ...welcome, environmentId: "other" }); }
  else socket.frame({ t: "bye", reason: reason === "unpaired" ? "revoked" : reason, message: "Refused", supported: [1] });
  const count = sockets.length; expect(connector.status).toMatchObject({ kind: "failed", reason });
  connector.wake(); clock.advance(120_000); await flush(); expect(sockets).toHaveLength(count); connector.close();
});

it.each(["bye", "close"])("replaced_fails_without_redial: %s", async kind => {
  const { connector, clock, open, sockets } = setup(); const socket = await open();
  if (kind === "bye") socket.frame({ t: "bye", reason: "replaced", message: "Another connection took over", supported: [1] });
  else socket.drop(4410);
  expect(connector.status).toMatchObject({ kind: "failed", reason: "replaced" });
  clock.advance(120_000); await flush(); expect(sockets).toHaveLength(1); connector.close();
});

// Every connector's client id is its own (a launch or window nonce), so a hello this connector
// sent on a socket it then abandoned unwelcomed, as around a suspend, can reach the daemon after
// the next socket's and take the client id over. Defect: that takeover failed the machine for good,
// so it stayed offline until the user tapped Retry.
it.each(["bye", "close"])("a takeover by this connector's own abandoned hello redials once: %s", async kind => {
  const { connector, clock, open, sockets } = setup(); await flush();
  sockets[0].open();
  connector.suspend(); connector.wake();
  const socket = await open();
  const takeOver = (target: typeof socket) => {
    if (kind === "bye") target.frame({ t: "bye", reason: "replaced", message: "Another connection took over", supported: [1] });
    else target.drop(4410);
  };
  takeOver(socket);
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "replaced" } });
  clock.advance(250); const next = await open();
  expect(connector.status.kind).toBe("open");
  takeOver(next);
  expect(connector.status).toMatchObject({ kind: "failed", reason: "replaced" });
  clock.advance(120_000); await flush(); expect(sockets).toHaveLength(3); connector.close();
});

// Defect: a phone suspended right after its upgrade gets `bye hello_timeout` and stops
// reconnecting for good; or a malformed hello (`hello_required`), or its bare 4400 close whose
// `bye` was lost, is retried forever.
it("hello_timeout redials; hello_required and a bare 4400 close fail", async () => {
  const timeout = setup();
  const socket = await timeout.open();
  socket.frame({ t: "bye", reason: "hello_timeout", message: "no hello within hello_timeout=10 s", supported: [1] });
  expect(timeout.connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "hello_timeout" } });
  timeout.clock.advance(250); await flush();
  expect(timeout.sockets).toHaveLength(2); timeout.connector.close();
  for (const end of ["bye", "close"] as const) {
    const refused = setup();
    const opened = await refused.open();
    if (end === "bye") opened.frame({ t: "bye", reason: "hello_required", message: "the first frame must be hello", supported: [1] });
    else opened.drop(4400);
    expect(refused.connector.status.kind).toBe("failed");
    refused.clock.advance(120_000); await flush();
    expect(refused.sockets).toHaveLength(1); refused.connector.close();
  }
});
