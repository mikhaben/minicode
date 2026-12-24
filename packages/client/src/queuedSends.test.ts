import { expect, it } from "vitest";
import type { HostStatus } from "@minicode/host";
import type { HostSession, HostSessionSummary, SessionStatus } from "@minicode/protocol";
import { createQueuedSends, RECEIPT_WINDOW_MS, type QueuedSend, type QueuedSendOutcome, type QueuedSendStore } from "./queuedSends";
import type { IndexState, Lease } from "./types";

const ENV = "atlas";
const RECONNECTING: HostStatus = { kind: "reconnecting", attempt: 1, lastError: { reason: "unavailable", message: "Could not reach the host" }, nextRetryAt: null };
const OPEN = { kind: "open", welcome: { build: "test" } } as unknown as HostStatus;
const FAILED: HostStatus = { kind: "failed", reason: "unpaired", message: "Pair again" };
const project = { id: "p", name: "p", cwd: "/w" };
function row(id: string, change: { runId?: string | null; status?: SessionStatus; archived?: boolean } = {}): HostSessionSummary {
  const runId = change.runId === undefined ? "run-1" : change.runId;
  return {
    id, projectId: "p", title: id, cwd: "/w", harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised", status: change.status ?? "idle",
    revision: 1, createdAt: 1, updatedAt: 1, ...(runId === null ? {} : { latestTurn: { runId, state: "settled" } }), ...(change.archived ? { archived: true } : {}),
  } as HostSessionSummary;
}
const message = (text: string) => ({ sessionId: "s", text });

function world(saved: QueuedSend[] = [], clock = { now: 1_000 }) {
  const files = new Map(saved.map(send => [send.commandId, send]));
  const order: string[] = [];
  let sentWritesFail = false;
  const store: QueuedSendStore = {
    read: () => [...files.values()],
    put(send) {
      if (sentWritesFail && send.state === "sent") throw new Error("disk full");
      order.push(`put:${send.commandId}:${send.state}`); files.set(send.commandId, structuredClone(send));
    },
    remove(commandId) { order.push(`remove:${commandId}`); files.delete(commandId); },
    forget(environmentId) { for (const send of [...files.values()]) if (send.environmentId === environmentId) files.delete(send.commandId); },
  };
  let status = RECONNECTING;
  const statusListeners = new Set<(status: HostStatus) => void>();
  let probing = false;
  const probeListeners = new Set<(probing: boolean) => void>();
  const rows = [row("s")];
  let index: IndexState = { projects: [project], rows, rowsByProject: new Map([[project.id, rows]]), freshProjects: new Set(), loaded: true };
  const setRows = (rows: IndexState["rows"]) => ({ rows, rowsByProject: new Map([[project.id, rows]]) });
  const indexListeners = new Set<() => void>();
  const lease = (): Lease<IndexState> => ({ getSnapshot: () => index, subscribe(fn) { indexListeners.add(fn); return () => { indexListeners.delete(fn); }; }, release() {} });
  const delivered: { commandId: string; method: string; params: unknown; onDisk?: string }[] = [];
  const answers: ((outcome: QueuedSendOutcome) => void)[] = [];
  function make() {
    return createQueuedSends({
      store, index: lease, now: () => clock.now,
      machines: {
        status: () => status, subscribeStatus(_env, fn) { statusListeners.add(fn); return () => { statusListeners.delete(fn); }; },
        probing: () => probing, subscribeProbing(_env, fn) { probeListeners.add(fn); return () => { probeListeners.delete(fn); }; },
      },
      deliver(send) {
        order.push(`deliver:${send.commandId}`);
        delivered.push({ commandId: send.commandId, method: send.method, params: send.params, onDisk: files.get(send.commandId)?.state });
        return new Promise(resolve => answers.push(resolve));
      },
    });
  }
  const sends = make();
  return {
    sends, files, order, delivered, clock, relaunch: make,
    failSentWrites(fail: boolean) { sentWritesFail = fail; },
    setStatus(next: HostStatus) { status = next; for (const fn of [...statusListeners]) fn(next); },
    setProbing(next: boolean) { probing = next; for (const fn of [...probeListeners]) fn(next); },
    setIndex(change: Partial<IndexState>) { index = { ...index, ...change, ...(change.rows && setRows(change.rows)) }; for (const fn of [...indexListeners]) fn(); },
    open(rows: HostSessionSummary[] = index.rows as HostSessionSummary[]) {
      index = { ...index, ...setRows(rows), freshProjects: new Set([project.id]) };
      status = OPEN;
      for (const fn of [...statusListeners]) fn(OPEN);
      for (const fn of [...indexListeners]) fn();
    },
    async answer(outcome: QueuedSendOutcome) { answers.shift()!(outcome); await Promise.resolve(); await Promise.resolve(); },
  };
}
function queue(w: ReturnType<typeof world>, text: string, behavior?: "steer" | "queue") {
  return w.sends.queue({ environmentId: ENV, sessionId: "s", behavior, params: () => message(text) });
}

