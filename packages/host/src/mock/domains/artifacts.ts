import type { Artifact, ArtifactKind, ArtifactSummary } from "@minicode/protocol";
import { limitError, serverError } from "../../errors";
import { artifacts as agentArtifacts } from "../fixtures/agents/artifacts";
import type { MockContext, MockDomain } from "../state";

// BE 55a6ede5 crates/features/artifacts/src/lib.rs: TITLE_CHARS, BODY_CHARS and ID_CHARS, after monocode's caps.
const TITLE_CHARS = 200;
const BODY_CHARS = 240_000;
const ID_CHARS = 256;

declare module "../state" {
  interface MockSlices { artifacts: { artifacts: Map<string, Artifact>; revision: number } }
}

/** One artifact as an agent writes it with `minicode-cli artifacts write`. */
export type ArtifactSave = { id: string; sessionId: string; kind: ArtifactKind; title: string; body: string; sourceCwd?: string };

/** The save's own checks before the store (BE `check`): a known kind, an id, and the named limits. */
function check(save: ArtifactSave): void {
  if (save.kind !== "document" && save.kind !== "html") throw serverError("bad_request", "an artifact is a document or html", "artifact_kind");
  if (save.id.length < 1 || save.id.length > ID_CHARS || !/^[A-Za-z0-9_-]+$/.test(save.id))
    throw serverError("bad_request", "an artifact id is 1-256 of letters, digits, - and _", "artifact_id");
  for (const [name, max, text, what] of [["artifact_title_chars", TITLE_CHARS, save.title, "title"], ["artifact_body_chars", BODY_CHARS, save.body, "body"]] as const) {
    const chars = [...text].length;
    if (chars > max) throw limitError(name, max, chars, `the artifact's ${what} is too long:`);
  }
}

/**
 * Saves an agent's artifact as the daemon does (BE `ArtifactsService::save`): created under its
 * id, or rewritten when the id is already this session's with the same kind; then the revision
 * moves.
 */
export function saveArtifact(ctx: MockContext, save: ArtifactSave): Artifact {
  check(save);
  const state = ctx.slice("artifacts"), current = state.artifacts.get(save.id), now = ctx.scheduler.now();
  if (current && current.sessionId !== save.sessionId)
    ctx.fail("forbidden", "artifact_owner", `artifact ${save.id} belongs to session ${current.sessionId}`);
  if (current && current.kind !== save.kind)
    ctx.fail("bad_request", "artifact_kind", `artifact ${save.id} is a ${current.kind}; its kind never changes`);
  const stored: Artifact = current
    ? { ...current, title: save.title, body: save.body, updatedAt: now }
    : { id: save.id, sessionId: save.sessionId, kind: save.kind, title: save.title, body: save.body, ...(save.sourceCwd ? { sourceCwd: save.sourceCwd } : {}), createdAt: now, updatedAt: now };
  state.artifacts.set(save.id, stored);
  state.revision++;
  ctx.publish("artifacts.revision", () => true, { kind: "event", data: { revision: state.revision }, cursor: String(state.revision) });
  return structuredClone(stored);
}

/** `sessionId` and every session below it, each once. */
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

export const artifactsDomain = {
  createSlice: (scenario, _workspace, world) => ({ artifacts: {
    artifacts: new Map((scenario === "agents" && !world?.remote ? agentArtifacts : []).map((artifact) => [artifact.id, structuredClone(artifact)])),
    revision: 0,
  } }),
  methods: {
    "artifacts.list": (ctx, { sessionId }) => {
      const ids = lineage(ctx, sessionId);
      const artifacts = [...ctx.slice("artifacts").artifacts.values()]
        .filter((artifact) => ids.has(artifact.sessionId))
        .sort((a, b) => b.updatedAt - a.updatedAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
        .map(({ body: _body, ...summary }): ArtifactSummary => structuredClone(summary));
      return { artifacts };
    },
    "artifacts.get": (ctx, { id }) => {
      const artifact = ctx.slice("artifacts").artifacts.get(id);
      if (!artifact) return ctx.fail("not_found", undefined, `artifact ${id} was not found`);
      return structuredClone(artifact);
    },
  },
  topics: {
    "artifacts.revision": (ctx, _params, sink) => {
      const revision = ctx.slice("artifacts").revision;
      sink.snapshot({ revision }, String(revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
