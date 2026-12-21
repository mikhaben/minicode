import { isKnownBlock, type SessionFile } from "@minicode/protocol";
import type { MockContext, MockDomain } from "../state";

function lineage(ctx: MockContext, sessionId: string): Set<string> {
  const sessions = [...ctx.slice("sessions").values()];
  const ids = new Set([sessionId]);
  for (let grew = true; grew;) {
    grew = false;
    for (const value of sessions) {
      const parent = value.session.parentSessionId;
      if (parent && ids.has(parent) && !ids.has(value.session.id)) { ids.add(value.session.id); grew = true; }
    }
  }
  return ids;
}

function sessionFiles(ctx: MockContext, sessionId: string): SessionFile[] {
  const sessions = ctx.slice("sessions");
  if (!sessions.has(sessionId)) return [];
  const files: SessionFile[] = [];
  for (const id of lineage(ctx, sessionId)) {
    const value = sessions.get(id);
    if (!value) continue;
    let at = value.createdAt;
    for (const block of (value.session.blocks ?? []).filter(isKnownBlock)) {
      if (block.role === "image" && block.image) {
        files.push({ sessionId: id, blockId: block.id, index: 0, at, image: structuredClone(block.image) });
      } else if (block.role === "user" && !block.draft) {
        if (block.startedAt != null) at = block.startedAt;
        (block.attachments ?? []).forEach((attachment, index) => {
          files.push({ sessionId: id, blockId: block.id, index, at, attachment: structuredClone(attachment) });
        });
      }
    }
  }
  return files
    .map((file, order) => ({ file, order }))
    .sort((a, b) => b.file.at - a.file.at || (a.file.sessionId < b.file.sessionId ? -1 : a.file.sessionId > b.file.sessionId ? 1 : 0) || a.order - b.order)
    .map(({ file }) => file);
}

export const sessionFilesDomain = {
  createSlice: () => ({}),
  methods: {
    "files.list": (ctx, { sessionId }) => ({ files: sessionFiles(ctx, sessionId) }),
  },
  topics: {
    "files.revision": (_ctx, _params, sink) => {
      sink.snapshot({ revision: 0 }, "0");
      return { close() {} };
    },
  },
} satisfies MockDomain;
