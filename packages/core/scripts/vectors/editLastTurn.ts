import type { Block, Session } from "@minicode/protocol";
import { canEditLastTurn, lastUserTurnBlock } from "../../src/editLastTurn";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const EDIT_TURN: Block = { id: "u", role: "user", text: "Go", providerTurnId: "pt", turn: { runId: "r", state: "settled" }, startedAt: 1000 };
const EDIT_REPLY: Block = { id: "a", role: "assistant", text: "Done." };
const editSession = (blocks: Block[], patch: Partial<Session> = {}): Session => ({ id: "s", cwd: "/w", harness: "pi", model: "pi:m", modelSettings: {}, runtimeMode: "supervised", title: "T", blocks, ...patch });
const EDIT_LAST_TURN_INPUTS: { name: string; session: Session }[] = [
  { name: "a settled pi turn", session: editSession([EDIT_TURN, EDIT_REPLY]) },
  { name: "a settled opencode turn", session: editSession([EDIT_TURN, EDIT_REPLY], { harness: "opencode" }) },
  { name: "claude cannot rewind", session: editSession([EDIT_TURN, EDIT_REPLY], { harness: "claude" }) },
  { name: "a running turn", session: editSession([EDIT_TURN, EDIT_REPLY], { busy: true }) },
  { name: "a question waits", session: editSession([EDIT_TURN, EDIT_REPLY], { pendingQuestion: { requestId: "q", questions: [{ id: "q1", prompt: "Which?", options: [{ id: "o", label: "A" }], allowCustom: false, multiSelect: false }] } }) },
  { name: "a queued message waits", session: editSession([EDIT_TURN, EDIT_REPLY], { queuedMessages: [{ id: "m", text: "Next" }] }) },
  { name: "a queued message is being edited", session: editSession([EDIT_TURN, EDIT_REPLY], { editingQueuedMessageId: "m" }) },
  { name: "an inbox ask", session: editSession([EDIT_TURN, EDIT_REPLY], { inboxAsk: { key: "k", provider: "github", title: "Issue", url: "https://example.test/1" } }) },
  { name: "codex with its provider turn", session: editSession([EDIT_TURN, EDIT_REPLY], { harness: "codex" }) },
  { name: "codex without its provider turn", session: editSession([{ ...EDIT_TURN, providerTurnId: null }, EDIT_REPLY], { harness: "codex" }) },
  { name: "a draft after the last turn is skipped", session: editSession([EDIT_TURN, EDIT_REPLY, { id: "d", role: "user", text: "Later", draft: true }]) },
  { name: "a note card turn", session: editSession([{ ...EDIT_TURN, noteCard: { id: "n", slug: "n", title: "Note" } }, EDIT_REPLY]) },
  { name: "a wake turn", session: editSession([EDIT_TURN, EDIT_REPLY, { id: "w", role: "user", text: "", wake: { reason: "background" }, turn: { runId: "rw", state: "settled" } }]) },
  { name: "a compaction turn", session: editSession([EDIT_TURN, EDIT_REPLY, { id: "c", role: "user", text: "/compact", turn: { runId: "rc", state: "settled" }, compaction: { origin: "user" } }]) },
  { name: "a pending handoff", session: editSession([EDIT_TURN, EDIT_REPLY], { handoff: { from: "pi", model: "pi:sonnet", reason: "fresh" } }) },
  { name: "no user turn", session: editSession([EDIT_REPLY]) },
];

export const EDIT_LAST_TURN_VECTORS: Record<string, () => string> = {
  "edit-last-turn/editable": () =>
    vectorFile(EDIT_LAST_TURN_INPUTS.map((input) => ({
      input,
      output: {
        editable: canEditLastTurn(input.session, input.session.blocks ?? []),
        block: lastUserTurnBlock(input.session.blocks ?? [])?.id ?? null,
      },
    }))),
};
