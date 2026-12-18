import * as demo from "../fixtures/demo/backend";
import * as empty from "../fixtures/empty/backend";
import * as stress from "../fixtures/stress/backend";
import type { BackendDescription, BackendStatus, DeviceView, PairingQr } from "@minicode/protocol";
import { localWorld } from "../worldDescriptor";
import type { MockDomain } from "../state";
import { checkLimit } from "../../errors";

declare module "../state" {
  /** `identityAt`: when each device's name or icon last changed, by device id (D252). */
  interface MockSlices { backend: { description: BackendDescription; status: BackendStatus; revision: number; devices: DeviceView[]; identityAt: Record<string, number>; codes: number } }
}
const fixtures = { demo, empty, stress, agents: demo };
export const backendDomain = {
  initialize(ctx) {
    // Owner's sample uptime policy: three days and four hours on the injected clock.
    ctx.slice("backend").status.startedAt = ctx.scheduler.now() - (3 * 24 + 4) * 60 * 60 * 1000;
  },
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ backend: { description: { ...structuredClone(fixtures[scenario].description), homeDir: world.home, defaultCwd: world.home, environmentId: world.environmentId, bootId: world.environmentId === "mock-local" ? "mock-boot" : `mock-boot-${world.environmentId}`, ...(world.environmentId !== "mock-local" ? { platform: "linux", arch: "x86_64", hostName: "gateway" } : {}) }, status: { ...structuredClone(fixtures[scenario].status), bootId: world.environmentId === "mock-local" ? "mock-boot" : `mock-boot-${world.environmentId}` }, revision: 0, devices: world.environmentId === "mock-local" ? structuredClone(fixtures[scenario].devices.devices) : [], identityAt: {}, codes: 0 } }),
  methods: {
    "backend.ping": () => ({}),
    "backend.describe": (ctx) => ctx.slice("backend").description,
    "backend.identity.set": (ctx, params) => {
      const slice = ctx.slice("backend");
      if (params.clearName && params.name != null) ctx.fail("bad_request", "invalid_name", "Send a name or clear it, not both.");
      if (params.clearIcon && params.icon != null) ctx.fail("bad_request", "invalid_icon", "Send an icon or clear it, not both.");
      let name = slice.description.name ?? undefined;
      let icon = slice.description.icon ?? undefined;
      if (params.clearName) name = undefined;
      else if (params.name != null) {
        const trimmed = params.name.trim();
        // Same refusals as the backend's `backend.identity.set` (crates/core/runtime/src/backend).
        if (!trimmed || /\p{Cc}/u.test(trimmed)) ctx.fail("bad_request", "invalid_name", "A machine name needs visible characters and no control characters.");
        checkLimit("name_chars", 100, [...trimmed].length);
        name = trimmed;
      }
      if (params.clearIcon) icon = undefined;
      else if (params.icon != null) {
        if (!/^[a-z0-9-]{1,32}$/.test(params.icon)) ctx.fail("bad_request", "invalid_icon", "An icon id is 1 to 32 lowercase letters, digits or dashes.");
        icon = params.icon;
      }
      slice.description = { ...slice.description, name, icon };
      slice.status = { ...slice.status, name, icon };
      ctx.publish("backend.status", () => true, { kind: "event", data: slice.status, cursor: String(++slice.revision) });
      return { ...(name === undefined ? {} : { name }), ...(icon === undefined ? {} : { icon }) };
    },
    "auth.devices.list": ctx => ({ devices: structuredClone(ctx.slice("backend").devices) }),
    "auth.devices.revoke": (ctx, { deviceId }) => {
      const slice = ctx.slice("backend");
      if (!slice.devices.some(device => device.deviceId === deviceId)) ctx.fail("not_found", "unknown_device", "unknown device");
      slice.devices = slice.devices.filter(device => device.deviceId !== deviceId);
      ctx.publish("auth.devices", () => true, { kind: "event", data: { devices: structuredClone(slice.devices) }, cursor: String(++slice.revision) });
      return {};
    },
    "auth.devices.update": (ctx, { deviceId, name, icon }) => {
      // Same refusals, in the same order, as the backend's `auth.devices.update` (server/src/transport/mod.rs, server/src/auth/devices.rs `update`).
      if (ctx.deviceId !== undefined && ctx.deviceId !== deviceId) ctx.fail("forbidden", "other_device", "A paired device can change only its own name and icon.");
      let trimmed: string | undefined;
      if (name != null) {
        trimmed = name.trim();
        if (!trimmed) ctx.fail("bad_request", "invalid_device_name", "A device name can't be blank.");
        if (/\p{Cc}/u.test(trimmed)) ctx.fail("bad_request", "invalid_device_name", "A device name can't hold a control character.");
        const chars = [...trimmed].length;
        // `device_name_chars=64`: the backend's pairing policy, which a rename keeps (server/src/auth/devices.rs `DEVICE_NAME_CHARS`).
        if (chars > 64) ctx.fail("limit_exceeded", "invalid_device_name", `A device name is too long: device_name_chars=64, asked for ${chars}`, { name: "device_name_chars", max: 64, actual: chars });
      }
      if (icon != null && !/^[a-z0-9-]{1,32}$/.test(icon)) ctx.fail("bad_request", "invalid_icon", `${JSON.stringify(icon)} isn't an icon id: 1 to 32 of a-z, 0-9 and -.`);
      if (trimmed === undefined && icon == null) ctx.fail("bad_request", "nothing_to_update", "Give the device a name, an icon or both.");
      const slice = ctx.slice("backend");
      const device = slice.devices.find(entry => entry.deviceId === deviceId);
      if (!device) return ctx.fail("not_found", "unknown_device", "unknown device");
      if (trimmed !== undefined) device.name = trimmed;
      if (icon != null) device.icon = icon;
      ctx.publish("auth.devices", () => true, { kind: "event", data: { devices: structuredClone(slice.devices) }, cursor: String(++slice.revision) });
      // Stamped with the machine's time, as the backend stamps it (D252).
      slice.identityAt[deviceId] = ctx.scheduler.now();
      return { name: device.name, ...(device.icon == null ? {} : { icon: device.icon }), updatedAt: slice.identityAt[deviceId] };
    },
    "auth.pairing.create": (ctx, { base, tailscale }) => {
      // Same refusals as the backend's `auth.pairing.create` (server/src/transport/mod.rs, http.rs `pairing_base`).
      if ((base == null) === (tailscale !== true)) ctx.fail("bad_request", "pairing_base_required", "provide exactly one of base or tailscale: true");
      if (base != null && !/^https:\/\/[^/\\]+\/?$/.test(base)) ctx.fail("bad_request", "pairing_base_insecure", "pairing base must be an absolute HTTPS origin");
      const slice = ctx.slice("backend");
      const origin = base?.replace(/\/$/, "") ?? `https://${slice.description.hostName}.tail0mock.ts.net`;
      const code = `mock-code-${++slice.codes}`;
      const link = `${origin}/pair#code=${code}`;
      // RP3: a code lives five minutes.
      return { code, expiresAt: ctx.scheduler.now() + 300_000, link, qr: mockQr(link) };
    },
  },
  topics: {
    "auth.devices": (ctx, _params, sink) => {
      sink.snapshot({ devices: structuredClone(ctx.slice("backend").devices) }, String(ctx.slice("backend").revision));
      return { close() {} };
    },
    "backend.status": (ctx, _params, sink) => {
      sink.snapshot(ctx.slice("backend").status, String(ctx.slice("backend").revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;

/**
 * A QR-shaped matrix for `link`, in the backend's format (row-major '0'/'1', no quiet zone): finder
 * patterns, timing lines and modules derived from the link's characters. It is not a scannable code;
 * the mock has no QR encoder and adds no dependency for one.
 */
function mockQr(link: string): PairingQr {
  const size = 29;
  const cells: string[] = [];
  let seed = [...link].reduce((hash, char) => (hash * 31 + char.charCodeAt(0)) % 2147483647, 7);
  const finder = (x: number, y: number) => {
    const dx = x % (size - 7), dy = y % (size - 7);
    if (x >= 7 && x < size - 7 || y >= 7 && y < size - 7 || (x >= size - 7 && y >= size - 7)) return undefined;
    const ring = dx === 0 || dx === 6 || dy === 0 || dy === 6;
    const core = dx >= 2 && dx <= 4 && dy >= 2 && dy <= 4;
    return ring || core ? "1" : "0";
  };
  for (let y = 0; y < size; y++)
    for (let x = 0; x < size; x++) {
      const fixed = finder(x, y) ?? (x === 6 || y === 6 ? ((x + y) % 2 ? "0" : "1") : undefined);
      seed = (seed * 48271) % 2147483647;
      cells.push(fixed ?? (seed % 2 ? "1" : "0"));
    }
  return { size, modules: cells.join("") };
}
