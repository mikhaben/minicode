import { expect, it, vi } from "vitest";
import type { ConnectRefusal } from "./connector";
import { flush, setup, welcome } from "./socket.testHelpers";

const direct = () => ({ url: "wss://paired.test/ws", token: "device-token" });
const DIRECT = { url: "wss://paired.test/ws", protocols: ["minicode.1"], headers: { Authorization: "Bearer device-token" } };
const ticketed = (ticket: number) => ({ url: "wss://paired.test/ws", protocols: ["minicode.1", `ticket.ticket-${ticket}`] });
const upgraded = { ...welcome, capabilities: [...welcome.capabilities, "device-upgrade-v1"] };

it("the first dial opens the socket with the device token and requests no ticket, and a direct welcome keeps dialing direct", async () => {
  const connectInfo = vi.fn(async () => ({ url: "wss://paired.test/ws", ticket: "unused" }));
  const { connector, clock, dials, open } = setup({ direct, connectInfo });
  const socket = await open();
  expect(connector.status.kind).toBe("open");
  socket.drop();
  clock.advance(250);
  await open();
  expect(dials).toEqual([DIRECT, DIRECT]);
  expect(connectInfo).not.toHaveBeenCalled();
  connector.close();
});

it.each([
  ["error", "disconnected"], ["close", "disconnected"], ["open deadline", "open_timeout"], ["welcome deadline", "welcome_timeout"], ["hello write", "disconnected"],
] as const)("a direct dial that fails before its welcome by %s drops and backs off like any dial, then dials a ticket", async (failure, reason) => {
  const { connector, clock, dials, sockets } = setup({ direct, hedgeAfterMs: 60_000 });
  await flush();
  if (failure === "error") sockets[0].onerror?.();
  else if (failure === "close") sockets[0].drop(1006);
  else if (failure === "open deadline") clock.advance(12_000);
  else if (failure === "welcome deadline") { sockets[0].open(); clock.advance(10_000); }
  else { sockets[0].send = () => { throw new Error("write failed"); }; sockets[0].open(); }
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, lastError: { reason }, nextRetryAt: clock.now + 250 });
  expect(sockets[0].readyState).toBe(3);
  clock.advance(249); await flush();
  expect(dials).toHaveLength(1);
  clock.advance(1); await flush();
  expect(dials).toEqual([DIRECT, ticketed(1)]);
  connector.close();
});

it.each([true, false])("a ticket welcome advertising device-upgrade-v1=%s decides whether later dials, after reconnect too, are direct", async advertised => {
  const { connector, clock, dials, sockets, open } = setup({ direct });
  await flush();
  sockets[0].onerror?.();
  clock.advance(250);
  const socket = await open(advertised ? upgraded : welcome);
  socket.drop();
  clock.advance(1_000); await flush();
  connector.reconnect(); await flush();
  const later = advertised ? [DIRECT, DIRECT] : [ticketed(2), ticketed(3)];
  expect(dials).toEqual([DIRECT, ticketed(1), ...later]);
  connector.close();
});

it("an unpaired close before a direct socket opens is a transient failure; only the ticket's refusal fails the connector", async () => {
  const refusal: ConnectRefusal = { reason: "unpaired", message: "This device was unpaired (invalid_device_token)" };
  const connectInfo = vi.fn(async () => refusal);
  const { connector, clock, sockets } = setup({ direct, connectInfo });
  await flush();
  sockets[0].drop(4401);
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1 });
  expect(connectInfo).not.toHaveBeenCalled();
  clock.advance(250); await flush();
  expect(connector.status).toEqual({ kind: "failed", ...refusal });
  connector.close();
});

it.each(["close", "bye"])("an opened direct socket still ends unpaired by its %s", async ending => {
  const { connector, open } = setup({ direct });
  const socket = await open();
  if (ending === "close") socket.drop(4401);
  else socket.frame({ t: "bye", reason: "revoked", message: "Device revoked", supported: [1] });
  expect(connector.status).toMatchObject({ kind: "failed", reason: "unpaired" });
  connector.close();
});

it("the hedge dials as a fresh dial would and keeps two dials in flight at most", async () => {
  const { connector, clock, dials, sockets } = setup({ direct });
  await flush();
  clock.advance(3_000); await flush();
  expect(dials).toEqual([DIRECT, DIRECT]);
  sockets[0].onerror?.();
  expect(connector.status.kind).toBe("connecting");
  sockets[1].onerror?.();
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1 });
  clock.advance(250); await flush();
  clock.advance(3_000); await flush();
  clock.advance(5_000); await flush();
  expect(dials).toEqual([DIRECT, DIRECT, ticketed(1), ticketed(2)]);
  connector.close();
});

it("a connector without the direct option dials tickets with no headers", async () => {
  const { connector, dials, open } = setup();
  await open();
  expect(dials).toEqual([ticketed(1)]);
  connector.close();
});