it("saves a busy Antigravity follow-up as steer or queue while reconnecting", () => {
  const w = world();
  w.setIndex({ rows: [{ ...row("s", { status: "running" }), harness: "antigravity" }] });
  expect(queue(w, "Now", "steer")?.method).toBe("sessions.steer");
  expect(queue(w, "Later", "queue")?.method).toBe("sessions.queue");
});
const sent = (commandId: string, sentAt: number): QueuedSend => ({
  commandId, environmentId: ENV, sessionId: "s", method: "sessions.send", params: message("on the wire"), queuedAt: 1, seen: { runId: "run-1", status: "idle" }, state: "sent", sentAt,
});

it("row: send while the machine is not open and not in a state that needs the user is saved as queued before it is shown", () => {
  const w = world();
  let onDiskWhenShown: string | undefined;
  w.sends.subscribe(() => { onDiskWhenShown ??= w.files.values().next().value?.state; });
  const view = queue(w, "Later")!;
  expect(onDiskWhenShown).toBe("queued");
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: view.commandId, phase: "queued", seen: { runId: "run-1", status: "idle" }, method: "sessions.send" }]);
  w.setStatus(FAILED);
  expect(queue(w, "Needs the user")).toBeUndefined();
  w.setStatus(OPEN);
  w.sends.discard(view.commandId);
  expect(queue(w, "Open machine")).toBeUndefined();
  expect(w.files.size).toBe(0);
});

it("a message sent on an open machine behind a waiting one joins the queue, and each goes once in order after the list is fresh", async () => {
  const w = world();
  const first = queue(w, "Before")!;
  w.setStatus(OPEN);
  const second = queue(w, "After")!;
  expect(second).toMatchObject({ phase: "queued", method: "sessions.queue" });
  expect(w.delivered).toEqual([]);
  w.open();
  expect(w.delivered.map(item => item.commandId)).toEqual([first.commandId]);
  w.setIndex({ rows: [row("s", { runId: "run-new", status: "running" })] });
  await w.answer({ kind: "accepted" });
  await w.answer({ kind: "accepted" });
  expect(w.delivered.map(item => item.commandId)).toEqual([first.commandId, second.commandId]);
  expect(w.sends.getSnapshot().map(send => send.phase)).toEqual(["accepted", "accepted"]);
});

it("a message queued while the one ahead is on its way follows it without its own comparison", async () => {
  const w = world();
  const first = queue(w, "First")!;
  w.open();
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: first.commandId, phase: "sending" }]);
  const second = queue(w, "Second")!;
  w.setIndex({ rows: [row("s", { runId: "run-new", status: "running" })] });
  await w.answer({ kind: "accepted" });
  expect(w.delivered.map(item => item.commandId)).toEqual([first.commandId, second.commandId]);
});

it("a message sent while an open socket is being checked waits, and a healthy answer sends it once with no new list", () => {
  const w = world();
  w.open();
  w.setProbing(true);
  expect(w.sends.holds({ environmentId: ENV, sessionId: "s" })).toBe(true);
  const saved = queue(w, "During the check")!;
  expect(saved).toMatchObject({ phase: "queued", seen: { runId: "run-1", status: "idle" } });
  expect(w.delivered).toEqual([]);
  w.setProbing(false);
  expect(w.delivered).toMatchObject([{ commandId: saved.commandId, onDisk: "sent" }]);
  expect(w.sends.holds({ environmentId: ENV, sessionId: "s" })).toBe(true);
});

