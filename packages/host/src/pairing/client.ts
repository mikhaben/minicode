import type { ConnectInfo, ConnectRefusal, DirectDial } from "../connector";
import { RequestFailure } from "../errors";
import type { LanRoute, LimitInfo } from "@minicode/protocol";
import { PairingError, parsePairingLink, socketUrl } from "./link";
import type { StorageLike } from "./store";

/** `name` and `icon` are the machine's own (`hostName` when it has no name), from the pairing answer. */
export type PairedHost = { deviceId: string; deviceToken: string; environmentId: string; baseUrl: string; name: string; icon?: string; lan?: LanRoute };
export type WebHost = Omit<PairedHost, "deviceToken" | "lan">;
export type FetchLike = (url: string, init: { method: string; headers: Record<string, string>; body?: string; signal?: AbortSignal }) => Promise<{ status: number; json(): Promise<unknown> }>;
/** The daemon's ticket refusals of a device token (backend/server/src/transport/http.rs:359-361, server/src/auth/devices.rs:218-222). */
const TOKEN_REFUSALS = new Set(["invalid_device_token", "device_expired"]);
type FetchOptions = { scheduler?: { setTimeout(fn: () => void, ms: number): unknown; clearTimeout(handle: unknown): void } };

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};
}
/** `signal` is the caller's own abort, as when the connector abandons the dial the ticket was for. */
async function post(fetch: FetchLike, url: string, headers: Record<string, string>, body?: string, token?: string, options: FetchOptions = {}, cookieTicket = false, signal?: AbortSignal): Promise<Record<string, unknown>> {
  const scheduler: NonNullable<FetchOptions["scheduler"]> = options.scheduler ?? { setTimeout: (fn, ms) => setTimeout(fn, ms), clearTimeout: handle => clearTimeout(handle as number) };
  const controller = new AbortController();
  const abandon = () => controller.abort();
  if (signal?.aborted) abandon(); else signal?.addEventListener("abort", abandon, { once: true });
  // CH3: pairing and ticket requests have a 12 s deadline, including the body.
  let timer: unknown;
  const timeout = new Promise<never>((_resolve, reject) => {
    timer = scheduler.setTimeout(() => { reject(new RequestFailure("timeout", "timeout: 12000 ms")); controller.abort(); }, 12_000);
  });
  try { return await Promise.race([request(), timeout]); }
  finally { scheduler.clearTimeout(timer); signal?.removeEventListener("abort", abandon); }
  async function request(): Promise<Record<string, unknown>> {
    let response: Awaited<ReturnType<FetchLike>>;
    try { response = await fetch(url, { method: "POST", headers, ...(body === undefined ? {} : { body }), signal: controller.signal }); }
    catch { throw new RequestFailure("unreachable", "Could not reach the host"); }
    if (response.status === 502 || response.status === 503 || response.status === 504) throw new RequestFailure("gateway", `Host request failed (HTTP ${response.status})`);
    if (response.status >= 500) throw new Error(`Host request failed (HTTP ${response.status})`);
    let data: Record<string, unknown>;
    try { data = record(await response.json()); } catch {
      if (response.status === 401 && cookieTicket) data = {};
      else if (response.status === 401 && token !== undefined) throw new Error("Host request failed (HTTP 401)");
      else throw new Error("Host returned an invalid response");
    }
    if (response.status === 200) return data;
    if (cookieTicket && (response.status === 401 || response.status === 403)) return { reason: "unpaired", message: `This browser needs pairing (${typeof data.reason === "string" ? data.reason : `HTTP ${response.status}`})` };
    // Only the daemon's own refusal ends a pairing, which the phones answer by deleting the token; a
    // 401 from anything else on the path, such as a TLS-intercepting proxy, is retried.
    if (response.status === 401 && token !== undefined) {
      if (typeof data.reason === "string" && TOKEN_REFUSALS.has(data.reason)) return { reason: "unpaired", message: `This device was unpaired (${data.reason})` };
      throw new Error("Host request failed (HTTP 401)");
    }
    if (response.status === 401 && data.reason === "invalid_pairing_code") throw new PairingError("code_rejected", "The code was used or expired");
    if (response.status === 400 || response.status === 413 || response.status === 429) {
      let message = typeof data.message === "string" ? data.message : `Host rejected the request (HTTP ${response.status})`;
      const value = record(data.limit);
      const limit: LimitInfo | undefined = typeof value.name === "string" && typeof value.max === "number" && Number.isSafeInteger(value.max) && value.max >= 0 && typeof value.actual === "number" && Number.isSafeInteger(value.actual) && value.actual >= 0
        ? { name: value.name, max: value.max, actual: value.actual } : undefined;
      if (limit) {
        const detail = `${limit.name}=${limit.max}, asked for ${limit.actual}`;
        if (!message.includes(detail)) message += ` (${detail})`;
      }
      if (token) message = message.split(token).join("[redacted]");
      if (typeof data.deviceToken === "string" && data.deviceToken) message = message.split(data.deviceToken).join("[redacted]");
      throw new PairingError(response.status !== 400 || data.code === "limit_exceeded" ? "limit_exceeded" : "bad_request", message, limit);
    }
    throw new Error(`Host request failed (HTTP ${response.status})`);
  }
}

function ticketInfo(url: string, data: Record<string, unknown>): ConnectInfo | ConnectRefusal {
  if (data.reason === "unpaired") return { reason: "unpaired", message: String(data.message) };
  if (typeof data.ticket !== "string" || !data.ticket) throw new Error("Host returned an invalid ticket response");
  return { url, ticket: data.ticket };
}

