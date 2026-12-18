import type { LatestTurn } from "@minicode/protocol";

type ReadableBlock = { readonly id: string; readonly role: string; readonly text?: unknown };

export function stoppedBeforeSending(turn: Pick<LatestTurn, "state" | "dispatchedAt" | "acceptedAt"> | null | undefined): boolean {
  return turn?.state === "stopped" && turn.dispatchedAt == null && turn.acceptedAt == null;
}

function readableText(block: ReadableBlock): string {
  return (block.role === "assistant" || block.role === "tasks") && typeof block.text === "string"
    ? block.text.replace(/\r\n?/g, "\n").trim()
    : "";
}

/** Text the user reads: assistant prose and tasks, not tool chrome. */
export function turnCopyText(blocks: readonly ReadableBlock[]): string {
  return blocks.map(readableText).filter(Boolean).join("\n\n");
}

/** The last block contributing text to a turn's saved note. */
export function turnNoteBlockId(blocks: readonly ReadableBlock[]): string | undefined {
  for (let index = blocks.length - 1; index >= 0; index -= 1) {
    if (readableText(blocks[index])) return blocks[index].id;
  }
  return undefined;
}

/** First paragraph of a folded prose block, stripped to one plain line. */
export function proseSummary(text: string): string {
  const body = text.replace(/```[\s\S]*?(?:```|$)/g, " ");
  const paragraph =
    body
      .split(/\n\s*\n/)
      .map((part) => part.trim())
      .find(Boolean) ?? "";
  return paragraph
    .replace(/^\s{0,3}(?:#{1,6}|>|[-*+]|\d+\.)\s+/gm, "")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/(\*|_)(.+?)\1/g, "$2")
    .replace(/\s+/g, " ")
    .trim();
}
