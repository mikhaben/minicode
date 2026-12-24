import { expect, it } from "vitest";
import type { HostSession, HostSessionSummary, SessionsListEvent } from "@minicode/protocol";
import { applySessionListEvent, applySessionSync } from "./index";

const known: HostSession = {
  projectId: "project", createdAt: 0, updatedAt: 0, revision: 4, status: "running",
  session: { id: "session", harness: "codex", model: "codex:test", modelSettings: {},
    runtimeMode: "supervised", cwd: "/host/repo", title: "Work", busy: true,
    blocks: [{ id: "user", role: "user", text: "Do it" },
      { id: "reply", role: "assistant", text: "Work", streaming: true }] },
};

it("applies changed blocks in the explicit order and takes all other fields from the new value", () => {
  const result = applySessionSync(known, { kind: "delta", base: 4,
    value: { ...known, revision: 6, status: "idle", session: { ...known.session, busy: false, blocks: undefined } },
    blockIds: ["user", "reply", "done"],
    blocks: [{ id: "reply", role: "assistant", text: "Work done" }, { id: "done", role: "system", text: "Finished" }] });
  expect(result.kind).toBe("apply");
  if (result.kind !== "apply") throw new Error("expected applied sync");
  expect(result.next.revision).toBe(6);
  expect(result.next.status).toBe("idle");
  expect(result.next.session.busy).toBe(false);
  expect(result.next.session.blocks?.map((block) => block.text)).toEqual(["Do it", "Work done", "Finished"]);
  expect(result.next.session.blocks?.[0]).toBe(known.session.blocks?.[0]);
  expect(known.session.blocks?.[1].text).toBe("Work");
});

it("reorders and deletes blocks without keeping removed rows", () => {
  const result = applySessionSync(known, { kind: "delta", base: 4, value: { ...known, revision: 5 }, blockIds: ["reply"], blocks: [] });
  expect(result).toMatchObject({ kind: "apply", next: { session: { blocks: [known.session.blocks?.[1]] } } });
});

it("append_extends_block: assistant and reasoning suffixes preserve the previous snapshot", () => {
  const baseline = { ...known, session: { ...known.session, blocks: [
    { id: "reply", role: "assistant" as const, text: "Work", streaming: true },
    { id: "thought", role: "reasoning" as const, text: "Think" },
  ] } };
  const result = applySessionSync(baseline, { kind: "delta", base: 4, value: { ...baseline, revision: 5 }, blocks: [],
    appends: [{ blockId: "reply", from: 4, append: " done" }, { blockId: "thought", from: 5, append: " more" }] });
  expect(result).toMatchObject({ kind: "apply", next: { revision: 5, session: { blocks: [
    { id: "reply", text: "Work done", streaming: true }, { id: "thought", text: "Think more" },
  ] } } });
  expect(baseline.session.blocks.map(block => block.text)).toEqual(["Work", "Think"]);
});

it("append_non_ascii_text: from counts UTF-16 units, not bytes or Unicode code points", () => {
  const baseline = { ...known, session: { ...known.session, blocks: [{ id: "reply", role: "assistant" as const, text: "é😀" }] } };
  expect(applySessionSync(baseline, { kind: "delta", base: 4, value: { ...baseline, revision: 5 }, blocks: [],
    appends: [{ blockId: "reply", from: 3, append: " encore 🐈" }] })).toMatchObject({
    kind: "apply", next: { session: { blocks: [{ text: "é😀 encore 🐈" }] } },
  });
  for (const from of [2, 6]) expect(applySessionSync(baseline, { kind: "delta", base: 4, value: baseline, blocks: [],
    appends: [{ blockId: "reply", from, append: " wrong" }] })).toEqual({ kind: "resubscribe" });
});

it("refuses appends to missing or non-text-streaming blocks without partial mutation", () => {
  for (const blockId of ["missing", "user"]) expect(applySessionSync(known, { kind: "delta", base: 4, value: known, blocks: [],
    appends: [{ blockId: "reply", from: 4, append: " partial" }, { blockId, from: 5, append: " wrong" }] })).toEqual({ kind: "resubscribe" });
  expect(known.session.blocks?.[1].text).toBe("Work");
});

it("keeps the base order when the wire omits blockIds", () => {
  const result = applySessionSync(known, { kind: "delta", base: 4, value: { ...known, revision: 5 },
    blocks: [{ id: "reply", role: "assistant", text: "Done" }] });
  expect(result).toMatchObject({ kind: "apply", next: { session: { blocks: [known.session.blocks?.[0], { id: "reply", text: "Done" }] } } });
});

it("keeps block identity when only session metadata changes", () => {
  const result = applySessionSync(known, { kind: "delta", base: 4, value: { ...known, revision: 5 }, blocks: [] });
  expect(result.kind === "apply" && result.next.session.blocks).toBe(known.session.blocks);
});

