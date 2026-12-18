import type { CheckpointStatus, GitFileStatus, UndoBlock } from "@minicode/protocol";
import type { GitVersion } from "../gitWorld";
import * as demo from "../fixtures/demo/checkpoints";
import * as empty from "../fixtures/empty/checkpoints";
import * as stress from "../fixtures/stress/checkpoints";
import * as agents from "../fixtures/agents/checkpoints";
import { localWorld } from "../worldDescriptor";
import { publishSession } from "./sessions";
import { writeFile } from "./files";
import type { MockContext, MockDomain } from "../state";

interface Segment { original?: GitVersion; current?: GitVersion }
/** `segments` are the runs of the session's edits other writers separated, from the second run on. */
interface Change { original?: GitVersion; current?: GitVersion; exact: boolean; segments?: Segment[] }
interface Checkpoint { cwd: string; files: Map<string, Change> }
declare module "../state" { interface MockSlices { checkpoints: Map<string, Checkpoint> } }
const fixtures = { demo, empty, stress, agents };
const equal = (a?: GitVersion, b?: GitVersion) => JSON.stringify(a) === JSON.stringify(b);
const binary = (value?: GitVersion) => value?.kind === "binary" || value?.kind === "text" && value.content.includes("\0");
// BE d3541ca docs/protocol.md:452, max_snapshot_bytes is 8 MiB per side.
const snapshotBytes = (value?: GitVersion) => value?.kind === "text" ? new TextEncoder().encode(value.content).length : value?.kind === "binary" ? value.size : 0;
const tooLarge = (value?: GitVersion) => snapshotBytes(value) > 8 * 1024 * 1024;
const captured = (change: Change) => !tooLarge(change.original) && !tooLarge(change.current);
function folder(ctx: MockContext, input: string) {
  const cwd = input.replace(/^~(?=\/|$)/, ctx.world.home).replace(/\/+$/, "");
  if (!cwd.startsWith("/") || cwd.includes("\0") || ctx.slice("files").environments[ctx.env ?? "local"]?.[cwd]?.kind !== "directory") ctx.fail("bad_request", "invalid_cwd", `Invalid checkpoint folder ${input}`);
  return cwd;
}
function relative(ctx: MockContext, value: string) {
  if (!value || value.startsWith("/") || /[\\\0]/.test(value) || value.split("/").some(part => !part || part === "." || part === "..")) ctx.fail("bad_request", "invalid_path", `Invalid checkpoint path ${value}`);
  return value;
}
function actual(ctx: MockContext, cwd: string, name: string): GitVersion | undefined {
  const node = ctx.slice("files").environments[ctx.env ?? "local"][`${cwd}/${name}`];
  return node?.kind === "text" ? { kind: "text", content: node.content } : node?.kind === "binary" ? { kind: "binary", bytes: node.bytes, size: node.size } : undefined;
}
function supportedParent(ctx: MockContext, path: string) {
  const tree = ctx.slice("files").environments[ctx.env ?? "local"];
  let parent = path.slice(0, path.lastIndexOf("/"));
  while (parent && !tree[parent]) parent = parent.slice(0, parent.lastIndexOf("/"));
  if (parent && tree[parent]?.kind !== "directory") ctx.fail("conflict", "unsupported_file", `Not a directory: ${parent}`);
}
function lineCounts(original?: GitVersion, current?: GitVersion) {
  const lines = (value?: GitVersion) => value?.kind === "text" && value.content ? value.content.replace(/\n$/, "").split("\n") : [];
  const a = lines(original), b = lines(current);
  while (a.length && b.length && a[0] === b[0]) { a.shift(); b.shift(); }
  while (a.length && b.length && a[a.length - 1] === b[b.length - 1]) { a.pop(); b.pop(); }
  return { additions: b.length, deletions: a.length };
}
function counts(change: Change) {
  if (!captured(change) || binary(change.original) || binary(change.current)) return { additions: 0, deletions: 0 };
  return (change.segments ?? [change]).map(segment => lineCounts(segment.original, segment.current)).reduce((sum, next) => ({ additions: sum.additions + next.additions, deletions: sum.deletions + next.deletions }));
}
// The daemon's revision is a hash of the review; any string that changes with it serves the mock.
const revisionOf = (files: unknown[]) => { let hash = 5381; for (const char of JSON.stringify(files)) hash = (hash * 33 + char.charCodeAt(0)) >>> 0; return hash.toString(16); };
function fileStatus(change: Change): GitFileStatus { return !change.original ? "added" : !change.current ? "deleted" : "modified"; }
function undoBlock(ctx: MockContext, id: string, checkpoint: Checkpoint, name: string, change: Change): UndoBlock | undefined {
  if (!captured(change)) return "not_snapshotted";
  if (!change.exact) return "edited_outside";
  if (!equal(actual(ctx, checkpoint.cwd, name), change.current)) return "changed_outside";
  if ([...ctx.slice("checkpoints")].some(([other, entry]) => other !== id && entry.cwd === checkpoint.cwd && entry.files.has(name))) return "other_session";
  return undefined;
}
const undoable = (ctx: MockContext, id: string, checkpoint: Checkpoint, name: string, change: Change) => !undoBlock(ctx, id, checkpoint, name, change);
export function checkpointStatus(ctx: MockContext, sessionId: string, cwd: string): CheckpointStatus {
  const checkpoint = ctx.slice("checkpoints").get(sessionId);
  if (!checkpoint || checkpoint.cwd !== cwd) return { files: [] };
  const files = [...checkpoint.files].filter(([name, change]) => !equal(change.original, actual(ctx, cwd, name))).sort(([a], [b]) => a.localeCompare(b)).map(([name, change]) => {
    const block = undoBlock(ctx, sessionId, checkpoint, name, change);
    return { path: `${cwd}/${name}`, relative: name, status: fileStatus(change), ...counts(change), exact: change.exact, source: "edit" as const, editedOutside: !change.exact, changedOutside: block === "changed_outside", undoable: !block, ...(block ? { undoBlock: block } : {}) };
  });
  return files.length ? { files, revision: revisionOf(files) } : { files };
}
function checkRevision(ctx: MockContext, sessionId: string, cwd: string, expected?: string | null) {
  if (expected && checkpointStatus(ctx, sessionId, cwd).revision !== expected) ctx.fail("conflict", "review_changed", "The review changed since it was shown; look at it again");
}
function publish(ctx: MockContext, sessionId: string) {
  const session = ctx.slice("sessions").get(sessionId);
  if (!session) return;
  const next = structuredClone(session);
  next.checkpoint = checkpointStatus(ctx, sessionId, next.session.worktreeCwd ?? next.session.cwd); next.revision++;
  publishSession(ctx, next);
}
export function recordCheckpointEdit(ctx: MockContext, sessionId: string, cwd: string, name: string, content: string): CheckpointStatus {
  let checkpoint = ctx.slice("checkpoints").get(sessionId);
  if (!checkpoint || checkpoint.cwd !== cwd) { checkpoint = { cwd, files: new Map() }; ctx.slice("checkpoints").set(sessionId, checkpoint); }
  const before = actual(ctx, cwd, name), previous = checkpoint.files.get(name);
  supportedParent(ctx, `${cwd}/${name}`);
  writeFile(ctx, `${cwd}/${name}`, { kind: "text", content });
  const current: GitVersion = { kind: "text", content };
  const outside = previous != null && !equal(previous.current, before);
  const segments = previous && (outside || previous.segments)
    ? [...(previous.segments ?? [{ original: previous.original, current: previous.current }])]
    : undefined;
  if (segments && outside) segments.push({ original: structuredClone(before), current });
  else if (segments) segments[segments.length - 1] = { ...segments[segments.length - 1], current };
  checkpoint.files.set(name, { original: previous ? previous.original : structuredClone(before), current, exact: previous ? previous.exact && !outside : true, segments });
  return checkpointStatus(ctx, sessionId, cwd);
}
export const checkpointsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => {
    const checkpoints = new Map<string, Checkpoint>();
    for (const item of fixtures[scenario].records) {
      const cwd = world.projects.find(project => project.cwd === item.cwd)?.cwd ?? world.projects[0]!.cwd;
      const checkpoint = checkpoints.get(item.sessionId) ?? { cwd, files: new Map<string, Change>() };
      const segments = "segments" in item && item.segments ? item.segments.map(([original, current]) => ({ original: { kind: "text" as const, content: original }, current: { kind: "text" as const, content: current } })) : undefined;
      checkpoint.files.set(item.relative, { original: { kind: "text", content: item.original }, current: { kind: "text", content: item.current }, exact: item.exact, segments });
      checkpoints.set(item.sessionId, checkpoint);
    }
    return { checkpoints };
  },
  methods: {
    "checkpoints.status": (ctx, params) => checkpointStatus(ctx, params.sessionId, folder(ctx, params.cwd)),
    "checkpoints.fileDiff": (ctx, params) => {
      const cwd = folder(ctx, params.cwd), name = relative(ctx, params.relative), checkpoint = ctx.slice("checkpoints").get(params.sessionId);
      if (!checkpoint || checkpoint.cwd !== cwd) return ctx.fail("conflict", "no_checkpoint", "No checkpoint in this folder");
      const change = checkpoint.files.get(name);
      if (!change || equal(change.original, change.current)) return ctx.fail("conflict", "not_changed", `No session change to ${name}`);
      const isBinary = binary(change.original) || binary(change.current);
      const missingSnapshot = !captured(change);
      return { path: `${cwd}/${name}`, relative: name, status: fileStatus(change), original: !isBinary && !missingSnapshot && change.original?.kind === "text" ? change.original.content : "", current: !isBinary && !missingSnapshot && change.current?.kind === "text" ? change.current.content : "", binary: isBinary, tooLarge: missingSnapshot, ...(!isBinary && !missingSnapshot && change.segments ? { segments: change.segments.map(segment => ({ original: segment.original?.kind === "text" ? segment.original.content : "", current: segment.current?.kind === "text" ? segment.current.content : "" })) } : {}) };
    },
    "checkpoints.keep": (ctx, params) => {
      const cwd = folder(ctx, params.cwd), checkpoint = ctx.slice("checkpoints").get(params.sessionId);
      if (params.relative != null) relative(ctx, params.relative);
      checkRevision(ctx, params.sessionId, cwd, params.expectedRevision);
      if (checkpoint?.cwd === cwd) { if (params.relative == null) ctx.slice("checkpoints").delete(params.sessionId); else checkpoint.files.delete(params.relative); }
      publish(ctx, params.sessionId); return checkpointStatus(ctx, params.sessionId, cwd);
    },
    "checkpoints.undo": (ctx, params) => {
      const cwd = folder(ctx, params.cwd), checkpoint = ctx.slice("checkpoints").get(params.sessionId);
      if (params.relative != null) relative(ctx, params.relative);
      if (!checkpoint || checkpoint.cwd !== cwd) return { files: [] };
      checkRevision(ctx, params.sessionId, cwd, params.expectedRevision);
      const selected = [...checkpoint.files].filter(([name]) => params.relative == null || name === params.relative);
      if (selected.some(([name, change]) => !undoable(ctx, params.sessionId, checkpoint, name, change))) ctx.fail("conflict", "not_undoable", "Selected files changed outside this session");
      for (const [name, change] of selected) { if (change.original) supportedParent(ctx, `${cwd}/${name}`); writeFile(ctx, `${cwd}/${name}`, change.original); checkpoint.files.delete(name); }
      if (!checkpoint.files.size) ctx.slice("checkpoints").delete(params.sessionId);
      publish(ctx, params.sessionId); return checkpointStatus(ctx, params.sessionId, cwd);
    },
  }, topics: {},
} satisfies MockDomain;
