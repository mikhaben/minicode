import type { PushPhone } from "@minicode/protocol";
import * as demo from "../fixtures/demo/push";
import type { MockContext, MockDomain } from "../state";

type Registered = PushPhone & { token: string };
declare module "../state" {
  interface MockSlices { push: { phones: Map<string, Registered> } }
}

/** Same refusals, in the same order, as the backend's `phone` and `check_token` (crates/features/push/src/lib.rs). */
function phone(ctx: MockContext): string {
  if (ctx.clientKind !== "mobile" || ctx.deviceId === undefined) return ctx.fail("forbidden", "push_phone_only", "Only a paired phone can register for alerts.");
  return ctx.deviceId;
}
const PUSH_TOKEN_BYTES = 256;
function checkToken(ctx: MockContext, token: string) {
  const bytes = new TextEncoder().encode(token).length;
  if (bytes > PUSH_TOKEN_BYTES) ctx.fail("limit_exceeded", "push_token_bytes", `A push token is too long: push_token_bytes=${PUSH_TOKEN_BYTES}, asked for ${bytes}`, { name: "push_token_bytes", max: PUSH_TOKEN_BYTES, actual: bytes });
  if (!/^Expo(nent)?PushToken\[.+\]$/.test(token)) ctx.fail("bad_request", "invalid_push_token", "Not an Expo push token.");
}

export const pushDomain = {
  createSlice: () => ({ push: { phones: new Map() } }),
  // The demo's machines already have phones registered, for the desktops' Phone alerts rows.
  initialize(ctx) {
    if (ctx.scenario !== "demo" && ctx.scenario !== "agents") return;
    for (const row of demo.phonesOf(ctx.app, ctx.world.remote)) ctx.slice("push").phones.set(row.deviceId, { ...row, token: `ExponentPushToken[${row.deviceId}]` });
  },
  methods: {
    "push.register": (ctx, { token, alerts }) => {
      const deviceId = phone(ctx);
      checkToken(ctx, token);
      const { phones } = ctx.slice("push");
      for (const [other, row] of phones) if (row.token === token && other !== deviceId) phones.delete(other);
      const device = ctx.slice("backend").devices.find(entry => entry.deviceId === deviceId);
      phones.set(deviceId, { deviceId, app: ctx.app, name: device?.name ?? deviceId, updatedAt: ctx.scheduler.now(), token, alerts });
      return {};
    },
    "push.unregister": ctx => {
      ctx.slice("push").phones.delete(phone(ctx));
      return {};
    },
    "push.status": (ctx, params) => {
      const app = params.app ?? ctx.app;
      return { phones: [...ctx.slice("push").phones.values()].filter(row => row.app === app).map(({ token: _token, ...row }) => row) };
    },
  },
  topics: {},
} satisfies MockDomain;
