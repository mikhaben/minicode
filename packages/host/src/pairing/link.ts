import type { LimitInfo } from "@minicode/protocol";

export class PairingError extends Error {
  constructor(readonly reason: "invalid_link" | "insecure_link" | "code_rejected" | "limit_exceeded" | "bad_request", message: string, readonly limit?: LimitInfo) {
    super(message);
    this.name = "PairingError";
  }
}

function invalid(): never { throw new PairingError("invalid_link", "Enter a valid host pairing link"); }

function ipv6(host: string): number[] | undefined {
  const pieces = host.split("::");
  if (pieces.length > 2) return;
  const groups = (part: string) => part ? part.split(":") : [];
  const left = groups(pieces[0]), right = groups(pieces[1] ?? "");
  if (![...left, ...right].every(group => /^[0-9a-f]{1,4}$/.test(group))) return;
  // RFC 4291: eight 16-bit groups, with :: replacing at least one group.
  const missing = 8 - left.length - right.length;
  if (pieces.length === 1 ? missing !== 0 : missing < 1) return;
  return [...left.map(group => parseInt(group, 16)), ...Array(missing).fill(0), ...right.map(group => parseInt(group, 16))];
}

export function isLoopbackUrl(url: string): boolean {
  const host = /^(?:https?|wss?):\/\/(\[[^\]]+\]|[^/:]+)/i.exec(url)?.[1].toLowerCase();
  if (!host) return false;
  if (host === "localhost" || host === "localhost.") return true;
  if (/^127\.[0-9]+\.[0-9]+\.[0-9]+$/.test(host)) return true;
  const groups = host.startsWith("[") ? ipv6(host.slice(1, -1)) : undefined;
  return !!groups && groups.slice(0, -1).every(group => group === 0) && groups[7] === 1;
}

function origin(value: string): string {
  const match = /^(https?):\/\/(\[[0-9a-f:]+\]|[a-z0-9.-]+)(?::([0-9]+))?$/i.exec(value);
  if (!match) invalid();
  const scheme = match[1].toLowerCase(), host = match[2].toLowerCase();
  if (scheme === "http" && host.replace(/\.$/, "") === "localhost") throw new PairingError("insecure_link", "Use 127.0.0.1 instead of localhost");
  let loopback = false;
  if (host.startsWith("[")) {
    const groups = ipv6(host.slice(1, -1));
    if (!groups) invalid();
    loopback = groups.slice(0, -1).every(group => group === 0) && groups[7] === 1;
  } else if (/^[0-9.]+$/.test(host)) {
    const octets = host.split(".");
    // RFC 3986 dec-octet grammar avoids browser-specific short, octal and hex IPv4 forms.
    if (octets.length !== 4 || !octets.every(part => /^(0|[1-9][0-9]{0,2})$/.test(part) && Number(part) <= 255)) invalid();
    loopback = Number(octets[0]) === 127;
  } else if (!host.replace(/\.$/, "").split(".").every(label => /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label))) invalid();
  const port = match[3] === undefined ? undefined : Number(match[3]);
  // TCP ports are unsigned 16-bit values (RFC 6335).
  if (port !== undefined && (!Number.isInteger(port) || port > 65535)) invalid();
  if (scheme !== "https" && !loopback) throw new PairingError("insecure_link", "Pairing requires HTTPS except on a loopback host");
  return `${scheme}://${host}${port === undefined || port === (scheme === "https" ? 443 : 80) ? "" : `:${port}`}`;
}

export function parsePairingLink(link: string): { baseUrl: string; code: string } {
  const match = /^(https?:\/\/[^/?#]+)\/pair\/?#code=([^&#]+)$/i.exec(link.trim());
  if (!match) invalid();
  const baseUrl = origin(match[1]);
  let code: string;
  try { code = decodeURIComponent(match[2]); } catch { invalid(); }
  if (!code || /\s/.test(code)) invalid();
  return { baseUrl, code };
}

export function socketUrl(baseUrl: string): string {
  return `${origin(baseUrl.replace(/\/$/, "")).replace(/^http/, "ws")}/ws`;
}
