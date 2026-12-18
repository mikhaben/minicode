import { createMockMinibot } from "./demo";
import { manualScheduler } from "./testing";
import { archivedChats } from "./summary";
import { initialState } from "./state";
import { SCENARIOS } from "./source";
import type { Scenario } from "./source";
function setup(scenario: Scenario = "needs-you") {
  const clock = manualScheduler();
  const source = createMockMinibot({ scenario, scheduler: clock });
  return { clock, source, state: source.getState, send: source.dispatch };
}
test.each([
  ["needs-you", "online", "pending", false],
  ["working", "online", "running", false],
  ["caught-up", "online", "done", false],
  ["first-run", "online", "pending", true],
  ["offline", "offline", "pending", false],
  ["connecting", "connecting", "pending", false],
])(
  "scenario %s keeps independent facts",
  (scenario, connection, release, firstRun) => {
    const { source, state } = setup(scenario as Scenario);
    expect(SCENARIOS).toContain(scenario);
    expect(state()).toMatchObject({
      connection: { kind: connection },
      release,
      firstRun,
    });
    if (firstRun) {
      expect(state().thread).toEqual([]);
      expect(state().tasks).toEqual([]);
    }
    source.dispose();
  },
);
test("opening steps change only at 1400 and 3400 ms, with no Up to date step", () => {
  const { clock, state } = setup("connecting");
  expect(state().connection).toEqual({ kind: "connecting", step: "reach" });
  clock.advance(1399);
  expect(state().connection).toEqual({ kind: "connecting", step: "reach" });
  clock.advance(1);
  expect(state().connection).toEqual({ kind: "connecting", step: "load" });
  clock.advance(1999);
  expect(state().connection).toEqual({ kind: "connecting", step: "load" });
  clock.advance(1);
  expect(state().connection).toEqual({ kind: "online" });
  expect(state().release).toBe("pending");
});
test("retry starts one sequence and disconnected commands do nothing", () => {
  const { clock, state, send } = setup("offline");
  const before = state();
  send({ type: "allow", always: true });
  send({ type: "deny" });
  send({ type: "send", text: "Hi" });
  expect(state()).toBe(before);
  send({ type: "retry" });
  send({ type: "retry" });
  expect(clock.pending()).toBe(2);
  clock.advance(1400);
  expect(state().connection).toEqual({ kind: "connecting", step: "load" });
  clock.advance(2000);
  expect(state().connection).toEqual({ kind: "online" });
});
test.each([false, true])(
  "allow once, always=%s, finishes release and notary exactly once",
  (always) => {
    const { clock, state, send } = setup();
    send({ type: "revoke", id: "field-notes" });
    send({ type: "allow", always });
    send({ type: "allow", always });
    send({ type: "deny" });
    expect(state().release).toBe("running");
    expect(clock.pending()).toBe(1);
    expect(state().alwaysAllowed.some((r) => r.id === "field-notes")).toBe(always);
    if (always)
      expect(state().alwaysAllowed[0]).toEqual({
        id: "field-notes",
        title: [{ code: "pnpm release:mac --skip-upload" }],
        where: "In Field Notes",
      });
    clock.advance(3399);
    expect(state().release).toBe("running");
    clock.advance(1);
    expect(state().release).toBe("done");
    expect(state().tasks.find((t) => t.id === "notary")).toMatchObject({
      status: { kind: "done", text: "Four of five poll every 20–30 s" },
      thread: [
        {
          kind: "bot",
          text: [
            {
              text: expect.stringMatching(
                /^Four of five poll every 20–30 seconds/,
              ),
            },
            { code: "notarytool submit --wait" },
            { text: expect.any(String) },
          ],
        },
      ],
    });
  },
);
test("deny replies once without pretending the release succeeded", () => {
  const { clock, state, send } = setup();
  send({ type: "deny" });
  const after = state();
  send({ type: "deny" });
  expect(state()).toBe(after);
  expect(state().release).toBe("denied");
  expect(state().thread.at(-1)).toMatchObject({
    kind: "bot",
    text: [
      {
        text: "OK, I won't run it. The notarize.sh fix is still in place if you want to release later.",
      },
    ],
  });
  clock.advance(3400);
  expect(state().release).toBe("denied");
});
test.each(["needs-you", "working"] as const)(
  "stop cancels the completion in %s",
  (scenario) => {
    const { clock, state, send } = setup(scenario);
    if (scenario === "needs-you") send({ type: "allow", always: false });
    send({ type: "stop" });
    expect(clock.pending()).toBe(0);
    clock.advance(10000);
    expect(state().release).toBe("stopped");
    expect(state().tasks.find((t) => t.id === "notary")?.status.kind).toBe(
      "run",
    );
  },
);
test("whitespace sends do nothing; quick sends each get one ordered reply", () => {
  const { clock, state, send } = setup();
  const before = state();
  send({ type: "send", text: "  \n " });
  expect(state()).toBe(before);
  expect(clock.pending()).toBe(0);
  send({ type: "send", text: "  One  " });
  clock.advance(100);
  send({ type: "send", text: "Two" });
  expect(
    state()
      .thread.slice(-2)
      .map((i) => ("text" in i ? i.text : null)),
  ).toEqual(["One", "Two"]);
  clock.advance(1099);
  expect(state().thread.at(-1)).toMatchObject({ kind: "user", text: "Two" });
  clock.advance(1);
  expect(state().thread.at(-1)).toMatchObject({
    kind: "bot",
    text: [{ text: "Got it. I'll get back to you here." }],
  });
  clock.advance(100);
  expect(
    state()
      .thread.slice(-2)
      .map((i) => i.kind),
  ).toEqual(["bot", "bot"]);
  expect(clock.pending()).toBe(0);
});
test("task sends and replies stay in that task, including after archive/delete", () => {
  const { clock, state, send } = setup();
  const main = state().thread;
  send({ type: "send", taskId: "lisbon", text: "Hi" });
  send({ type: "archive-task", taskId: "lisbon" });
  send({ type: "delete-archived", chatId: "lisbon" });
  clock.advance(1200);
  expect(state().thread).toBe(main);
  expect(state().tasks.find((t) => t.id === "lisbon")).toMatchObject({
    deleted: true,
    thread: expect.arrayContaining([
      { kind: "bot", id: expect.any(String), text: [{ text: "On it." }] },
    ]),
  });
  expect(archivedChats(state()).some((r) => r.id === "lisbon")).toBe(false);
});
test("fresh thread keeps other state, round-trips items, and routes late replies to the archive", () => {
  const { clock, state, send } = setup();
  send({ type: "send", text: "Hi" });
  const old = state();
  send({ type: "fresh-thread" });
  const freshId = state().threadId;
  expect(freshId).not.toBe(old.threadId);
  expect(state().thread).toEqual([]);
  for (const key of ["memory", "routines", "tasks", "mini", "chats"] as const)
    expect(state()[key]).toBe(old[key]);
  expect(archivedChats(state())[0]).toMatchObject({
    id: old.threadId,
    title: "Main thread, Yesterday – Today",
    when: "Archived just now",
  });
  clock.advance(1200);
  expect(state().thread).toEqual([]);
  expect(
    state()
      .archives.find((a) => a.id === old.threadId)
      ?.items.at(-1),
  ).toMatchObject({ kind: "bot" });
  send({ type: "restore-main", archiveId: old.threadId });
  expect(state().threadId).toBe(old.threadId);
  expect(state().thread.slice(0, -1)).toEqual(old.thread);
});
test("restoring main archives a non-empty current thread and late replies follow restored identity", () => {
  const { clock, state, send } = setup();
  const old = state().threadId;
  send({ type: "send", text: "Old" });
  send({ type: "fresh-thread" });
  send({ type: "send", text: "New" });
  const current = state().threadId;
  send({ type: "restore", chatId: old });
  clock.advance(1200);
  expect(state().thread.at(-1)).toMatchObject({ kind: "bot" });
  expect(
    state()
      .archives.find((a) => a.id === current)
      ?.items.map((i) => i.kind),
  ).toEqual(["user", "bot"]);
});
test("delete all hides records but retains their data and scheduled reply", () => {
  const { clock, state, send } = setup();
  send({ type: "send", text: "Hi" });
  const id = state().threadId;
  send({ type: "fresh-thread" });
  send({ type: "delete-all-archived" });
  clock.advance(1200);
  expect(archivedChats(state())).toEqual([]);
  expect(state().thread).toEqual([]);
  expect(state().archives.find((a) => a.id === id)).toMatchObject({
    deleted: true,
    items: expect.arrayContaining([
      {
        kind: "bot",
        id: expect.any(String),
        text: [{ text: "Got it. I'll get back to you here." }],
      },
    ]),
  });
  const before = state();
  send({ type: "restore-main", archiveId: id });
  expect(state()).toBe(before);
});
test("routine run and machine reconnect use their own deadlines and dedupe repeated presses", () => {
  const { clock, state, send } = setup();
  send({ type: "routine-run", id: "morning-brief" });
  send({ type: "routine-run", id: "morning-brief" });
  send({ type: "machine-reconnect", id: "air" });
  send({ type: "machine-reconnect", id: "air" });
  expect(clock.pending()).toBe(2);
  expect(state().routines[0].running).toBe("running");
  expect(state().machines.others[0]).toMatchObject({
    status: "connecting",
    via: "Connecting…",
  });
  clock.advance(1399);
  expect(state().machines.others[0].status).toBe("connecting");
  clock.advance(1);
  expect(state().machines.others[0]).toMatchObject({
    status: "online",
    via: "Over SSH · online",
  });
  clock.advance(199);
  expect(state().routines[0].running).toBe("running");
  clock.advance(1);
  expect(state().routines[0].running).toBe("ran");
});
test("SSH form validates, adds a connecting machine and completes after 1400", () => {
  const { clock, state, send } = setup();
  const machines = state().machines;
  send({ type: "machine-add", address: "studio.local" });
  expect(state().machines).toBe(machines);
  expect(state().forms.sshError).toBe("Use the form name@host");
  send({ type: "machine-add", address: "alex@studio.local" });
  expect(state().forms.sshError).toBeNull();
  expect(state().machines.others.at(-1)).toMatchObject({
    name: "studio.local",
    status: "connecting",
    via: "Over SSH · connecting",
  });
  clock.advance(1400);
  expect(state().machines.others.at(-1)).toMatchObject({
    status: "online",
    via: "Over SSH · online",
  });
});
test("dispose cancels every kind of callback and ignores future dispatches", () => {
  const { clock, state, send, source } = setup("connecting");
  // Exercise all scheduled effects on a separate online source sharing the clock.
  const online = createMockMinibot({ scenario: "working", scheduler: clock });
  online.dispatch({ type: "send", text: "Hi" });
  online.dispatch({ type: "routine-run", id: "morning-brief" });
  online.dispatch({ type: "machine-reconnect", id: "air" });
  source.dispose();
  online.dispose();
  expect(clock.pending()).toBe(0);
  const before = state(),
    other = online.getState();
  send({ type: "retry" });
  online.dispatch({ type: "deny" });
  clock.advance(10000);
  expect(state()).toBe(before);
  expect(online.getState()).toBe(other);
});
test("removed routines and machines cannot receive stale timer results after id reuse", () => {
  const { clock, state, send } = setup();
  send({ type: "routine-run", id: "morning-brief" });
  send({ type: "routine-delete", id: "morning-brief" });
  send({ type: "machine-reconnect", id: "air" });
  send({ type: "machine-remove", id: "air" });
  expect(clock.pending()).toBe(0);
  clock.advance(1600);
  expect(state().routines.some((r) => r.id === "morning-brief")).toBe(false);
  expect(state().machines.others).toEqual([]);
});
test("initial states are isolated from each other and fixtures", () => {
  const a = initialState("needs-you"),
    b = initialState("needs-you");
  a.memory.groups[0].items[0].text = "changed";
  expect(b.memory.groups[0].items[0].text).toBe(
    "Release builds run on Desk Mac; use Travel Mac for drafts",
  );
});
