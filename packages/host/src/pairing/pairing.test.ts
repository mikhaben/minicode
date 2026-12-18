import { describe, expect, it, vi } from "vitest";
import { DEVICE_KEY_STORAGE, pairedConnectInfo, pairWebHost, webConnectInfo, pairWithHost, parsePairingLink } from "./index";
import { PairingError, socketUrl } from "./link";
import type { FetchLike, PairedHost } from "./index";
import { Clock, flush, setup, stubBrowserTimers } from "../connector/socket.testHelpers";

const host: PairedHost = { deviceId: "device", deviceToken: "secret-token", environmentId: "peer", baseUrl: "https://peer.test", name: "peer.test" };
const response = (status: number, body: unknown): FetchLike => async () => ({ status, json: async () => body });

describe("pairing links", () => {
  it("link_refuses_localhost", () => {
    expect(() => parsePairingLink("http://localhost:43210/pair#code=abc")).toThrow("Use 127.0.0.1 instead of localhost");
  });
  it.each(["https://peer.test/pair#code=abc", "https://peer.test/pair/#code=abc"])("parses %s", link => {
    expect(parsePairingLink(link)).toEqual({ baseUrl: "https://peer.test", code: "abc" });
  });
  it("decodes the fragment, normalizes the origin and derives the socket endpoint", () => {
    expect(parsePairingLink("HTTPS://PEER.TEST:443/pair#code=a%2Bb")).toEqual({ baseUrl: "https://peer.test", code: "a+b" });
    expect(socketUrl("https://peer.test:8443/")).toBe("wss://peer.test:8443/ws");
  });
  it.each(["127.0.0.1", "127.1.2.3", "[::1]", "[0:0:0:0:0:0:0:1]"])("accepts HTTP loopback %s", name => {
    expect(parsePairingLink(`http://${name}:12345/pair#code=abc`).baseUrl).toBe(`http://${name}:12345`);
    expect(socketUrl(`http://${name}:12345`)).toBe(`ws://${name}:12345/ws`);
  });
  it.each(["peer.test", "localhost.peer.test", "128.0.0.1", "[::2]"])("refuses insecure HTTP on %s", name => {
    expect(() => parsePairingLink(`http://${name}/pair#code=abc`)).toThrow(expect.objectContaining({ reason: "insecure_link" }));
  });
  it.each([
    "https://user:pass@peer.test/pair#code=abc", "https://peer.test/extra/pair#code=abc",
    "https://peer.test/pair?code=abc", "https://peer.test/pair#code=", "https://peer.test/pair#code=%zz",
    "http://127.1/pair#code=abc", "http://0177.0.0.1/pair#code=abc", "https://[:::1]/pair#code=abc",
    "https://peer.test\\@evil.test/pair#code=abc", "https://peer.test:65536/pair#code=abc",
  ])("rejects an ambiguous or malformed link %s", link => {
    expect(() => parsePairingLink(link)).toThrow(expect.objectContaining({ reason: "invalid_link" }));
  });
});