it("an append burst stops re-reading older block ids after the first delta", () => {
  let olderIdReads = 0;
  const history = Array.from({ length: 400 }, (_, index) => ({
    get id() { olderIdReads++; return `older-${index}`; }, role: "assistant" as const, text: "Earlier output",
  }));
  let value: HostSession = { ...known, session: { ...known.session, blocks: [...history, ...known.session.blocks ?? []] } };
  for (let step = 0; step < 40; step++) {
    const result = applySessionSync(value, {
      kind: "delta", base: value.revision, value: { ...value, revision: value.revision + 1 },
      blocks: [], appends: [{ blockId: "reply", from: 4 + step, append: "." }],
    });
    if (result.kind !== "apply") throw new Error("expected applied sync");
    value = result.next;
  }
  expect(value.session.blocks?.[0]).toBe(history[0]);
  expect(value.session.blocks?.at(-1)?.text).toBe(`Work${".".repeat(40)}`);
  expect(olderIdReads).toBeLessThanOrEqual(history.length);
});

it("updates the right positions after a reorder and clears an explicit empty order", () => {
  const apply = (value: HostSession, changes: Omit<Extract<Parameters<typeof applySessionSync>[1], { kind: "delta" }>, "kind" | "base" | "value">) => {
    const result = applySessionSync(value, { kind: "delta", base: value.revision, value: { ...value, revision: value.revision + 1 }, ...changes });
    if (result.kind !== "apply") throw new Error("expected applied sync");
    return result.next;
  };
  const initial = apply(known, { blocks: [], appends: [{ blockId: "reply", from: 4, append: "." }] });
  const reordered = apply(initial, { blockIds: ["reply", "user"], blocks: [] });
  const appended = apply(reordered, { blocks: [], appends: [{ blockId: "reply", from: 5, append: "!" }] });
  expect(appended.session.blocks?.map(block => [block.id, block.text])).toEqual([["reply", "Work.!"], ["user", "Do it"]]);
  expect(initial.session.blocks?.map(block => block.id)).toEqual(["user", "reply"]);
  const emptied = apply(appended, { blockIds: [], blocks: [] });
  expect(emptied.session.blocks).toEqual([]);
  expect(apply(emptied, { blocks: [] }).session.blocks).toBe(emptied.session.blocks);
});

it("keeps last-occurrence resolution for a snapshot with duplicate ids", () => {
  const blocks = [...known.session.blocks!, { id: "reply", role: "assistant" as const, text: "Latest" }];
  const baseline = { ...known, session: { ...known.session, blocks } };
  const result = applySessionSync(baseline, { kind: "delta", base: 4, value: { ...baseline, revision: 5 }, blocks: [],
    appends: [{ blockId: "reply", from: 6, append: " text" }] });
  expect(result.kind === "apply" && result.next.session.blocks?.map(block => block.text)).toEqual(["Do it", "Latest text", "Latest text"]);
});

it("unchanged retains the exact known state and a snapshot supplies a fresh baseline", () => {
  expect(applySessionSync(known, { kind: "unchanged", revision: 4 })).toEqual({ kind: "apply", next: known });
  const fresh = { ...known, revision: 8 };
  expect(applySessionSync(undefined, { kind: "snapshot", value: fresh })).toEqual({ kind: "apply", next: fresh });
});

it("unknown, missing baselines, mismatched revisions and incomplete orders request resubscription", () => {
  for (const sync of [{ kind: "unknown" }, { kind: "unchanged", revision: 3 },
    { kind: "delta", base: 2, value: known, blocks: [] },
    { kind: "delta", base: 4, value: known, blocks: [], blockIds: ["missing"] }] as const)
    expect(applySessionSync(known, sync as Parameters<typeof applySessionSync>[1])).toEqual({ kind: "resubscribe" });
  expect(applySessionSync(undefined, { kind: "unchanged", revision: 4 })).toEqual({ kind: "resubscribe" });
});

const row: HostSessionSummary = { id: "first", projectId: "project", revision: 1,
  createdAt: 0, updatedAt: 0, status: "idle", harness: "codex", model: "codex:test",
  runtimeMode: "supervised", cwd: "/host/repo", title: "First" };
const second = { ...row, id: "second", title: "Second" };

it("replaces an upsert in place without mutating the prior rows", () => {
  const rows = [row, second];
  const changed = { ...row, revision: 2, title: "Changed" };
  expect(applySessionListEvent(rows, { kind: "upsert", session: changed }))
    .toEqual({ kind: "apply", rows: [changed, second] });
  expect(rows).toEqual([row, second]);
});

it("appends an upsert with a new id", () => {
  expect(applySessionListEvent([row], { kind: "upsert", session: second }))
    .toEqual({ kind: "apply", rows: [row, second] });
});

it("removes only the named session", () => {
  expect(applySessionListEvent([row, second], { kind: "remove", sessionId: row.id }))
    .toEqual({ kind: "apply", rows: [second] });
});

it("resubscribes for the unknown fallback", () => {
  expect(applySessionListEvent([row], { kind: "unknown" })).toEqual({ kind: "resubscribe" });
});

it("resubscribes for a raw newer event kind rather than reading a missing session", () => {
  const event = { kind: "newer_kind" } as unknown as SessionsListEvent;
  expect(applySessionListEvent([row], event)).toEqual({ kind: "resubscribe" });
});
