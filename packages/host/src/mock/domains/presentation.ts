import type { OpenSessionParams } from "@minicode/protocol";
import * as demo from "../fixtures/demo/presentation";
import * as empty from "../fixtures/empty/presentation";
import * as stress from "../fixtures/stress/presentation";
import type { MockContext, MockDomain } from "../state";

declare module "../state" {
  interface MockSlices {
    presentation: { focusedWindow?: string; cursor: number };
  }
}

const fixtures = { demo, empty, stress, agents: demo };

/** Live hint for any subscribed UI; sessions are created by the calling domain. */
export function openSession(ctx: MockContext, params: OpenSessionParams): void {
  const state = ctx.slice("presentation");
  ctx.publish("presentation.intents", () => true, {
    kind: "event", data: { type: "openSession", params }, cursor: String(++state.cursor),
  });
}

export const presentationDomain = {
  createSlice: () => ({ presentation: { cursor: 0 } }),
  methods: {
    "client.focus": (ctx, { window }) => {
      ctx.slice("presentation").focusedWindow = window;
      return { focused: true };
    },
  },
  topics: {
    "presentation.intents": (ctx, _params, sink) => {
      sink.snapshot(fixtures[ctx.scenario].snapshot, "");
      return { close() {} };
    },
  },
} satisfies MockDomain;
