import { describe, expect, it } from "vitest";
import { changedQueuedMessage, editHoldNotice, editHoldNow, followUpMethod, forceSteerable, queuedEditChanged, queuedEditTag, queuePosition, queuedSteers, sentPlace, steeringQueued, steerQueues, type EditHold } from "./followUp";

it("sends when idle, steers or queues while busy, and rewrites an edited resend", () => {
  expect(followUpMethod({ busy: false, behavior: "steer", harness: "claude" })).toBe("sessions.send");
  expect(followUpMethod({ busy: true, behavior: "steer", harness: "claude" })).toBe("sessions.steer");
  expect(followUpMethod({ busy: true, behavior: "queue", harness: "claude" })).toBe("sessions.queue");
  expect(followUpMethod({ busy: true, behavior: "steer", harness: "antigravity" })).toBe("sessions.steer");
  expect(followUpMethod({ busy: true, behavior: "steer", harness: "antigravity", resendEdited: true })).toBe("sessions.editLastTurn");
});

// Defects: a steered row that left the queue, or whose delivery failed (the queue paused) or whose
// turn ended, stays locked as "Steering…"; or an unmarked row reads as steering.
describe("steeringQueued", () => {
  const queue = { ids: ["a", "b"], running: true, paused: false };
  it("keeps the marked rows still queued while the turn runs and the queue goes on", () => {
    expect([...steeringQueued(["a", "gone"], queue)]).toEqual(["a"]);
    expect([...steeringQueued([], queue)]).toEqual([]);
  });
  it("gives every row back once the queue pauses or the turn ends", () => {
    expect([...steeringQueued(["a", "b"], { ...queue, paused: true })]).toEqual([]);
    expect([...steeringQueued(["a", "b"], { ...queue, running: false })]).toEqual([]);
  });
});

// Defects: the dialog names a position that counts only the user's rows, or names one for a message
// that left the queue.
it("names a queued message's place among every queued message", () => {
  expect(queuePosition(["agent", "a", "b"], "b")).toBe("3 of 3");
  expect(queuePosition(["agent", "a", "b"], "gone")).toBeUndefined();
});

// Defects: the edited row reads "Editing" while the idle queue waits behind it (the machine sends
// no held head), or reads waiting while a turn runs, the queue is paused or another row is first.
describe("queuedEditTag", () => {
  const queue = { ids: ["a", "b"], running: false, paused: false };
  it("says the queue waits once nothing runs and the edited message is first", () => {
    expect(queuedEditTag(queue, "a")).toBe("Queue waits for this edit");
  });
  it("says Editing otherwise", () => {
    expect(queuedEditTag({ ...queue, running: true }, "a")).toBe("Editing");
    expect(queuedEditTag({ ...queue, paused: true }, "a")).toBe("Editing");
    expect(queuedEditTag(queue, "b")).toBe("Editing");
  });
});

// Defects: an untouched edit kept as a duplicate draft when its message leaves the queue, or a
// changed one (text or files) dropped.
it("tells whether an edit changed a queued message's text or files", () => {
  const before = { text: "Run the tests", files: ["a.png"] };
  expect(queuedEditChanged(before, { text: "Run the tests ", files: ["a.png"] })).toBe(false);
  expect(queuedEditChanged(before, { text: "Run the tests twice", files: ["a.png"] })).toBe(true);
  expect(queuedEditChanged(before, { text: "Run the tests", files: [] })).toBe(true);
  expect(queuedEditChanged(before, { text: "Run the tests", files: ["b.png"] })).toBe(true);
});

// Defect: Force steer offered where nothing is left to force (Codex steers at once, Pi has
// already taken the message), or hidden where the steered message still waits in the queue.
it("offers Force steer only where a steered message waits for the harness's next step", () => {
  expect(forceSteerable("claude")).toBe(true);
  expect(forceSteerable("opencode")).toBe(true);
  expect(forceSteerable("codex")).toBe(false);
  expect(forceSteerable("pi")).toBe(false);
  expect(forceSteerable("antigravity")).toBe(false);
});