it("a message sent while the socket is being checked is compared with the fresh list when the check drops the socket", () => {
  const w = world();
  w.open();
  w.setProbing(true);
  const saved = queue(w, "During the check")!;
  w.setStatus(RECONNECTING);
  w.setIndex({ freshProjects: new Set() });
  w.setProbing(false);
  w.setStatus(OPEN);
  expect(w.delivered).toEqual([]);
  w.open([row("s", { runId: "run-2", status: "running" })]);
  expect(w.delivered).toEqual([]);
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: saved.commandId, phase: "held" }]);
});

it("a message compared through the conversation it was written against sends when the fresh row carries the same last run", () => {
  const w = world();
  w.setIndex({ rows: [] });
  const observed = { revision: 3, runId: "run-1", status: "idle", session: {} } as unknown as HostSession;
  const saved = w.sends.queue({ environmentId: ENV, sessionId: "s", behavior: undefined, observed, params: () => message("Against the transcript") })!;
  expect(saved.seen).toEqual({ runId: "run-1", status: "idle" });
  w.open([row("s")]);
  expect(w.delivered.map(item => item.commandId)).toEqual([saved.commandId]);
});

it("an unconfirmed or refused message does not hold back a new message on an open machine", async () => {
  const w = world();
  queue(w, "Refused");
  w.open();
  await w.answer({ kind: "refused", error: "no" });
  expect(queue(w, "Live")).toBeUndefined();
  w.sends.discard(w.sends.getSnapshot()[0]!.commandId);
  w.setStatus(RECONNECTING);
  queue(w, "Lost");
  w.open();
  await w.answer({ kind: "uncertain", error: "socket closed" });
  expect(queue(w, "Live")).toBeUndefined();
});

it("accepts a message while an open machine is resyncing and sends once the session list is fresh", () => {
  const w = world();
  w.setStatus(OPEN);
  const saved = w.sends.queue({ environmentId: ENV, sessionId: "s", behavior: undefined, resyncing: true, params: () => message("During catch-up") });
  expect(saved?.phase).toBe("queued");
  expect(w.delivered).toEqual([]);
  w.open();
  w.setIndex({});
  expect(w.delivered).toMatchObject([{ commandId: saved!.commandId, params: message("During catch-up") }]);
});

it("row: app killed and relaunched while queued still shows it as queued", () => {
  const w = world();
  const view = queue(w, "Survive the restart")!;
  const again = w.relaunch();
  expect(again.getSnapshot()).toMatchObject([{ commandId: view.commandId, phase: "queued", params: message("Survive the restart") }]);
});

it("row: machine opens with the same run id and status, so it is saved as sent, then sent once with the saved command id, and removed on acceptance", async () => {
  const w = world();
  const view = queue(w, "Go")!;
  expect(w.delivered).toEqual([]);
  w.open();
  expect(w.delivered).toEqual([{ commandId: view.commandId, method: "sessions.send", params: message("Go"), onDisk: "sent" }]);
  expect(w.order).toEqual([`put:${view.commandId}:queued`, `put:${view.commandId}:sent`, `deliver:${view.commandId}`]);
  w.setIndex({});
  expect(w.delivered).toHaveLength(1);
  await w.answer({ kind: "accepted" });
  expect(w.files.size).toBe(0);
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: view.commandId, phase: "accepted" }]);
  w.sends.settle(view.commandId);
  expect(w.sends.getSnapshot()).toEqual([]);
});

it.each([
  ["a different run id", row("s", { runId: "run-2" })],
  ["a different status", row("s", { status: "running" })],
  ["an archived session", row("s", { archived: true })],
])("row: machine opens and the row differs (%s), so it is held with nothing sent", (_case, changed) => {
  const w = world();
  const view = queue(w, "Stale instruction")!;
  w.open([changed]);
  expect(w.delivered).toEqual([]);
  expect(w.files.get(view.commandId)?.state).toBe("held");
  expect(w.sends.getSnapshot()).toMatchObject([{ phase: "held" }]);
  expect(w.relaunch().getSnapshot()).toMatchObject([{ phase: "held" }]);
});

