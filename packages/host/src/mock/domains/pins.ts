import type { PinsView } from "@minicode/protocol";
import { pinnedFixtureIds } from "../sessionFixtures";
import type { MockContext, MockDomain } from "../state";

/** The app's pinned sessions, by id; deleting a session drops its pin (backend organization `pins.rs`). */
declare module "../state" { interface MockSlices { pins: Set<string> } }

export function pinsView(ctx: MockContext, projectId: string): PinsView {
  const sessions = ctx.slice("sessions");
  const sessionIds = [...ctx.slice("pins")].filter((id) => sessions.get(id)?.projectId === projectId).sort();
  return { projectId, sessionIds };
}
export function publishPins(ctx: MockContext, projectId: string): PinsView {
  const view = pinsView(ctx, projectId);
  ctx.publish("pins", (params) => params.projectId === projectId, { kind: "event", data: view, cursor: view.sessionIds.join(",") });
  return view;
}
export const pinsDomain = {
  createSlice: (scenario) => ({ pins: new Set(pinnedFixtureIds(scenario)) }),
  methods: {
    "pins.set": (ctx, { sessionId, pinned }) => {
      const session = ctx.slice("sessions").get(sessionId);
      if (!session) return ctx.fail("not_found", "session_not_found", `Unknown session ${sessionId}`);
      if (pinned) ctx.slice("pins").add(sessionId);
      else ctx.slice("pins").delete(sessionId);
      return publishPins(ctx, session.projectId);
    },
  },
  topics: {
    pins: (ctx, { projectId }, sink) => { const view = pinsView(ctx, projectId); sink.snapshot(view, view.sessionIds.join(",")); return { close() {} }; },
  },
} satisfies MockDomain;