// Defects: a waiting Steer shows as a transcript bubble and then jumps into the queue (M1), a
// Codex steer shows in the queue it never enters, or a queued send shows ahead of the queue.
it("shows a sent message where the machine puts it", () => {
  expect((["claude", "opencode", "pi"] as const).every((harness) => steerQueues(harness))).toBe(true);
  expect(steerQueues("codex")).toBe(false);
  expect(steerQueues("antigravity")).toBe(false);
  expect(sentPlace({ busy: false, behavior: "steer", harness: "claude" })).toBe("transcript");
  expect(sentPlace({ busy: true, behavior: "queue", harness: "codex" })).toBe("queueLast");
  expect(sentPlace({ busy: true, behavior: undefined, harness: "claude" })).toBe("queueLast");
  expect(sentPlace({ busy: true, behavior: "steer", harness: "claude" })).toBe("queueFirst");
  expect(sentPlace({ busy: true, behavior: "steer", harness: "pi" })).toBe("queueFirst");
  expect(sentPlace({ busy: true, behavior: "steer", harness: "codex" })).toBe("transcript");
  expect(sentPlace({ busy: true, behavior: "steer", harness: "antigravity" })).toBe("transcript");
  expect(sentPlace({ busy: true, behavior: "steer", harness: "codex", compacting: true })).toBe("queueFirst");
  expect(sentPlace({ busy: true, behavior: "steer", harness: "claude", resendEdited: true })).toBe("transcript");
});

// Defects (H4): an edit reads as held after its connection dropped, after the session stopped
// showing the hold, or before the machine granted it; or it loses a hold the session simply has
// not shown yet.
describe("editHoldNow", () => {
  const first = {}, second = {};
  const held: EditHold = { kind: "held", connection: first, seen: false };
  it("keeps a granted hold until the session shows it, then until it stops showing it", () => {
    expect(editHoldNow(held, "q1", { connection: first, editingId: undefined })).toBe(held);
    const seen = editHoldNow(held, "q1", { connection: first, editingId: "q1" });
    expect(seen).toEqual({ kind: "held", connection: first, seen: true });
    expect(editHoldNow(seen, "q1", { connection: first, editingId: "q1" })).toBe(seen);
    expect(editHoldNow(seen, "q1", { connection: first, editingId: null })).toEqual({ kind: "unheld", elsewhere: false });
  });
  it("ends every hold, asked for or granted, with its connection", () => {
    expect(editHoldNow(held, "q1", { connection: second, editingId: "q1" })).toEqual({ kind: "unheld", elsewhere: false });
    expect(editHoldNow({ kind: "asking", connection: first }, "q1", { connection: second, editingId: "q1" })).toEqual({ kind: "unheld", elsewhere: false });
    const asking: EditHold = { kind: "asking", connection: first };
    expect(editHoldNow(asking, "q1", { connection: first, editingId: "q1" })).toBe(asking);
  });
  it("says only what an edit without a hold must know", () => {
    expect(editHoldNotice(held)).toBeUndefined();
    expect(editHoldNotice({ kind: "unheld", elsewhere: true })).toBe("Another device is editing this message.");
    expect(editHoldNotice({ kind: "unheld", elsewhere: false })).toMatch(/^Not held/);
  });
});

// Backend D275. Defects: the newer message taken from another refusal, or from one without it,
// so an edit opens a conflict against nothing; or the message the refusal carries ignored.
it("reads the newer message only from a changed-message refusal", () => {
  const newer = { id: "q1", text: "From the phone", attachments: [{ path: "/w/a.png", name: "a.png", mimeType: "image/png", kind: "image" as const, size: 1 }] };
  expect(changedQueuedMessage({ reason: "queued_message_changed", current: newer })).toEqual(newer);
  expect(changedQueuedMessage({ reason: "queued_message_changed" })).toBeUndefined();
  expect(changedQueuedMessage({ reason: "queue_held", current: newer })).toBeUndefined();
  expect(changedQueuedMessage(undefined)).toBeUndefined();
});

// Defects: a Steer the machine queued first for Claude, OpenCode or Pi reads as an ordinary queued
// message once the device forgot sending it; or Codex, which takes a steer at once, or a plain
// queued message counts as one.
it("queuedSteers names the Steers waiting for a harness that takes them at its next step", () => {
  const messages = [{ id: "s", followUp: "steer" as const }, { id: "q", followUp: "queue" as const }, { id: "n" }];
  for (const harness of ["claude", "opencode", "pi"] as const) expect(queuedSteers(messages, harness)).toEqual(["s"]);
  expect(queuedSteers(messages, "codex")).toEqual([]);
  expect(queuedSteers(messages, "antigravity")).toEqual([]);
});