it("row: a held message is never sent without the user, and Send sends it once with its command id", async () => {
  const w = world();
  const view = queue(w, "Held")!;
  w.open([row("s", { runId: "run-2" })]);
  w.setIndex({ rows: [row("s")] });
  expect(w.delivered).toEqual([]);
  w.sends.send(view.commandId);
  expect(w.delivered).toEqual([{ commandId: view.commandId, method: "sessions.send", params: message("Held"), onDisk: "sent" }]);
});

it("row: machine opens and the fresh list has no row for the session, so the entry is deleted; a list not yet fresh proves nothing", () => {
  const w = world();
  queue(w, "Gone");
  w.setStatus(OPEN);
  w.setIndex({ rows: [] });
  expect(w.files.size).toBe(1);
  w.open([]);
  expect(w.files.size).toBe(0);
  expect(w.sends.getSnapshot()).toEqual([]);
  expect(w.delivered).toEqual([]);
});

it("row: several messages to one conversation go in the order queued, each after the one before was accepted, and only the first is compared", async () => {
  const w = world();
  const first = queue(w, "One", "steer")!, second = queue(w, "Two", "steer")!, third = queue(w, "Three", "steer")!;
  expect([first.method, second.method, third.method]).toEqual(["sessions.send", "sessions.queue", "sessions.queue"]);
  w.open();
  expect(w.delivered.map(item => item.commandId)).toEqual([first.commandId]);
  w.setIndex({ rows: [row("s", { runId: "run-new", status: "running" })] });
  await w.answer({ kind: "accepted" });
  expect(w.delivered.map(item => item.commandId)).toEqual([first.commandId, second.commandId]);
  await w.answer({ kind: "accepted" });
  expect(w.delivered.map(item => item.commandId)).toEqual([first.commandId, second.commandId, third.commandId]);
});

it("row: several messages queued in the same millisecond keep their order across a relaunch that reads the files in another order", () => {
  const w = world();
  const ids = ["One", "Two", "Three"].map(text => queue(w, text)!.commandId);
  w.sends.dispose();
  const reversed = [...w.files.entries()].reverse();
  w.files.clear();
  for (const [id, send] of reversed) w.files.set(id, send);
  const again = w.relaunch();
  expect(again.getSnapshot().map(send => send.commandId)).toEqual(ids);
  w.open();
  expect(w.delivered.map(item => item.commandId)).toEqual([ids[0]]);
});

it("row: several messages to one conversation whose first is held are all held", () => {
  const w = world();
  queue(w, "One"); queue(w, "Two");
  w.open([row("s", { status: "running" })]);
  expect(w.delivered).toEqual([]);
  expect(w.sends.getSnapshot().map(send => send.phase)).toEqual(["held", "held"]);
  expect([...w.files.values()].map(send => send.state)).toEqual(["held", "held"]);
});

it("row: written to a socket with no answer, then killed and relaunched, it is uncertain with a manual Retry under the same id, never queued, held or sent on its own", async () => {
  const w = world([sent("on-wire", 900)]);
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: "on-wire", phase: "uncertain", retryable: true }]);
  w.open([row("s", { runId: "run-2", status: "running" })]);
  expect(w.delivered).toEqual([]);
  expect(w.files.get("on-wire")?.state).toBe("sent");
  w.sends.send("on-wire");
  expect(w.delivered).toEqual([{ commandId: "on-wire", method: "sessions.send", params: message("on the wire"), onDisk: "sent" }]);
  await w.answer({ kind: "accepted" });
  expect(w.files.size).toBe(0);
});

it("row: a sent entry older than the receipt window offers no Retry, only Discard", () => {
  const clock = { now: 1_000 + RECEIPT_WINDOW_MS };
  const w = world([sent("old", 1_000)], clock);
  w.open();
  expect(w.sends.getSnapshot()).toMatchObject([{ phase: "uncertain", retryable: false }]);
  w.sends.send("old");
  expect(w.delivered).toEqual([]);
  expect(w.sends.discard("old")).toMatchObject({ commandId: "old" });
  expect(w.files.size).toBe(0);
});

it("row: the daemon refuses it, so it shows refused and its file is removed only when the user dismisses it", async () => {
  const w = world();
  const view = queue(w, "Refused")!;
  w.open();
  await w.answer({ kind: "refused", error: "Session not found" });
  expect(w.sends.getSnapshot()).toMatchObject([{ phase: "refused", error: "Session not found" }]);
  expect(w.files.has(view.commandId)).toBe(true);
  w.sends.discard(view.commandId);
  expect(w.files.size).toBe(0);
});

