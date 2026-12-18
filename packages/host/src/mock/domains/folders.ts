import type { FoldersState, SessionFolder } from "@minicode/protocol";
import * as demo from "../fixtures/demo/folders";
import * as empty from "../fixtures/empty/folders";
import * as stress from "../fixtures/stress/folders";
import { localWorld } from "../worldDescriptor";
import { folderFixtures } from "../contextFixtures";
import type { MockContext, MockDomain } from "../state";

declare module "../state" { interface MockSlices { folders: { revisions: Map<string, number>; folders: SessionFolder[] } } }
const fixtures = { demo, empty, stress, agents: demo };
function projectState(ctx: MockContext, projectId: string): FoldersState {
  if (!ctx.slice("projects").some((project) => project.id === projectId)) ctx.fail("not_found", "project_not_found", `Unknown project ${projectId}`);
  const state = ctx.slice("folders");
  return { revision: state.revisions.get(projectId) ?? 0, folders: state.folders.filter((folder) => folder.projectId === projectId).sort((a, b) => a.sort - b.sort) };
}
function publish(ctx: MockContext, projectId: string): FoldersState {
  const { revisions } = ctx.slice("folders");
  revisions.set(projectId, (revisions.get(projectId) ?? 0) + 1);
  const state = projectState(ctx, projectId);
  ctx.publish("folders", (params) => params.projectId === projectId, { kind: "event", data: state, cursor: String(state.revision) });
  return state;
}
export function removeFolderMembers(ctx: MockContext, members: ReadonlySet<string>) {
  const state = ctx.slice("folders");
  const touched = new Set<string>();
  state.folders = state.folders.flatMap((folder) => {
    const previous = folder.sessionIds ?? [];
    const sessionIds = previous.filter((id) => !members.has(id));
    if (sessionIds.length === previous.length) return [folder];
    touched.add(folder.projectId);
    return sessionIds.length ? [{ ...folder, sessionIds }] : [];
  });
  for (const projectId of touched) publish(ctx, projectId);
}
export const foldersDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => {
    const { revision, folders = [] } = folderFixtures(fixtures[scenario].folders, world);
    return { folders: { revisions: new Map(folders.map((folder) => [folder.projectId, revision])), folders } };
  },
  methods: {
    "folders.upsert": (ctx, { folder }) => {
      projectState(ctx, folder.projectId);
      const state = ctx.slice("folders");
      const owner = state.folders.find((item) => item.id === folder.id);
      if (owner && owner.projectId !== folder.projectId) ctx.fail("bad_request", "folder_in_other_project", `Folder ${folder.id} belongs to another project`);
      const members = [...new Set(folder.sessionIds ?? [])];
      for (const id of members) {
        const session = ctx.slice("sessions").get(id);
        if (session && session.projectId !== folder.projectId) ctx.fail("bad_request", "session_in_other_project", `Session ${id} belongs to another project`);
      }
      state.folders = state.folders.filter((item) => item.id !== folder.id).map((item) => item.projectId === folder.projectId ? { ...item, sessionIds: (item.sessionIds ?? []).filter((id) => !members.includes(id)) } : item);
      state.folders.push({ ...structuredClone(folder), sessionIds: members });
      state.folders = state.folders.filter((item) => item.projectId !== folder.projectId || (item.sessionIds ?? []).length > 0);
      return publish(ctx, folder.projectId);
    },
    "folders.reorder": (ctx, { app, projectId, folderId, sessionIds, expectedRevision }) => {
      if (app != null && app !== ctx.app) ctx.fail("forbidden", "app_mismatch", `This connection is app ${ctx.app}, the call names app ${app}`);
      const current = projectState(ctx, projectId);
      const state = ctx.slice("folders");
      const folder = state.folders.find((item) => item.id === folderId);
      if (!folder) return ctx.fail("not_found", "folder_not_found", `Unknown folder ${folderId}`);
      if (folder.projectId !== projectId) ctx.fail("bad_request", "folder_in_other_project", `Folder ${folderId} belongs to another project`);
      if (current.revision !== expectedRevision) ctx.fail("conflict", "stale_folder_revision", `Expected folder revision ${expectedRevision}, current revision is ${current.revision}`);
      const previous = folder.sessionIds ?? [];
      const requested = new Set(sessionIds);
      if (requested.size !== sessionIds.length || previous.length !== requested.size || previous.some((id) => !requested.has(id)))
        ctx.fail("bad_request", "invalid_params", "Folder reorder requires each existing member exactly once");
      if (previous.every((id, index) => id === sessionIds[index])) return current;
      state.folders = state.folders.map((item) => item === folder ? { ...item, sessionIds } : item);
      return publish(ctx, projectId);
    },
    "folders.delete": (ctx, { projectId, folderId }) => {
      projectState(ctx, projectId);
      const state = ctx.slice("folders");
      state.folders = state.folders.filter((folder) => folder.projectId !== projectId || folder.id !== folderId);
      return publish(ctx, projectId);
    },
    "folders.assign": (ctx, { projectId, sessionId, folderId, sort }) => {
      const state = projectState(ctx, projectId);
      const session = ctx.slice("sessions").get(sessionId);
      if (session && session.projectId !== projectId) ctx.fail("bad_request", "session_in_other_project", `Session ${sessionId} belongs to another project`);
      const target = folderId ? (state.folders ?? []).find((folder) => folder.id === folderId) : undefined;
      if (folderId && !target) ctx.fail("not_found", "folder_not_found", `Unknown folder ${folderId}`);
      for (const folder of state.folders ?? []) folder.sessionIds = (folder.sessionIds ?? []).filter((id) => id !== sessionId);
      if (target) target.sessionIds!.splice(sort ?? target.sessionIds!.length, 0, sessionId);
      const folders = ctx.slice("folders");
      folders.folders = folders.folders.filter((folder) => folder.projectId !== projectId || (folder.sessionIds ?? []).length > 0);
      publish(ctx, projectId); return { ok: true };
    },
  }, topics: {
    folders: (ctx, { projectId }, sink) => { const state = projectState(ctx, projectId); sink.snapshot(state, String(state.revision)); return { close() {} }; },
  },
} satisfies MockDomain;
