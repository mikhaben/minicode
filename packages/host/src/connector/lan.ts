export type LanRoute = { host: string; port: number; certSha256: string };

const OCTET = "(?:25[0-5]|2[0-4]\\d|1?\\d?\\d)";
const LAN_HOST = new RegExp(`^(?:[a-z\\d](?:[a-z\\d-]{0,61}[a-z\\d])?\\.local|(?:10\\.${OCTET}|192\\.168|172\\.(?:1[6-9]|2\\d|3[01]))\\.${OCTET}\\.${OCTET})$`, "i");

export function lanRoute(value: unknown): LanRoute | undefined {
  if (!value || typeof value !== "object") return undefined;
  const { host, port, certSha256 } = value as Record<string, unknown>;
  if (typeof host !== "string" || !LAN_HOST.test(host) || typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65_535
    || typeof certSha256 !== "string" || !/^[\da-f]{64}$/.test(certSha256)) return undefined;
  return { host, port, certSha256 };
}