it("row: Cancel or Discard removes the file and hands back the message; a message on its way cannot be taken back", async () => {
  const w = world();
  const view = queue(w, "Cancel me")!;
  expect(w.sends.discard(view.commandId)).toMatchObject({ params: message("Cancel me") });
  expect(w.files.size).toBe(0);
  const going = queue(w, "Going")!;
  w.open();
  expect(w.sends.discard(going.commandId)).toBeUndefined();
  expect(w.files.get(going.commandId)?.state).toBe("sent");
});

it("row: machine disconnected or unpaired deletes its entries and nothing of another machine's", () => {
  const w = world();
  queue(w, "Mine");
  w.files.set("other", { ...sent("other", 1), environmentId: "borealis" });
  w.sends.forget(ENV);
  expect([...w.files.keys()]).toEqual(["other"]);
  expect(w.sends.getSnapshot().filter(send => send.environmentId === ENV)).toEqual([]);
});

it("row: an uncertain message the session already shows is settled instead of offered for Retry", () => {
  const w = world([sent("arrived", 900)]);
  w.sends.settle("arrived");
  expect(w.files.size).toBe(0);
  expect(w.sends.getSnapshot()).toEqual([]);
});

it("a message whose sent state cannot be saved is never handed to the runner", () => {
  const w = world();
  const view = queue(w, "Unsaved")!;
  const failing = createQueuedSends({
    store: { read: () => [{ ...view, state: "queued" }], put() { throw new Error("disk full"); }, remove() {}, forget() {} },
    index: () => ({ getSnapshot: () => ({ projects: [project], rows: [row("s")], freshProjects: new Set(["p"]), loaded: true }), subscribe: () => () => {}, release() {} }),
    machines: { status: () => OPEN, subscribeStatus: () => () => {} },
    deliver: () => { throw new Error("must not be called"); },
  });
  expect(failing.getSnapshot()).toMatchObject([{ phase: "queued", error: "This phone could not save the message before sending it." }]);
});

it("a message queued after an earlier delivery was accepted is compared with its fresh row, not let through as part of the old chain", async () => {
  const w = world();
  const first = queue(w, "First")!;
  w.open();
  await w.answer({ kind: "accepted" });
  w.sends.settle(first.commandId);
  w.setStatus(RECONNECTING);
  w.setIndex({ freshProjects: new Set() });
  const second = queue(w, "Second")!;
  w.open([row("s", { runId: "run-9", status: "running" })]);
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: second.commandId, phase: "held" }]);
  expect(w.delivered).toHaveLength(1);
});

it("a message queued after an earlier delivery was accepted is not sent to a session archived since", async () => {
  const w = world();
  queue(w, "First");
  w.open();
  await w.answer({ kind: "accepted" });
  w.setStatus(RECONNECTING);
  w.setIndex({ freshProjects: new Set() });
  queue(w, "Second");
  w.open([row("s", { archived: true })]);
  expect(w.delivered).toHaveLength(1);
});

it("after an uncertain head is discarded, the message behind it is compared with its fresh row", async () => {
  const w = world();
  const first = queue(w, "One")!;
  queue(w, "Two");
  w.open();
  w.setStatus(RECONNECTING);
  await w.answer({ kind: "uncertain", error: "No answer" });
  w.sends.discard(first.commandId);
  w.open([row("s", { runId: "run-9" })]);
  expect(w.delivered).toHaveLength(1);
  expect(w.sends.getSnapshot()).toMatchObject([{ phase: "held" }]);
});

it("a head whose sent state could not be saved gives the message behind it no pass: after the head is discarded it is compared with its fresh row", () => {
  const w = world();
  const first = queue(w, "One")!;
  const second = queue(w, "Two")!;
  w.failSentWrites(true);
  w.open();
  expect(w.delivered).toEqual([]);
  w.sends.discard(first.commandId);
  w.failSentWrites(false);
  w.open([row("s", { runId: "run-9", status: "running" })]);
  expect(w.delivered).toEqual([]);
  expect(w.sends.getSnapshot()).toMatchObject([{ commandId: second.commandId, phase: "held" }]);
});
