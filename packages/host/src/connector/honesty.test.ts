import { expect, it, vi } from "vitest";
import { flush, setup } from "./socket.testHelpers";
import type { ConnectorOptions } from "./connector";
import { RequestFailure } from "../errors";
import { pairWithHost } from "../pairing";

const GATEWAY = { reason: "gateway", message: "Host request failed (HTTP 502)" };
function gatewayThenHanging() {
  let fail!: (error: Error) => void;
  const connectInfo = vi.fn<ConnectorOptions["connectInfo"]>()
    .mockRejectedValueOnce(new RequestFailure("gateway", GATEWAY.message))
    .mockImplementationOnce(() => new Promise((_resolve, reject) => { fail = reject; }));
  return { connectInfo, failHanging: (error: Error) => fail(error) };
}

it("a reconnect whose new dial is still in flight does not name the previous outage's cause", async () => {
  const { connectInfo, failHanging } = gatewayThenHanging();
  const { connector } = setup({ connectInfo, hedgeAfterMs: 60_000 });
  await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: GATEWAY });
  connector.reconnect(); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "disconnected", message: GATEWAY.message } });
  failHanging(new RequestFailure("unreachable", "Could not reach the host")); await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "unreachable", message: "Could not reach the host" } });
  connector.close();
});

it.each(["offline", "suspend"] as const)("a dial resumed after %s does not name the previous outage's cause while it is in flight", async pause => {
  const { connectInfo, failHanging } = gatewayThenHanging();
  const { connector } = setup({ connectInfo, hedgeAfterMs: 60_000 });
  await flush();
  if (pause === "offline") connector.setOnline(false); else connector.suspend();
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: GATEWAY });
  if (pause === "offline") connector.setOnline(true); else connector.wake();
  await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "disconnected", message: GATEWAY.message } });
  failHanging(new RequestFailure("unreachable", "Could not reach the host")); await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "unreachable", message: "Could not reach the host" } });
  connector.close();
});

it("within one outage a backoff dial keeps the last cause until it fails, then names its own on the next rung", async () => {
  const { connectInfo, failHanging } = gatewayThenHanging();
  const { connector, clock } = setup({ connectInfo, hedgeAfterMs: 60_000 });
  await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, lastError: GATEWAY, nextRetryAt: 250 });
  clock.advance(250); await flush();
  expect(connectInfo).toHaveBeenCalledTimes(2);
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, lastError: GATEWAY });
  failHanging(new RequestFailure("unreachable", "Could not reach the host")); await flush();
  expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 2, lastError: { reason: "unreachable" }, nextRetryAt: 750 });
  connector.close();
});

it("reconnecting_carries_last_error", async () => {
  const { connector, clock } = setup({ connectInfo: async () => { throw new Error("Host request failed (HTTP 502)"); } });
  await flush();
  expect(connector.status).toEqual({ kind: "reconnecting", attempt: 1,
    lastError: { reason: "unavailable", message: "Host request failed (HTTP 502)" }, nextRetryAt: 250 });
  connector.setOnline(false);
  expect(connector.status).toMatchObject({ nextRetryAt: null }); clock.advance(250); connector.close();
});

it.each(["overflow", "limit_exceeded"])("end_error_reaches_subscriber: %s", async reason => {
  const { connector, clock, open } = setup(); const socket = await open();
  const seen: unknown[] = [];
  connector.subscribe("machines", {}, { snapshot: () => seen.push("snapshot"), event() {}, error: error => seen.push(error), end: reason => seen.push(reason) });
  const id = socket.frames().find(frame => frame.topic === "machines")!.id;
  const error = { code: "limit_exceeded", message: "Subscriber overflow", retryable: false, uncertain: false,
    limit: { name: "subscriber_bytes", max: 8_388_608, actual: 8_388_609 } };
  socket.frame({ t: "snap", id, cursor: "1", data: [] });
  socket.frame({ t: "end", id, reason, error, resumeCursor: "1" });
  expect(seen).toEqual([]); clock.advance();
  expect(seen).toEqual(reason === "overflow" ? ["snapshot", error] : ["snapshot", error, reason]);
  if (reason === "overflow") expect(socket.frames().filter(frame => frame.topic === "machines").at(-1)?.cursor).toBe("1");
  connector.close();
});

it.each([400, 413])("pairing_error_keeps_limit: HTTP %s", async status => {
  const limit = { name: "device_name_chars", max: 64, actual: 65 };
  await expect(pairWithHost(async () => ({ status, json: async () => ({ code: "limit_exceeded", message: "Device name too long", limit }) }),
    "https://peer.test/pair#code=code", { name: "Phone", kind: "mobile" }))
    .rejects.toMatchObject({ reason: "limit_exceeded", limit, message: "Device name too long (device_name_chars=64, asked for 65)" });
});
