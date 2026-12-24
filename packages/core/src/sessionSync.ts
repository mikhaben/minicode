import type { Block, HostSession, HostSessionSummary, SessionAppend, SessionsListEvent, SessionSync } from "@minicode/protocol";

const blockPositions = new WeakMap<readonly Block[], ReadonlyMap<string, number> | null>();

function positionsOf(blocks: readonly Block[]) {
  const known = blockPositions.get(blocks);
  if (known !== undefined) return known;
  const byId = new Map<string, number>();
  for (let index = 0; index < blocks.length; index++) byId.set(blocks[index]!.id, index);
  const positions = byId.size === blocks.length ? byId : null;
  blockPositions.set(blocks, positions);
  return positions;
}

function appendToBlock(block: Block | undefined, append: SessionAppend): Block | undefined {
  if (!block || (block.role !== "assistant" && block.role !== "reasoning") ||
    typeof block.text !== "string" || block.text.length !== append.from) return undefined;
  return { ...block, text: block.text + append.append };
}

export function applySessionSync(known: HostSession | undefined, sync: SessionSync):
  { kind: "apply"; next: HostSession } | { kind: "resubscribe" } {
  if (sync.kind === "snapshot") return { kind: "apply", next: sync.value };
  if (!known || sync.kind === "unknown") return { kind: "resubscribe" };
  if (sync.kind === "unchanged")
    return known.revision === sync.revision ? { kind: "apply", next: known } : { kind: "resubscribe" };
  if (known.revision !== sync.base) return { kind: "resubscribe" };
  const before = known.session.blocks ?? [];
  const positions = sync.blockIds == null ? positionsOf(before) : null;
  if (positions && sync.blocks.every(block => positions.has(block.id))) {
    let updated: Block[] | undefined;
    for (const block of sync.blocks) {
      const index = positions.get(block.id)!;
      if ((updated ?? before)[index] !== block) (updated ??= before.slice())[index] = block;
    }
    for (const append of sync.appends ?? []) {
      const index = positions.get(append.blockId);
      if (index === undefined) return { kind: "resubscribe" };
      const block = appendToBlock((updated ?? before)[index], append);
      if (!block) return { kind: "resubscribe" };
      (updated ??= before.slice())[index] = block;
    }
    if (updated) blockPositions.set(updated, positions);
    return { kind: "apply", next: { ...sync.value, session: { ...sync.value.session, blocks: updated ?? before } } };
  }
  const blocks = new Map<string, Block>(before.map(block => [block.id, block]));
  for (const block of sync.blocks) blocks.set(block.id, block);
  for (const append of sync.appends ?? []) {
    const block = appendToBlock(blocks.get(append.blockId), append);
    if (!block) return { kind: "resubscribe" };
    blocks.set(block.id, block);
  }
  const order = sync.blockIds ?? before.map(block => block.id);
  const ordered: Block[] = [];
  let unchanged = order.length === before.length;
  for (const id of order) {
    const block = blocks.get(id);
    if (!block) return { kind: "resubscribe" };
    unchanged &&= block === before[ordered.length];
    ordered.push(block);
  }
  return { kind: "apply", next: { ...sync.value, session: { ...sync.value.session, blocks: unchanged ? before : ordered } } };
}

export function applySessionListEvent(rows: HostSessionSummary[], event: SessionsListEvent):
  { kind: "apply"; rows: HostSessionSummary[] } | { kind: "resubscribe" } {
  if (event.kind === "remove") return { kind: "apply", rows: rows.filter(row => row.id !== event.sessionId) };
  if (event.kind !== "upsert") return { kind: "resubscribe" };
  const index = rows.findIndex(row => row.id === event.session.id);
  if (index === -1) return { kind: "apply", rows: [...rows, event.session] };
  return { kind: "apply", rows: rows.map((row, position) => position === index ? event.session : row) };
}