/** What a pairing answer says the machine is: its name, else its host name, else its address when the host name is empty (D252). */
function machineOf(data: Record<string, unknown>, baseUrl: string): { name: string; icon?: string } {
  const text = (value: unknown) => typeof value === "string" && value ? value : undefined;
  const icon = text(data.icon);
  return { name: text(data.name) ?? text(data.hostName) ?? baseUrl.replace(/^https?:\/\//, ""), ...(icon ? { icon } : {}) };
}

/**
 * `device.key` is the install's stable device key, so a re-pairing continues the same device (root
 * D07); `icon` and `updatedAt` are the device's own identity (D252); `app` is the app the device's
 * connections act for (backend D323).
 */
export function pairWithHost(fetch: FetchLike, link: string, device: { name: string; kind: "desktop" | "mobile" | "web"; app: string; key?: string; icon?: string; updatedAt?: number }, options?: FetchOptions): Promise<PairedHost> {
  let parsed: { baseUrl: string; code: string };
  try { parsed = parsePairingLink(link); } catch (error) { return Promise.reject(error); }
  const { baseUrl, code } = parsed;
  return post(fetch, `${baseUrl}/auth/pair`, { "Content-Type": "application/json" }, JSON.stringify({ code, device }), undefined, options).then(data => {
    if (typeof data.deviceId !== "string" || !data.deviceId || typeof data.deviceToken !== "string" || !data.deviceToken || typeof data.environmentId !== "string" || !data.environmentId)
      throw new Error("Host returned an invalid pairing response");
    return { deviceId: data.deviceId, deviceToken: data.deviceToken, environmentId: data.environmentId, baseUrl, ...machineOf(data, baseUrl) };
  });
}

export function pairedConnectInfo(fetch: FetchLike, host: PairedHost, options?: FetchOptions): (signal?: AbortSignal) => Promise<ConnectInfo | ConnectRefusal> {
  return signal => post(fetch, `${host.baseUrl}/auth/ticket`, { Authorization: `Bearer ${host.deviceToken}` }, undefined, host.deviceToken, options, false, signal)
    .then(data => ticketInfo(socketUrl(host.baseUrl), data));
}

export function pairedDirectDial(host: PairedHost): DirectDial {
  return { url: socketUrl(host.baseUrl), token: host.deviceToken };
}

/** Where a browser keeps its device key. */
export const DEVICE_KEY_STORAGE = "minicode.deviceKey.v1";
/** A device key's characters, as the backend accepts them (backend/server/src/auth/devices.rs `DEVICE_KEY_CHARS`). */
const DEVICE_KEY = /^[A-Za-z0-9_-]{22,64}$/;
const BASE64URL = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/** Base64url without padding (RFC 4648 §5). */
function base64url(bytes: Uint8Array): string {
  let out = "";
  for (let index = 0; index < bytes.length; index += 3) {
    const chunk = bytes.subarray(index, index + 3);
    const value = (chunk[0] << 16) | ((chunk[1] ?? 0) << 8) | (chunk[2] ?? 0);
    for (let digit = 0; digit <= chunk.length; digit++) out += BASE64URL[(value >> (18 - 6 * digit)) & 63];
  }
  return out;
}

/** Web Crypto's random source. Only the browser pairs through `pairWebHost`, so the shared runtimes' globals (D35) leave it out. */
declare const crypto: { getRandomValues<T extends Uint8Array>(array: T): T };

/**
 * This browser's stable device key (root D07): 128 random bits as 22 base64url characters,
 * created once and kept in `storage`, so pairing again continues the device's history.
 */
export function webDeviceKey(storage: StorageLike): string {
  const saved = storage.getItem(DEVICE_KEY_STORAGE);
  if (saved && DEVICE_KEY.test(saved)) return saved;
  const key = base64url(crypto.getRandomValues(new Uint8Array(16)));
  storage.setItem(DEVICE_KEY_STORAGE, key);
  return key;
}

export function pairWebHost(fetch: FetchLike, link: string, storage: StorageLike, options?: FetchOptions): Promise<WebHost> {
  let parsed: { baseUrl: string; code: string };
  let device: { name: string; kind: string; app: string; key: string };
  try {
    parsed = parsePairingLink(link);
    device = { name: "Minicode browser", kind: "web", app: "minicode", key: webDeviceKey(storage) };
  } catch (error) { return Promise.reject(error); }
  const { baseUrl, code } = parsed;
  return post(fetch, `${baseUrl}/auth/pair`, { "Content-Type": "application/json" }, JSON.stringify({ code, device }), undefined, options).then(data => {
    if (typeof data.deviceId !== "string" || !data.deviceId || typeof data.environmentId !== "string" || !data.environmentId) throw new Error("Host returned an invalid pairing response");
    return { deviceId: data.deviceId, environmentId: data.environmentId, baseUrl, ...machineOf(data, baseUrl) };
  });
}
export function webConnectInfo(fetch: FetchLike, baseUrl: string, options?: FetchOptions): (signal?: AbortSignal) => Promise<ConnectInfo | ConnectRefusal> {
  return signal => post(fetch, `${baseUrl}/auth/ticket`, {}, undefined, undefined, options, true, signal)
    .then(data => ticketInfo(socketUrl(baseUrl), data));
}
