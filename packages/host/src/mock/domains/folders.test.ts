import type { FoldersState } from "@minicode/protocol";
import { expect, it } from "vitest";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { WORLD } from "../world";

function fixture() {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id;
  const otherProject = WORLD.demo[1].id;
  const read = (project: string) => {
    let state: FoldersState | undefined;
    const subscription = host.subscribe("folders", { projectId: project }, {
      snapshot(value) { state = value; }, event() {},
    });
    scheduler.advance(0);
    subscription.close();
    if (!state) throw new Error("Expected a folders snapshot");
    return state;
  };
  return { host, projectId, otherProject, read };
}

it("keeps a project's folder revision independent of other projects", async () => {
  const { host, projectId, otherProject, read } = fixture();
  const before = read(projectId);
  const elsewhere = await host.call("folders.upsert", {
    folder: { id: "other", projectId: otherProject, name: "Other", sort: 0, collapsed: false, sessionIds: ["blank"] },
  });
  expect(read(projectId)).toEqual(before);
  const reordered = await host.call("folders.reorder", {
    projectId, folderId: "folder-review", sessionIds: ["session-9", "session-6"], expectedRevision: before.revision,
  });
  expect(reordered).toMatchObject({ revision: before.revision + 1, folders: [
    before.folders![0], { ...before.folders![1], sessionIds: ["session-9", "session-6"] },
  ] });
  expect(read(projectId)).toEqual(reordered);
  expect(read(otherProject)).toEqual(elsewhere);
});

it.each(["append", "move"])("keeps all folders and the revision when a stale reorder follows an %s", async (change) => {
  const { host, projectId, read } = fixture();
  const saved = await host.call("folders.upsert", {
    folder: { id: "target", projectId, name: "Target", sort: 5, collapsed: true, sessionIds: ["hidden", "b", "c"] },
  });
  const drag = { projectId, folderId: "target", sessionIds: ["hidden", "c", "b"], expectedRevision: saved.revision };
  if (change === "append") {
    await host.call("folders.assign", { projectId, sessionId: "new", folderId: "target" });
  } else {
    await host.call("folders.upsert", { folder: {
      id: "new-folder", name: "New folder", projectId, sort: 6, collapsed: false, sessionIds: ["hidden"],
    } });
  }
  const current = read(projectId);
  expect(current.revision).toBe(saved.revision + 1);
  await expect(host.call("folders.reorder", drag)).rejects.toMatchObject({
    wire: { code: "conflict", reason: "stale_folder_revision" },
  });
  expect(read(projectId)).toEqual(current);
});

it("refuses an invalid permutation and leaves an identical reorder unchanged", async () => {
  const { host, projectId, read } = fixture();
  const before = read(projectId);
  const current = { projectId, folderId: "folder-review", expectedRevision: before.revision };
  for (const sessionIds of [["session-6"], ["session-6", "session-6"], ["session-6", "session-3"]]) {
    await expect(host.call("folders.reorder", { ...current, sessionIds })).rejects.toMatchObject({
      wire: { code: "bad_request", reason: "invalid_params" },
    });
  }
  const unchanged = { ...current, sessionIds: ["session-6", "session-9"] };
  await expect(host.call("folders.reorder", { ...unchanged, app: "minibot" })).rejects.toMatchObject({
    wire: { code: "forbidden", reason: "app_mismatch" },
  });
  expect(await host.call("folders.reorder", unchanged)).toEqual(before);
  expect(read(projectId)).toEqual(before);
});
