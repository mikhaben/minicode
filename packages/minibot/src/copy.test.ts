import type { ReadState } from "@minicode/client";
import type { ConnectionState } from "@minicode/core";
import type { HostStatus } from "@minicode/host";
import { agentStatusOverlay, conversationQueueable, queuedMessageCopy } from "./copy";

const open: ConnectionState = { kind: "connected" }, live: ReadState<unknown> = { kind: "live", value: {} };
const reconnecting: ConnectionState = { kind: "connecting", progress: "Reconnecting" }, offline: ConnectionState = { kind: "offline" };

test("Read only replaces the status line only once the machine reads unreachable, never while it dials", () => {
  expect(agentStatusOverlay(live, reconnecting, false)).toBeUndefined();
  expect(agentStatusOverlay(live, { kind: "connecting", progress: "Connecting" }, false)).toBeUndefined();
  expect(agentStatusOverlay(live, offline, false)).toEqual({ label: "Read only", mark: "offline" });
  expect(agentStatusOverlay(live, { kind: "unpaired" }, false)).toEqual({ label: "Read only", mark: "offline" });
});

test("a copy that can't act says why instead of its status, and Connecting… only once the dial's notice shows", () => {
  const cases: [ReadState<unknown>, ConnectionState, ReturnType<typeof agentStatusOverlay>][] = [
    [{ kind: "stale", value: {}, cause: "offline" }, open, undefined],
    [{ kind: "stale", value: {}, cause: "offline" }, offline, { label: "Read only", mark: "offline" }],
    [{ kind: "stale", value: {}, cause: "saved" }, open, { label: "Read only", mark: "idle" }],
    [{ kind: "stale", value: {}, cause: "resync" }, open, undefined],
    [{ kind: "stale", value: {}, cause: "resync" }, reconnecting, undefined],
    [{ kind: "loading" }, open, undefined],
    [{ kind: "loading" }, { kind: "connecting", progress: "Connecting" }, { label: "Connecting…", mark: "run" }],
    [{ kind: "error", message: "environment_offline" }, reconnecting, { label: "Connecting…", mark: "run" }],
    [live, reconnecting, undefined],
    [live, offline, { label: "Read only", mark: "offline" }],
    [{ kind: "error", message: "forbidden", previous: {} }, open, undefined],
  ];
  expect(cases.map(([read, machine]) => agentStatusOverlay(read, machine, false))).toEqual(cases.map(([, , expected]) => expected));
});

test("a conversation that can take a queued message is never called Read only, whether the machine reads offline or only a saved copy shows", () => {
  const away: HostStatus = { kind: "reconnecting", attempt: 2, lastError: { reason: "unreachable", message: "No answer" }, nextRetryAt: null };
  const failed: HostStatus = { kind: "failed", reason: "unpaired", message: "Pair again" };
  expect(conversationQueueable(away, {})).toBe(true);
  expect(conversationQueueable(away, { archived: true })).toBe(false);
  expect(conversationQueueable(away, undefined)).toBe(false);
  expect(conversationQueueable(failed, {})).toBe(false);
  expect(conversationQueueable({ kind: "open", welcome: {} } as unknown as HostStatus, {})).toBe(false);
  expect(agentStatusOverlay(live, offline, true)).toBeUndefined();
  expect(agentStatusOverlay({ kind: "stale", value: {}, cause: "saved" }, offline, true)).toBeUndefined();
  expect(agentStatusOverlay({ kind: "stale", value: {}, cause: "saved" }, offline, false)).toEqual({ label: "Read only", mark: "offline" });
});

// Defects: the queue's state glued onto the message as one string, a paused queue or a steer that the note doesn't say, and
// another session's envelope shown in place of its words.
test("a queued message keeps its words apart from the note under them", () => {
  expect(queuedMessageCopy({ id: "q", text: "Summarize the findings." }, false)).toEqual({ text: "Summarize the findings.", note: "Queued" });
  expect(queuedMessageCopy({ id: "q", text: "Summarize the findings.", followUp: "steer" }, true)).toEqual({ text: "Summarize the findings.", note: "Queued · Paused · Steered" });
  expect(queuedMessageCopy({ id: "q", text: "<envelope>", agentMessages: [{ kind: "message", from: "Review", body: "Tests pass." }] } as never, false).text).toBe("Tests pass.");
});
