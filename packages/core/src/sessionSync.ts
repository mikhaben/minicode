import type { Block, HostSession, HostSessionSummary, SessionsListEvent, SessionSync } from "@minicode/protocol";

export function applySessionSync(known: HostSession | undefined, sync: SessionSync):
  { kind: "apply"; next: HostSession } | { kind: "resubscribe" } {
  if (sync.kind === "snapshot") return { kind: "apply", next: sync.value };
  if (!known || sync.kind === "unknown") return { kind: "resubscribe" };
  if (sync.kind === "unchanged")
    return known.revision === sync.revision ? { kind: "apply", next: known } : { kind: "resubscribe" };
  if (known.revision !== sync.base) return { kind: "resubscribe" };
  const blocks = new Map<string, Block>((known.session.blocks ?? []).map((block) => [block.id, block]));
  for (const block of sync.blocks) blocks.set(block.id, block);
  for (const append of sync.appends ?? []) {
    const block = blocks.get(append.blockId);
    if (!block || (block.role !== "assistant" && block.role !== "reasoning") ||
      typeof block.text !== "string" || block.text.length !== append.from) return { kind: "resubscribe" };
    blocks.set(block.id, { ...block, text: block.text + append.append });
  }
  const order = sync.blockIds ?? (known.session.blocks ?? []).map((block) => block.id);
  const ordered: Block[] = [];
  for (const id of order) {
    const block = blocks.get(id);
    if (!block) return { kind: "resubscribe" };
    ordered.push(block);
  }
  return { kind: "apply", next: { ...sync.value, session: { ...sync.value.session, blocks: ordered } } };
}

export function applySessionListEvent(rows: HostSessionSummary[], event: SessionsListEvent):
  { kind: "apply"; rows: HostSessionSummary[] } | { kind: "resubscribe" } {
  if (event.kind === "remove") return { kind: "apply", rows: rows.filter(row => row.id !== event.sessionId) };
  if (event.kind !== "upsert") return { kind: "resubscribe" };
  const index = rows.findIndex(row => row.id === event.session.id);
  if (index === -1) return { kind: "apply", rows: [...rows, event.session] };
  return { kind: "apply", rows: rows.map((row, position) => position === index ? event.session : row) };
}
