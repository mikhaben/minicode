import { createMockMinibot } from "./mock";
import { manualScheduler } from "./testing";
import { reduce } from "./reducer";
import { archivedChats } from "./summary";
import { initialState } from "./state";
const setup = () => {
  const clock = manualScheduler();
  const source = createMockMinibot({ scenario: "needs-you", scheduler: clock });
  return { clock, state: source.getState, send: source.dispatch };
};
test("the photo answer is accepted once, removing question and adding both messages", () => {
  const { state, send } = setup();
  send({
    type: "answer",
    taskId: "porto",
    choice: "2026-09-14 Lighthouse 001.heic",
  });
  const t = state().tasks.find((t) => t.id === "porto")!;
  expect(t.question).toBeNull();
  expect(t.status).toEqual({ kind: "run", text: "Renaming photos" });
  expect(t.thread.slice(-2)).toMatchObject([
    { kind: "user", text: "2026-09-14 Lighthouse 001.heic" },
    { kind: "bot", text: [{ text: "Renaming all 212 now, oldest first." }] },
  ]);
  send({
    type: "answer",
    taskId: "porto",
    choice: "Lighthouse 2026-09-14 001.heic",
  });
  expect(state().tasks.find((t) => t.id === "porto")).toBe(t);
});
test.each([false, true])(
  "new task preserves brief and context=%s",
  (withContext) => {
    const { state, send } = setup();
    const before = state();
    send({ type: "new-task", text: "  ", withContext });
    expect(state()).toBe(before);
    send({
      type: "new-task",
      text: "Compare the release scripts across every Tauri app we use",
      withContext,
    });
    expect(state().tasks[0]).toMatchObject({
      title: "Compare the release scripts across every Tauri a",
      tone: "t4",
      status: { kind: "run", text: "Starting" },
      when: "Just now",
      brief: "Compare the release scripts across every Tauri app we use",
      withContext,
    });
    expect(state().tasks[0].thread).toEqual(
      withContext
        ? [
            {
              kind: "bot",
              id: expect.any(String),
              text: [
                {
                  text: "I read the main thread, so I know about the Field Notes release and the Bergen trip.",
                },
              ],
            },
          ]
        : [],
    );
  },
);
test("archive only accepts done tasks; restore and deletion share the same records", () => {
  const { state, send } = setup();
  const initial = state();
  send({ type: "archive-task", taskId: "porto" });
  send({ type: "archive-task", taskId: "notary" });
  expect(state()).toBe(initial);
  const lisbon = state().tasks.find((t) => t.id === "lisbon")!;
  send({ type: "archive-task", taskId: "lisbon" });
  expect(archivedChats(state())[0]).toMatchObject({
    id: "lisbon",
    when: "Archived just now",
  });
  send({ type: "restore", chatId: "lisbon" });
  expect(state().tasks.find((t) => t.id === "lisbon")?.archived).toBe(false);
  send({ type: "archive-task", taskId: "lisbon" });
  send({ type: "delete-archived", chatId: "lisbon" });
  expect(archivedChats(state()).some((r) => r.id === "lisbon")).toBe(false);
  expect(
    state()
      .tasks.filter((t) => !t.archived && !t.deleted)
      .some((t) => t.id === "lisbon"),
  ).toBe(false);
  expect(state().tasks.find((t) => t.id === "lisbon")).toMatchObject({
    deleted: true,
    thread: lisbon.thread,
  });
  const deleted = state().tasks.find((t) => t.id === "lisbon");
  send({ type: "restore", chatId: "lisbon" });
  expect(state().tasks.find((t) => t.id === "lisbon")).toBe(deleted);
});
test("fixture archives are full records, not duplicate UI lists", () => {
  const { state } = setup();
  expect(archivedChats(state()).map((r) => r.id)).toEqual([
    "main",
    "hotels",
    "trail-reviews",
  ]);
  expect(state().archives[0].items).toEqual([
    { kind: "note", text: "Older messages are summarized" },
    { kind: "day", text: "2 Oct" },
  ]);
  expect(state().tasks.find((t) => t.id === "hotels")).toMatchObject({
    brief: "Hotels in Bergen for 14–18 Nov, near the station, under €140 a night",
    status: { kind: "done", text: "Archived" },
  });
  expect(state().tasks.find((t) => t.id === "trail-reviews")?.brief).toBe(
    "Draft replies to the two new Trail Planner App Store reviews",
  );
});
test("connector and pairing forms reject invalid input without modifying data", () => {
  const { state, send } = setup();
  const before = state();
  send({ type: "connector-add", url: "mcp.example.com" });
  expect(state().connectors).toBe(before.connectors);
  expect(state().forms.connectorError).toBe("Enter a full https:// address");
  send({ type: "connector-add", url: "http://mcp.example.com" });
  expect(state().connectors).toBe(before.connectors);
  send({ type: "connector-add", url: "https://mcp.example.com/sse" });
  expect(state().forms.connectorError).toBeNull();
  expect(state().connectors.at(-1)).toMatchObject({
    name: "mcp.example.com",
    desc: "Added by URL",
    icon: "link",
    color: "#3A3A40",
    allowed: false,
  });
  send({ type: "device-pair", code: "123456" });
  expect(state().machines).toBe(before.machines);
  expect(state().forms.pairError).toBe(
    "That code didn't work. Check it on the Mac and try again.",
  );
  send({ type: "device-pair", code: "418 207" });
  expect(state().forms.pairError).toBeNull();
  expect(state().machines.others.at(-1)).toMatchObject({
    name: "Studio Mac",
    via: "Paired just now · online",
    status: "online",
  });
});
test("memory mutations remove empty groups, preserve attribution and clear suggestions", () => {
  const { state, send } = setup();
  send({ type: "suggestion", keep: true });
  expect(state().memory.groups[0].items[0]).toMatchObject({
    text: "Prefers morning flights, even when they cost a little more",
    source: "From a side chat · Just now",
  });
  expect(state().memory.suggestion).toBeNull();
  send({ type: "memory-add", text: "Use UTC" });
  expect(state().memory.groups[0].items[0]).toMatchObject({
    text: "Use UTC",
    source: "You added · Just now",
  });
  send({
    type: "memory-edit",
    id: state().memory.groups[0].items[0].id,
    text: "Use Lisbon time",
  });
  expect(state().memory.groups[0].items[0].text).toBe("Use Lisbon time");
  send({ type: "memory-forget", id: state().memory.groups[2].items[0].id });
  expect(state().memory.groups.map((g) => g.name)).toEqual(["You", "Work"]);
  send({ type: "memory-forget-all" });
  expect(state().memory.groups).toEqual([]);
  expect(state().memory.suggestion).toBeNull();
  send({ type: "memory-add", text: "Still useful" });
  expect(state().memory.groups[0].items[0].text).toBe("Still useful");
});
test("forget all clears an unhandled suggestion too", () => {
  const { state, send } = setup();
  send({ type: "memory-forget-all" });
  expect(state().memory.suggestion).toBeNull();
});
test("mini name constraints, file undo and settings edits apply immediately", () => {
  const { state, send } = setup();
  send({ type: "mini", patch: { name: "Nova", persona: "Brief" } });
  expect(state().mini.name).toBe("Nova");
  send({ type: "mini", patch: { name: "" } });
  expect(state().mini.name).toBe("Nova");
  send({ type: "mini", patch: { name: "abcdefghijklmnopqrstuvwxyz" } });
  expect(state().mini.name).toBe("abcdefghijklmnopqrstuvwx");
  send({ type: "toggle-file-undo" });
  expect(state().fileUndone).toBe(true);
  send({ type: "toggle-file-undo" });
  expect(state().fileUndone).toBe(false);
  send({ type: "memory-learn", on: false });
  expect(state().memory.learn).toBe(false);
  send({ type: "connector", id: "connector-0", allowed: false });
  expect(state().connectors[0].allowed).toBe(false);
  send({ type: "plugin", id: "plugin-0", on: true });
  expect(state().plugins[0].on).toBe(true);
  send({ type: "approval", id: "approval-0", value: "Allow" });
  expect(state().approvals[0].value).toBe("Allow");
  send({ type: "chats", patch: { summarize: false } });
  expect(state().chats.summarize).toBe(false);
  send({ type: "notifications", patch: { quietFrom: "22:00" } });
  expect(state().notifications.quietFrom).toBe("22:00");
  send({ type: "engine", patch: { effort: "Low" } });
  expect(state().engine.effort).toBe("Low");
  send({ type: "machines", patch: { thisName: "Studio", autoUpdate: false } });
  expect(state().machines).toMatchObject({
    thisName: "Studio",
    autoUpdate: false,
  });
  send({ type: "devices", patch: { thisName: "Phone" } });
  expect(state().devices.thisName).toBe("Phone");
  send({ type: "device-revoke", id: "ipad" });
  expect(state().devices.paired.map((d) => d.id)).toEqual(["iphone"]);
});
test("reducer stays pure and retains unchanged slices", () => {
  const s = initialState("needs-you");
  const copy = structuredClone(s);
  const next = reduce(s, { type: "mini", patch: { name: "Nova" } });
  expect(s).toEqual(copy);
  expect(next.thread).toBe(s.thread);
  expect(next.memory).toBe(s.memory);
});
test("a fresh thread on an already empty thread archives nothing", () => {
  const { state, send } = setup();
  send({ type: "fresh-thread" });
  const archived = state().archives.length;
  send({ type: "fresh-thread" });
  expect(state().archives).toHaveLength(archived);
});
test("the release remembers whether it was allowed always or once", () => {
  for (const always of [true, false]) {
    const { state, send } = setup();
    send({ type: "allow", always });
    expect(state().releaseAlways).toBe(always);
  }
});