describe("pairing HTTP", () => {
  it("default scheduler calls the global timers as browsers require", async () => {
    stubBrowserTimers();
    try {
      await expect(pairWithHost(response(200, host), "https://peer.test/pair#code=abc", { name: "Phone", kind: "mobile" })).resolves.toEqual(host);
      await expect(webConnectInfo(response(200, { ticket: "one" }), host.baseUrl)()).resolves.toEqual({ url: "wss://peer.test/ws", ticket: "one" });
    } finally { vi.unstubAllGlobals(); }
  });
  it("peer_label_is_full_host", async () => {
    const paired = await pairWithHost(response(200, { deviceId: "device", deviceToken: "secret", environmentId: "peer" }), "https://work.evil.example:8443/pair#code=abc", { name: "Phone", kind: "mobile" });
    expect(paired.name).toBe("work.evil.example:8443");
  });
  it.each([
    ["https://m1.tail1234.ts.net:8443", "m1.tail1234.ts.net:8443"],
    ["https://192.0.2.7:8443", "192.0.2.7:8443"],
    ["http://[::1]:12345", "[::1]:12345"],
  ])("stores the host label from %s, not the pairing device name", async (baseUrl, name) => {
    const fetch = vi.fn<FetchLike>(response(200, { deviceId: "device", deviceToken: "secret", environmentId: "peer" }));
    const paired = await pairWithHost(fetch, `${baseUrl}/pair#code=abc`, { name: "Minicode desktop", kind: "desktop" });
    expect(paired.name).toBe(name);
    expect(JSON.parse(fetch.mock.calls[0][1].body!).device.name).toBe("Minicode desktop");
  });
  // D252. Defects: a machine that answers its identity is still named by its address, or its icon is dropped.
  it("names the machine as its answer does: its name, else its host name, with its icon", async () => {
    const answer = { deviceId: "device", deviceToken: "secret", environmentId: "peer", hostName: "mac-pro.local" };
    const named = await pairWithHost(response(200, { ...answer, name: "Studio", icon: "desktop" }), "https://m1.tail1234.ts.net/pair#code=abc", { name: "Phone", kind: "mobile" });
    expect([named.name, named.icon]).toEqual(["Studio", "desktop"]);
    const unnamed = await pairWithHost(response(200, answer), "https://m1.tail1234.ts.net/pair#code=abc", { name: "Phone", kind: "mobile" });
    expect([unnamed.name, unnamed.icon]).toEqual(["mac-pro.local", undefined]);
  });
  it("exchanges a code and mints a fresh ticket on each connect", async () => {
    const fetch = vi.fn<FetchLike>(response(200, host));
    await expect(pairWithHost(fetch, "https://peer.test/pair#code=abc", { name: "My desktop", kind: "desktop" })).resolves.toEqual(host);
    expect(fetch.mock.calls[0]).toEqual(["https://peer.test/auth/pair", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code: "abc", device: { name: "My desktop", kind: "desktop" } }), signal: expect.any(AbortSignal) }]);
    fetch.mockImplementationOnce(response(200, { ticket: "one", expiresAt: 123 }));
    fetch.mockImplementationOnce(response(200, { ticket: "two", expiresAt: 456 }));
    const connect = pairedConnectInfo(fetch, host);
    await expect(connect()).resolves.toEqual({ url: "wss://peer.test/ws", ticket: "one" });
    await expect(connect()).resolves.toEqual({ url: "wss://peer.test/ws", ticket: "two" });
    expect(fetch.mock.calls[1]).toEqual(["https://peer.test/auth/ticket", { method: "POST", headers: { Authorization: "Bearer secret-token" }, signal: expect.any(AbortSignal) }]);
  });
  it("names an expired or spent code and never echoes the server's credential", async () => {
    await expect(pairWithHost(response(401, { reason: "invalid_pairing_code", message: host.deviceToken }), "https://peer.test/pair#code=abc", { name: "Phone", kind: "mobile" }))
      .rejects.toMatchObject({ reason: "code_rejected", message: "The code was used or expired" });
  });
  it("turns a revoked token into a fatal connector refusal", async () => {
    const connectInfo = pairedConnectInfo(response(401, { reason: "invalid_device_token", message: host.deviceToken }), host);
    await expect(connectInfo()).resolves.toEqual({ reason: "unpaired", message: "This device was unpaired (invalid_device_token)" });
    const { connector, clock, sockets } = setup({ connectInfo });
    await flush(); await flush();
    expect(connector.status).toMatchObject({ kind: "failed", reason: "unpaired" });
    clock.advance(100_000); await flush(); expect(sockets).toHaveLength(0); connector.close();
  });
  it("device_expired tickets are fatal unpaired refusals with the server reason", async () => {
    const connectInfo = pairedConnectInfo(response(401, { reason: "device_expired" }), host);
    await expect(connectInfo()).resolves.toMatchObject({ reason: "unpaired", message: expect.stringContaining("device_expired") });
    const { connector, clock, sockets } = setup({ connectInfo });
    await flush(); await flush();
    expect(connector.status).toMatchObject({ kind: "failed", reason: "unpaired", message: expect.stringContaining("device_expired") });
    clock.advance(100_000); await flush(); expect(sockets).toHaveLength(0); connector.close();
    await expect(webConnectInfo(response(401, { reason: "device_expired" }), host.baseUrl)()).resolves.toMatchObject({ reason: "unpaired", message: expect.stringContaining("device_expired") });
  });
  // Defect: any 401 on a device's ticket read as unpaired, and the phones then delete the credential,
  // so a TLS-intercepting proxy or middlebox answering 401 made a phone forget its pairing. Only the
  // daemon's own token refusals (backend/server/src/transport/http.rs:359-361,
  // server/src/auth/devices.rs:218-222) end a pairing; any other 401 is retried.
  it.each([
    ["a non-JSON body", async () => { throw new Error("HTML response"); }],
    ["JSON that is not the daemon's token refusal", async () => ({ error: "Proxy authentication required" })],
  ])("a device ticket 401 with %s is a transient failure that retries", async (_case, json) => {
    const fetch: FetchLike = async () => ({ status: 401, json });
    await expect(pairedConnectInfo(fetch, host)()).rejects.toThrow("Host request failed (HTTP 401)");
    const { connector, clock, sockets } = setup({ connectInfo: pairedConnectInfo(fetch, host) });
    await flush(); await flush();
    expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "unavailable", message: "Host request failed (HTTP 401)" }, nextRetryAt: 250 });
    expect(sockets).toHaveLength(0); clock.advance(100_000); connector.close();
  });
  it("a ticket request aborts when its dial's signal does", async () => {
    const seen: AbortSignal[] = [];
    const fetch: FetchLike = (_url, init) => { seen.push(init.signal!); return new Promise(() => {}); };
    for (const connect of [pairedConnectInfo(fetch, host), webConnectInfo(fetch, host.baseUrl)]) {
      const dial = new AbortController();
      const ticket = connect(dial.signal);
      dial.abort();
      expect(seen.at(-1)!.aborted).toBe(true);
      void ticket.catch(() => {});
    }
  });
  it("a browser's cookie ticket 401 with a non-JSON body still returns it to pairing", async () => {
    const fetch: FetchLike = async () => ({ status: 401, json: async () => { throw new Error("HTML response"); } });
    await expect(webConnectInfo(fetch, host.baseUrl)()).resolves.toMatchObject({ reason: "unpaired", message: expect.stringContaining("HTTP 401") });
  });
  it.each([[413, "limit_exceeded"], [400, "bad_request"]] as const)("maps HTTP %s with its server message", async (status, reason) => {
    await expect(pairWithHost(response(status, { message: "device_name_chars=64, asked for 65" }), "https://peer.test/pair#code=abc", { name: "Phone", kind: "mobile" }))
      .rejects.toMatchObject({ reason, message: "device_name_chars=64, asked for 65" });
  });
  it("names the ticket cap when /auth/ticket answers 429", async () => {
    const capped = response(429, { code: "limit_exceeded", message: "too many outstanding tickets", limit: { name: "tickets_outstanding", max: 64, actual: 65 } });
    const message = "too many outstanding tickets (tickets_outstanding=64, asked for 65)";
    for (const connect of [pairedConnectInfo(capped, host), webConnectInfo(capped, host.baseUrl)])
      await expect(connect()).rejects.toMatchObject({ reason: "limit_exceeded", message, limit: { name: "tickets_outstanding", max: 64, actual: 65 } });
    const { connector } = setup({ connectInfo: pairedConnectInfo(capped, host) });
    await flush(); await flush();
    expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { message } }); connector.close();
  });
  it.each([400, 413, 401, 429, 503])("does not leak a token in HTTP %s errors", async status => {
    const error = await pairedConnectInfo(response(status, { reason: `Rejected ${host.deviceToken}`, message: `Rejected ${host.deviceToken}` }), host)().catch(value => value as Error);
    expect(error).toBeInstanceOf(Error);
    expect(error).toMatchObject({ message: expect.not.stringContaining(host.deviceToken) });
  });
  it("keeps 5xx and network failures transient even when transport errors include a token", async () => {
    const network: FetchLike = async () => { throw new Error(host.deviceToken); };
    for (const fetch of [response(503, { message: host.deviceToken }), network]) {
      const error = await pairedConnectInfo(fetch, host)().catch(value => value as Error);
      expect(error).toBeInstanceOf(Error); expect(error).not.toBeInstanceOf(PairingError);
      expect((error as Error).message).not.toContain(host.deviceToken);
      await expect(pairWithHost(fetch, "https://peer.test/pair#code=abc", { name: "Web", kind: "web" })).rejects.toThrow();
      const { connector, clock } = setup({ connectInfo: pairedConnectInfo(fetch, host) });
      await flush(); await flush(); expect(connector.status.kind).toBe("reconnecting");
      expect(clock.tasks.size).toBe(1); connector.close();
    }
  });
  it.each([
    ["unreachable", "Could not reach the host", async () => { throw new TypeError("Network request failed"); }],
    ["gateway", "Host request failed (HTTP 502)", response(502, {})],
    ["gateway", "Host request failed (HTTP 503)", response(503, {})],
    ["gateway", "Host request failed (HTTP 504)", response(504, {})],
    ["unavailable", "Host request failed (HTTP 500)", response(500, {})],
    ["unavailable", "Host request failed (HTTP 401)", response(401, { error: "Proxy authentication required" })],
  ] as [string, string, FetchLike][])("a failed ticket request reports %s with its message in the reconnecting status", async (reason, message, fetch) => {
    const { connector } = setup({ connectInfo: pairedConnectInfo(fetch, host) });
    await flush(); await flush();
    expect(connector.status).toMatchObject({ kind: "reconnecting", attempt: 1, lastError: { reason, message } });
    connector.close();
  });
  it("a ticket request that reaches its deadline reports timeout, not unreachable", async () => {
    const clock = new Clock();
    const silent: FetchLike = (_url, init) => new Promise((_resolve, reject) => init.signal?.addEventListener("abort", () => reject(new Error("aborted"))));
    const { connector } = setup({ scheduler: clock.scheduler, hedgeAfterMs: 60_000, connectInfo: pairedConnectInfo(silent, host, { scheduler: clock.scheduler }) });
    clock.advance(11_999); await flush();
    expect(connector.status.kind).toBe("connecting");
    clock.advance(1); await flush();
    expect(connector.status).toMatchObject({ kind: "reconnecting", lastError: { reason: "timeout", message: "timeout: 12000 ms" } });
    connector.close();
  });
  it("rejects malformed successful bodies without exposing their contents", async () => {
    await expect(pairWithHost(response(200, { deviceToken: host.deviceToken }), "https://peer.test/pair#code=abc", { name: "Phone", kind: "mobile" })).rejects.toThrow("Host returned an invalid pairing response");
    await expect(pairedConnectInfo(response(200, { ticket: null, message: host.deviceToken }), host)()).rejects.toThrow("Host returned an invalid ticket response");
  });
});

// Defect: a browser pairs as a new device every time, so the daemon can't continue its history or revoke the connection it displaces (root D07).
it("pairWebHost sends the stored key", async () => {
  const values = new Map<string, string>();
  const storage = { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); }, removeItem: (key: string) => { values.delete(key); } };
  const bodies: Array<{ device: { key: string; kind: string } }> = [];
  const fetch = async (_url: string, init: { body?: string }) => {
    bodies.push(JSON.parse(init.body!));
    return { status: 200, json: async () => ({ deviceId: "web", environmentId: "peer" }) };
  };
  await pairWebHost(fetch, "https://peer.test/pair#code=abc", storage);
  await pairWebHost(fetch, "https://peer.test/pair#code=def", storage);
  const key = values.get(DEVICE_KEY_STORAGE)!;
  expect(key).toMatch(/^[A-Za-z0-9_-]{22}$/);
  expect(bodies.map(body => body.device)).toEqual([{ name: "Minicode browser", kind: "web", app: "minicode", key }, { name: "Minicode browser", kind: "web", app: "minicode", key }]);
});
