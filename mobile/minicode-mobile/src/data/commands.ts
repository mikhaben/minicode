import { host, HostError, type OutboxEntry } from '@minicode/host';
import { createCommandRunner, type CommandRunner, type DraftCache, type QueuedSendRequest, type QueuedSends, type SavedDraft } from '@minicode/client';
import { automationComposerText, normalizeObjective, objectivesLimitError, UNDO_SEND_DELAY_MS, withAgentRequest, type AutomationMention, type McpTag } from '@minicode/core';
import { machineConnection, machineStatus, machineSubscribe, onMachineStatus } from '../app/hostRuntime';
import { prefsSnapshot, type NewSessionDefaults } from './prefs';
import { machineDataDisposed } from './clientRuntime';
import type { HostSession, Methods, NoteComposerCard, SendingMessage, SessionSendParams } from '@minicode/protocol';
import { followSession, sessionState, subscribeSession } from './sessionStore';
import { errorMessage, retained } from '../app/types';
import type { MachineKey } from './machines';
import { jsonEqual } from './storeKit';
import { toast } from '../ui/Toast';

export type WriteMethod =
  | 'sessions.create' | 'sessions.send' | 'sessions.steer' | 'sessions.queue' | 'sessions.queue.remove' | 'sessions.queue.resume'
  | 'sessions.queue.steer' | 'sessions.queue.forceSteer' | 'sessions.queue.move' | 'sessions.queue.update' | 'sessions.queue.hold' | 'sessions.queue.release'
  | 'sessions.editLastTurn' | 'sessions.configure' | 'sessions.compact' | 'sessions.approve' | 'sessions.answer' | 'sessions.cancel'
  | 'sessions.usageLimit.update' | 'sessions.keepQuestionOpen' | 'sessions.removeDraft' | 'sessions.update' | 'sessions.delete' | 'sessions.setAgentMode'
  | 'sessions.fork'
  | 'sessions.nativeAgents.stop' | 'sessions.nativeAgents.message' | 'sessions.nativeAgents.approve' | 'sessions.nativeAgents.answer'
  | 'sessions.addObjective' | 'sessions.updateObjective' | 'sessions.removeObjective';
export type ParamsOf<M extends WriteMethod> = Methods[M]['params'];
export type ResultOf<M extends WriteMethod> = Methods[M]['result'];
/** One command as first sent; retries resend exactly this, to the same machine (D65). */
export type Envelope<M extends WriteMethod = WriteMethod> = { [K in M]: Readonly<{ method: K; params: ParamsOf<K>; commandId: string; machine: MachineKey }> }[M];
export type Accepted = { [K in WriteMethod]: { kind: 'accepted'; method: K; result: ResultOf<K>; command: Envelope<K> } }[WriteMethod];
type DraftLink = { key: string; revision: number; restoreText?: string };
export type Operation =
  | { kind: 'pending' | 'uncertain'; command: Envelope; message?: string; draft?: DraftLink }
  /**
   * `reason` is the daemon's reason code, such as `already_resolved`; `current` what the command
   * found in place of what it expected, as that reason documents it (`queued_message_changed`).
   */
  | { kind: 'refused'; message: string; reason?: string; current?: unknown }
  | Accepted;

export type UploadItem = {
  id: string; name: string; mimeType: string; size: number;
  kind: 'image' | 'video' | 'audio' | 'note' | 'archive' | 'file';
  state: 'uploading' | 'ready' | 'failed'; progress: number; error?: string;
  /** The picked file on the phone, read again by Retry and shown by an image tile. */
  uri: string;
  /** Set once the upload completed. */
  blobId?: string;
};
/**
 * A new session's worktree (D60, D75): the generated branch is kept before `worktrees.create` runs
 * and the created path after, so a create retried after a lost answer never makes a second
 * worktree. A refused create removes it (D119).
 */
export type DraftWorktree = { branch: string; base: string; path?: string };
export type DraftConfig = { harness: string; model: string; modelSettings: Record<string, string>; runtimeMode: string };
export type DraftCheckout = NewSessionDefaults['checkout'];
/** `mcpTags` are the MCP servers picked into the text; a send names those whose tag the text still holds (core `taggedMcpServers`). */
export type Draft = {
  text: string; attachments: UploadItem[]; noteCard?: NoteComposerCard; mcpTags?: McpTag[]; automations?: AutomationMention[]; worktree?: DraftWorktree; objectives?: string[]; revision: number;
  selection?: { start: number; end: number };
  composer?: { config?: DraftConfig; editing: boolean };
  newSession?: { config?: DraftConfig; operator: boolean; checkout?: DraftCheckout };
};
export type StagedSend = {
  machine: MachineKey; draftKey: string; draft: Draft; commandId: string; message: SessionSendParams;
  /** When the user tapped Send, on this device's clock: the Undo window runs from here. */
  stagedAt: number;
  dispatch(commandId: string, signal: AbortSignal): Promise<void>;
};
export function draftKey(machineKey: MachineKey, scope: { sessionId: string } | { projectId: string }): string {
  return `${machineKey}:${'sessionId' in scope ? scope.sessionId : `new:${scope.projectId}`}`;
}
export function operationKey(machineKey: MachineKey, name: string): string { return `${machineKey}:${name}`; }

type OutboxRetry = { kind: 'pending' } | { kind: 'error'; message: string };
/** Equal command ids on two machines are two commands (root E36). */
export function retryKey(machine: string, commandId: string): string { return `${machine}\n${commandId}`; }
/**
 * A message this device sent that the machine holds for its Undo window (D276), accepted and not
 * yet taken: only this device offers Undo for it and gives its draft back. Keyed by its command
 * id, as the machine keys it; what the chats show of it comes from the session's `sending`.
 * `heldAt` is when the receipt came, on this device's clock, and `undoMs` the window the send
 * carried: the Undo ring runs from one for the other.
 */
export type HeldSend = {
  commandId: string; machine: MachineKey; sessionId: string; revision: number; heldAt: number; undoMs: number;
  /** The operation key the send was made under, and the draft it cleared, when it cleared one. */
  opKey: string; draftKey?: string; draft?: Draft;
};
/**
 * A session's first message, held (D9): the machine marks it `created` when the create that made
 * the session carried it, and taking it back deletes the session. It then returns to its project's
 * new-session page, and the temporary worktree the session was created in goes. A message sent
 * into a session made before it (a saved draft, an Inbox Ask) stays in its own chat.
 */
export type FirstMessage = { projectId: string; worktree?: string };
export function firstMessageOf(value: HostSession, message: Pick<SendingMessage, 'created'>): FirstMessage | undefined {
  if (!message.created) return undefined;
  // Only a worktree made for the session has its temporary branch; one the user picked stays.
  return { projectId: value.projectId, ...(value.autoWorktreeBranch ? { worktree: value.session.worktreeCwd || value.session.cwd } : {}) };
}
/** `ClientSnapshot.returned`'s key for a session. */
export function returnedKey(machine: MachineKey, sessionId: string): string { return `${machine}\n${sessionId}`; }
/**
 * `outboxRetries` is keyed by `retryKey`. `dispatching` holds each staged send whose dispatch runs,
 * from the tap until that dispatch settles, preparation included: its key takes no new send
 * meanwhile, whichever screen asks. `holds` are the messages the machines hold, by command id.
 * `returned` names, by `returnedKey`, each session whose first message came back to its project's
 * new-session page, so its chat, if open, goes there.
 */
export type ClientSnapshot = { drafts: ReadonlyMap<string, Draft>; operations: ReadonlyMap<string, Operation>; outbox: readonly OutboxEntry[]; outboxRetries: ReadonlyMap<string, OutboxRetry>; dispatching: ReadonlyMap<string, StagedSend>; holds: ReadonlyMap<string, HeldSend>; returned: ReadonlyMap<string, string> };
export const emptyDraft: Draft = { text: '', attachments: [], revision: 0 };
export function unresolved(operation?: Operation): boolean { return operation?.kind === 'pending' || operation?.kind === 'uncertain'; }
/**
 * Composer state that reads the same, every field compared: an absent one is not editing and holds
 * nothing, and `jsonEqual` skips fields that are undefined.
 */
function sameComposer(a: Draft['composer'], b: Draft['composer']): boolean {
  return jsonEqual({ editing: false, ...a }, { editing: false, ...b });
}
function filled(draft: Draft): boolean { return draft.text.length > 0 || draft.attachments.length > 0 || draft.noteCard !== undefined || !!draft.objectives?.length; }
/** One machine's unfinished work, which Disconnect asks about first (root E29). */
export type MachineWork = { drafts: number; pending: number; uncertain: number; queued: number };
export function machineWorkIn(snapshot: ClientSnapshot, machine: string): MachineWork {
  const drafts = [...snapshot.drafts].filter(([key, draft]) => key.startsWith(`${machine}:`) && filled(draft)).length;
  const operations = [...snapshot.operations.values()].filter((operation): operation is Extract<Operation, { command: Envelope }> => unresolved(operation) && 'command' in operation && operation.command.machine === machine);
  const known = new Set(operations.map(operation => operation.command.commandId));
  const retrying = [...snapshot.outboxRetries].filter(([key, retry]) => retry.kind === 'pending' && key.startsWith(`${machine}\n`)).length;
  return {
    drafts,
    pending: operations.filter(operation => operation.kind === 'pending').length + retrying + [...snapshot.dispatching.values()].filter(staged => staged.machine === machine).length,
    uncertain: operations.filter(operation => operation.kind === 'uncertain').length + snapshot.outbox.filter(entry => entry.env === machine && !known.has(entry.commandId)).length,
    queued: 0,
  };
}
function notOpenMessage(machine: MachineKey): string {
  const status = machineStatus(machine);
  return status.kind === 'failed' ? status.message : `The machine is ${status.kind}; wait for it to reconnect before retrying`;
}
function canSend(machine: MachineKey): boolean {
  return machineConnection(machine)?.status.kind === 'open';
}
function frozen<T>(value: T): T {
  if (value && typeof value === 'object') { for (const item of Object.values(value)) frozen(item); Object.freeze(value); }
  return value;
}
/** The sends the machine holds for their Undo window: the user's own messages, not a retry's. */
const HELD_METHODS: ReadonlySet<WriteMethod> = new Set(['sessions.send', 'sessions.steer', 'sessions.queue', 'sessions.editLastTurn']);
/**
 * Adds the device's Undo window to a user's message when the setting is on (D276); the machine
 * holds it. What making a new session's worktree took since the tap (`elapsed`) comes off its
 * first message's window, so that still ends `UNDO_SEND_DELAY_MS` after the tap.
 */
function withUndo<M extends WriteMethod>(method: M, params: ParamsOf<M>, elapsed: number, appWritten: boolean): ParamsOf<M> {
  if (!prefsSnapshot().prefs.undoSend || appWritten) return params;
  if (HELD_METHODS.has(method)) return { ...params, undoMs: UNDO_SEND_DELAY_MS } as ParamsOf<M>;
  const create = method === 'sessions.create' ? params as ParamsOf<'sessions.create'> : undefined;
  const first = create?.initialMessage;
  const undoMs = create?.autoWorktreeBranch ? Math.max(1, UNDO_SEND_DELAY_MS - elapsed) : UNDO_SEND_DELAY_MS;
  return first ? { ...params, initialMessage: { ...first, undoMs } } as ParamsOf<M> : params;
}
/** The Undo window (ms) a command asked its machine to hold its message for (D276), if it did. */
function heldWindow(command: Envelope): number | undefined {
  const message = command.method === 'sessions.create' ? command.params.initialMessage : command.params;
  return (message as { undoMs?: number | null } | undefined)?.undoMs ?? undefined;
}

function savedDraftOf(draft: Draft | undefined): SavedDraft | undefined {
  if (!draft?.text) return undefined;
  return { text: draft.text, ...(draft.mcpTags?.length ? { mcpTags: draft.mcpTags } : {}), ...(draft.automations?.length ? { automations: draft.automations } : {}) };
}
const isObject = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === 'object' && !Array.isArray(value);
function restoredMcpTags(value: unknown): McpTag[] {
  return Array.isArray(value) ? value.filter((tag): tag is McpTag => isObject(tag) && typeof tag.token === 'string' && isObject(tag.server)) : [];
}
function restoredAutomations(value: unknown): AutomationMention[] {
  return Array.isArray(value) ? value.filter((item): item is AutomationMention => isObject(item) && typeof item.id === 'string' && typeof item.name === 'string') : [];
}

export class ClientCommands {
  private newProjects = new Map<MachineKey, string>();
  private createdProjects = new Map<MachineKey, string>();
  rememberNewProject(machine: MachineKey, projectId: string) {
    const draft = this.snapshot.drafts.get(draftKey(machine, { projectId }));
    if (draft && filled(draft)) this.newProjects.set(machine, projectId);
  }
  newProject(machine: MachineKey): string | undefined {
    const selected = this.newProjects.get(machine);
    const draft = selected && this.snapshot.drafts.get(draftKey(machine, { projectId: selected }));
    return draft && filled(draft) ? selected : this.createdProjects.get(machine);
  }
  private runner: CommandRunner;
  private ownedRunner?: ReturnType<typeof createCommandRunner>;
  private persisted = new Map<string, string>();
  private readonly forgetDrafts = (machine: string) => this.publish({ ...this.snapshot, drafts: this.withoutDrafts(machine) });
  constructor(runner?: CommandRunner, private readonly savedDrafts?: DraftCache, readonly queuedSends?: QueuedSends) {
    if (savedDrafts) this.restoreDrafts(savedDrafts.read());
    machineDataDisposed.add(this.forgetDrafts);
    if (runner) this.runner = runner;
    else {
      this.ownedRunner = createCommandRunner({ host, machines: { status: machineStatus, subscribeStatus: onMachineStatus,
        subscribe: (topic, params, handlers, env, options) => machineSubscribe(topic, params, handlers, env, options) } });
      this.runner = this.ownedRunner;
    }
  }
  private snapshot: ClientSnapshot = { drafts: new Map(), operations: new Map(), outbox: host.outbox, outboxRetries: new Map(), dispatching: new Map(), holds: new Map(), returned: new Map() };
  private dispatchSend(key: string, send: StagedSend) {
    const controller = new AbortController();
    this.publish({ ...this.snapshot, dispatching: new Map(this.snapshot.dispatching).set(key, send) });
    void send.dispatch(send.commandId, controller.signal)
      .catch(error => this.operation(key, { kind: 'refused', message: errorMessage(error) }))
      .finally(() => {
        const dispatching = new Map(this.snapshot.dispatching);
        dispatching.delete(key);
        this.publish({ ...this.snapshot, dispatching });
      });
  }
  stageSend(key: string, send: Omit<StagedSend, 'commandId' | 'stagedAt'>): boolean {
    if (this.disposed || this.snapshot.dispatching.has(key) || unresolved(this.snapshot.operations.get(key)) || !canSend(send.machine)) return false;
    const payload: StagedSend = { ...send, draft: frozen(structuredClone(send.draft)), message: frozen(structuredClone(send.message)), commandId: crypto.randomUUID(), stagedAt: Date.now() };
    this.dispatchSend(key, payload);
    return true;
  }
  /**
   * Takes back a message the machine holds for the session (D276): this device's own in its Undo
   * window, or one the machine refused, from any device. The machine drops it and, given one, a
   * draft returns: this device's as it was sent, else `fallback` from the message itself; without
   * either nothing returns (Remove). `undone` is the Undo of a message in its window: the draft
   * replaces what was typed since it went, where an Edit returns it after that. A message the machine
   * already sent stays sent; on any other failure the machine still holds it, and the session's
   * send says why. A `first` message returns to its project's new-session page, and the worktree
   * made for it goes with it; one that stays says so.
   */
  async undoSending(machine: MachineKey, sessionId: string, messageId: string, fallback: Pick<Draft, 'text' | 'attachments'> | undefined, first?: FirstMessage, undone = false): Promise<void> {
    if (this.disposed) return;
    try {
      const key = operationKey(machine, `undo:${sessionId}:${messageId}`);
      const outcome = this.runner.getSnapshot().get(key)?.kind === 'uncertain' ? await this.runner.retry(key)
        : await this.runner.execute(key, machine, 'sessions.undoSend', { sessionId, messageId });
      if (outcome.kind === 'pending' || this.disposed) return;
      if (outcome.kind !== 'accepted') throw outcome.error;
    } catch (error) {
      if (error instanceof HostError && error.wire?.code === 'conflict' && error.wire.reason === 'already_sent') { this.releaseHold(messageId); return; }
      this.operation(this.snapshot.holds.get(messageId)?.opKey ?? operationKey(machine, `send:${sessionId}`), { kind: 'refused', message: errorMessage(error) });
      return;
    }
    const hold = this.snapshot.holds.get(messageId);
    this.giveBack(machine, sessionId, messageId, hold?.draft ?? (fallback && { ...emptyDraft, ...fallback }), hold, first, undone);
    const worktree = first?.worktree;
    if (first && worktree) void host.call('worktrees.remove', { projectId: first.projectId, path: worktree, force: false, keepSessions: false }, { env: machine })
      .then(removal => { if (!removal.removed) throw new Error(removal.detail ?? removal.reason ?? 'unknown'); })
      .catch(error => toast({ text: `The worktree at ${worktree} stayed: ${errorMessage(error)}` }));
  }
  /** Drops a hold the machine no longer has: its message was sent, or its session is gone. */
  releaseHold(commandId: string) {
    if (!this.snapshot.holds.has(commandId)) return;
    this.untrack(commandId);
    const holds = new Map(this.snapshot.holds); holds.delete(commandId);
    this.publish({ ...this.snapshot, holds });
  }
  /** The session's first message went back to its project's page; its chat has gone there. */
  takeReturned(key: string) {
    if (!this.snapshot.returned.has(key)) return;
    const returned = new Map(this.snapshot.returned); returned.delete(key);
    this.publish({ ...this.snapshot, returned });
  }
  private tracked = new Map<string, () => void>();
  /** Follows a held message's session, chat open or not, so its sender sees it taken or refused. */
  private track(hold: HeldSend) {
    const stopFollowing = followSession(hold.machine, hold.sessionId);
    const stopListening = subscribeSession(hold.machine, hold.sessionId, () => this.syncHold(hold.commandId));
    this.tracked.set(hold.commandId, () => { stopListening(); stopFollowing(); });
    this.syncHold(hold.commandId);
  }
  private untrack(commandId: string) {
    this.tracked.get(commandId)?.();
    this.tracked.delete(commandId);
  }
  /**
   * Ends a hold once the session, at or after the receipt's revision, no longer holds its message
   * in its window: it went, another device took it back, or the machine refused it, which the
   * session itself then shows to every device until it is edited or removed.
   */
  private syncHold(commandId: string) {
    const hold = this.snapshot.holds.get(commandId);
    const value = hold && retained(sessionState(hold.machine, hold.sessionId));
    if (!hold || !value) return;
    const entry = value.session.sending?.find(item => item.id === commandId);
    if ((!entry || entry.refused) && value.revision >= hold.revision) this.releaseHold(commandId);
  }
  /**
   * Returns a held message's draft: to its session's composer, or, for a `first` message, to its
   * project's new-session page, which its chat then opens. Text typed after the send follows it.
   */
  private giveBack(machine: MachineKey, sessionId: string, commandId: string, draft: Draft | undefined, hold: HeldSend | undefined, first: FirstMessage | undefined, undone = false) {
    this.untrack(commandId);
    const holds = new Map(this.snapshot.holds); holds.delete(commandId);
    const operations = new Map(this.snapshot.operations);
    if (hold && operations.get(hold.opKey)?.kind === 'accepted') operations.delete(hold.opKey);
    const drafts = new Map(this.snapshot.drafts);
    const into = first ? draftKey(machine, { projectId: first.projectId }) : hold?.draftKey ?? draftKey(machine, { sessionId });
    if (draft) {
      // Undo in the chat takes back what was typed after the message went; a project's page keeps its own draft.
      const current = undone && !first ? emptyDraft : drafts.get(into) ?? emptyDraft;
      if (undone && first) drafts.delete(draftKey(machine, { sessionId }));
      const back = automationComposerText(draft.text);
      const restored: Draft = {
        ...draft,
        text: current.text ? `${back.text}\n${current.text}` : back.text,
        automations: [...draft.automations ?? [], ...back.automations, ...current.automations ?? []],
        attachments: [...draft.attachments, ...current.attachments],
        revision: ++this.revision,
      };
      // The worktree goes with the session its first message made.
      if (first?.worktree) delete restored.worktree;
      drafts.set(into, restored);
    }
    const returned = first ? new Map(this.snapshot.returned).set(returnedKey(machine, sessionId), first.projectId) : this.snapshot.returned;
    this.publish({ ...this.snapshot, drafts, holds, operations, returned });
  }
  queueSend(key: string, request: QueuedSendRequest, draftRevision: number): boolean {
    if (this.disposed || !this.queuedSends?.queue(request)) return false;
    if (this.snapshot.drafts.get(key)?.revision === draftRevision) this.clearDraft(key);
    return true;
  }
  discardQueued(machine: MachineKey, commandId: string, restore: (params: SessionSendParams) => Pick<Draft, 'text' | 'attachments'>) {
    const removed = this.queuedSends?.discard(commandId);
    if (!removed) return;
    const key = draftKey(machine, { sessionId: removed.sessionId });
    const current = this.snapshot.drafts.get(key);
    if (current && filled(current)) return;
    const back = restore(removed.params as SessionSendParams);
    this.recall(key, back.text, back.attachments);
  }
  setComposerState(key: string, composer: Draft['composer']) {
    const draft = this.snapshot.drafts.get(key) ?? emptyDraft;
    if (sameComposer(draft.composer, composer)) return;
    this.publish({ ...this.snapshot, drafts: new Map(this.snapshot.drafts).set(key, { ...draft, composer }) });
  }
  setSelection(key: string, selection: Draft['selection']) {
    const draft = this.snapshot.drafts.get(key) ?? emptyDraft;
    this.publish({ ...this.snapshot, drafts: new Map(this.snapshot.drafts).set(key, { ...draft, selection }) });
  }
  private listeners = new Set<() => void>();
  /** Revisions never repeat, so a late receipt cannot match a draft recreated after a discard. */
  private revision = 0;
  private uploads = new Map<string, () => void>();
  private disposed = false;
  getSnapshot = (): ClientSnapshot => this.snapshot;
  subscribe = (listener: () => void): (() => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private publish(snapshot: ClientSnapshot) {
    if (this.disposed) return;
    const previous = this.snapshot.drafts;
    this.snapshot = snapshot;
    if (snapshot.drafts !== previous) this.saveDrafts(previous, snapshot.drafts);
    for (const listener of this.listeners) listener();
  }
  private restoreDrafts(saved: Readonly<Record<string, SavedDraft>>) {
    const drafts = new Map(this.snapshot.drafts);
    for (const [key, entry] of Object.entries(saved)) {
      const mcpTags = restoredMcpTags(entry.mcpTags), automations = restoredAutomations(entry.automations);
      const draft: Draft = { ...emptyDraft, text: entry.text, ...(mcpTags.length ? { mcpTags } : {}), ...(automations.length ? { automations } : {}), revision: ++this.revision };
      drafts.set(key, draft);
      this.persisted.set(key, JSON.stringify(savedDraftOf(draft)));
    }
    this.snapshot = { ...this.snapshot, drafts };
  }
  private saveDrafts(previous: ReadonlyMap<string, Draft>, next: ReadonlyMap<string, Draft>) {
    if (!this.savedDrafts) return;
    for (const [key, draft] of next) if (previous.get(key) !== draft) this.saveDraft(key, draft);
    for (const key of previous.keys()) if (!next.has(key)) this.saveDraft(key, undefined);
  }
  private saveDraft(key: string, draft: Draft | undefined) {
    const saved = savedDraftOf(draft), text = saved && JSON.stringify(saved);
    if (this.persisted.get(key) === text) return;
    if (text === undefined) this.persisted.delete(key); else this.persisted.set(key, text);
    this.savedDrafts!.write(key, saved);
  }
  updateOutbox = (outbox: readonly OutboxEntry[]) => this.publish({ ...this.snapshot, outbox });
  machineWork(machine: string): MachineWork {
    const queued = this.queuedSends?.getSnapshot().filter(send => send.environmentId === machine && send.phase !== 'accepted').length ?? 0;
    return { ...machineWorkIn({ ...this.snapshot, outbox: host.outbox }, machine), queued };
  }
  /**
   * Deletes a reset machine's drafts with their uploads, its operations and its retry states: the
   * sessions they belong to are gone with its database. Its outbox goes with its connection.
   */
  forgetMachine(machine: string) {
    this.newProjects.delete(machine);
    this.createdProjects.delete(machine);
    this.ownedRunner?.forgetMachine(machine);
    for (const hold of this.snapshot.holds.values()) if (hold.machine === machine) this.untrack(hold.commandId);
    const holds = new Map([...this.snapshot.holds].filter(([, hold]) => hold.machine !== machine));
    const drafts = this.withoutDrafts(machine), operations = new Map(this.snapshot.operations), outboxRetries = new Map(this.snapshot.outboxRetries);
    for (const [key, operation] of operations) if (key.startsWith(`${machine}:`) || ('command' in operation && operation.command.machine === machine)) operations.delete(key);
    for (const key of outboxRetries.keys()) if (key.startsWith(`${machine}\n`)) outboxRetries.delete(key);
    this.publish({ ...this.snapshot, drafts, operations, outboxRetries, holds });
  }
  private withoutDrafts(machine: string): Map<string, Draft> {
    const drafts = new Map(this.snapshot.drafts);
    for (const [key, draft] of drafts) {
      if (!key.startsWith(`${machine}:`)) continue;
      for (const item of draft.attachments) { this.uploads.get(item.id)?.(); this.uploads.delete(item.id); }
      drafts.delete(key);
    }
    return drafts;
  }
  /** Ends the app's command runner: in-flight uploads abort and late results publish nothing. */
  dispose() {
    machineDataDisposed.delete(this.forgetDrafts);
    this.abortUploads(); this.disposed = true;
    this.ownedRunner?.dispose();
    for (const commandId of [...this.tracked.keys()]) this.untrack(commandId);
  }
  async retryOutbox(machine: string, commandId: string): Promise<void> {
    if (this.disposed) return;
    const key = retryKey(machine, commandId);
    const entry = host.outbox.find(entry => entry.env === machine && entry.commandId === commandId);
    if (!entry || this.snapshot.outboxRetries.get(key)?.kind === 'pending') return;
    if (machineStatus(machine).kind !== 'open') {
      const message = notOpenMessage(machine);
      this.publish({ ...this.snapshot, outboxRetries: new Map(this.snapshot.outboxRetries).set(key, { kind: 'error', message }) });
      return;
    }
    const local = [...this.snapshot.operations].find(([, operation]) => (operation.kind === 'pending' || operation.kind === 'uncertain') && operation.command.machine === machine && operation.command.commandId === commandId);
    if (local?.[1].kind === 'pending') return;
    this.publish({ ...this.snapshot, outboxRetries: new Map(this.snapshot.outboxRetries).set(key, { kind: 'pending' }) });
    try {
      if (local) {
        await this.retry(local[0]);
        const operation = this.snapshot.operations.get(local[0]);
        if (operation && 'message' in operation && operation.message) throw new Error(operation.message);
      } else await host.retry(commandId, machine);
      const retries = new Map(this.snapshot.outboxRetries); retries.delete(key);
      this.publish({ ...this.snapshot, outbox: host.outbox, outboxRetries: retries });
    } catch (error) {
      this.publish({ ...this.snapshot, outbox: host.outbox, outboxRetries: new Map(this.snapshot.outboxRetries).set(key, { kind: 'error', message: errorMessage(error) }) });
    }
  }
  /** Drops an accepted or refused operation that nothing shows any more; a pending or uncertain one stays. */
  forget(key: string) {
    const kind = this.snapshot.operations.get(key)?.kind;
    if (kind !== 'accepted' && kind !== 'refused') return;
    const operations = new Map(this.snapshot.operations); operations.delete(key);
    this.publish({ ...this.snapshot, operations });
  }
  /**
   * Drops an operation whose answer no longer matters, an uncertain one included, so the next
   * command under `key` goes out new: a queued message's hold, which ended with the connection it
   * was asked on, whatever its answer. Retried, its receipt would grant nothing. A pending one stays.
   */
  abandon(key: string) {
    const operation = this.snapshot.operations.get(key);
    if (!operation || operation.kind === 'pending') return;
    const operations = new Map(this.snapshot.operations); operations.delete(key);
    this.publish({ ...this.snapshot, operations });
  }
  clearAccepted(key: string) {
    if (this.snapshot.operations.get(key)?.kind !== 'accepted') return;
    const operations = new Map(this.snapshot.operations); operations.delete(key);
    this.publish({ ...this.snapshot, operations });
  }
  private draft(key: string, change: (draft: Draft) => Omit<Draft, 'revision'>) {
    const next = { ...change(this.snapshot.drafts.get(key) ?? emptyDraft), revision: ++this.revision };
    this.publish({ ...this.snapshot, drafts: new Map(this.snapshot.drafts).set(key, next) });
  }
  edit(key: string, text: string) { this.draft(key, draft => ({ ...draft, text })); }
  prefill(key: string, request: string, automations: readonly AutomationMention[] = []) {
    const current = this.snapshot.drafts.get(key) ?? emptyDraft;
    const text = withAgentRequest(current.text, request);
    if (text === current.text) return;
    this.draft(key, draft => ({ ...draft, text, automations: [...draft.automations ?? [], ...automations], selection: { start: text.length, end: text.length } }));
  }
  /** Replaces the draft's text and files with a sent message's, to edit and resend it. */
  recall(key: string, text: string, attachments: UploadItem[]) {
    for (const item of this.snapshot.drafts.get(key)?.attachments ?? []) { this.uploads.get(item.id)?.(); this.uploads.delete(item.id); }
    this.draft(key, draft => ({ ...draft, ...automationComposerText(text), attachments }));
  }
  setNoteCard(key: string, noteCard: NoteComposerCard | undefined) { this.draft(key, draft => ({ ...draft, noteCard })); }
  setObjectives(key: string, texts: readonly string[]) {
    const objectives = texts.map(normalizeObjective);
    const error = objectivesLimitError(objectives);
    if (error) throw new Error(error);
    this.draft(key, draft => ({ ...draft, objectives }));
  }
  addMcpTag(key: string, tag: McpTag) { this.draft(key, draft => ({ ...draft, mcpTags: [...draft.mcpTags ?? [], tag] })); }
  /** Keeps a new session's worktree on its draft, or with none, forgets the one it had. */
  setWorktree(key: string, worktree: DraftWorktree | undefined) {
    const { worktree: _gone, ...draft } = this.snapshot.drafts.get(key) ?? emptyDraft;
    this.publish({ ...this.snapshot, drafts: new Map(this.snapshot.drafts).set(key, worktree ? { ...draft, worktree } : draft) });
  }
  setNewSessionCheckout(key: string, checkout: DraftCheckout | undefined) {
    const current = this.snapshot.drafts.get(key) ?? emptyDraft;
    if (current.newSession?.checkout === checkout) return;
    const existing = current.newSession;
    const nextNewSession = checkout === undefined
      ? existing && (existing.config || existing.operator)
        ? { ...(existing.config ? { config: existing.config } : {}), operator: existing.operator }
        : undefined
      : { ...(existing?.config ? { config: existing.config } : {}), operator: existing?.operator ?? false, checkout };
    const { newSession: _gone, ...rest } = current;
    const next = nextNewSession ? { ...rest, newSession: nextNewSession } : rest;
    this.publish({ ...this.snapshot, drafts: new Map(this.snapshot.drafts).set(key, next) });
  }
  /** Adds an upload that is already running; `abort` stops it if the draft is discarded first. */
  addUpload(key: string, item: UploadItem, abort: () => void) {
    this.uploads.set(item.id, abort);
    this.draft(key, draft => ({ ...draft, attachments: [...draft.attachments, item] }));
  }
  /** Progress or completion of an upload; ignored once its draft was discarded or sent. */
  updateUpload(key: string, id: string, change: Partial<Omit<UploadItem, 'id'>>): boolean {
    if (!this.snapshot.drafts.get(key)?.attachments.some(item => item.id === id)) return false;
    if (change.state && change.state !== 'uploading') this.uploads.delete(id);
    this.draft(key, draft => ({ ...draft, attachments: draft.attachments.map(item => item.id === id ? { ...item, ...change } : item) }));
    return true;
  }
  /** Retry of a failed upload: it runs again under the same tile. */
  restartUpload(key: string, id: string, abort: () => void): boolean {
    if (this.snapshot.drafts.get(key)?.attachments.find(item => item.id === id)?.state !== 'failed') return false;
    this.uploads.set(id, abort);
    this.draft(key, draft => ({ ...draft, attachments: draft.attachments.map(item => {
      if (item.id !== id) return item;
      const next: UploadItem = { ...item, state: 'uploading', progress: 0 };
      delete next.error;
      return next;
    }) }));
    return true;
  }
  /** Takes a tile off the draft, stopping its upload if it still runs. */
  removeUpload(key: string, id: string) {
    const abort = this.uploads.get(id);
    this.uploads.delete(id);
    abort?.();
    this.draft(key, draft => ({ ...draft, attachments: draft.attachments.filter(item => item.id !== id) }));
  }
  private abortUploads() {
    const aborts = [...this.uploads.values()];
    this.uploads.clear();
    for (const abort of aborts) abort();
  }
  /** Empties a draft its send took, though the send's dispatch still holds the draft's lock. */
  private clearDraft(key: string) {
    for (const item of this.snapshot.drafts.get(key)?.attachments ?? []) this.uploads.delete(item.id);
    this.publish({ ...this.snapshot, drafts: new Map(this.snapshot.drafts).set(key, { ...emptyDraft, revision: ++this.revision }) });
  }
  private operation(key: string, operation: Operation) { this.publish({ ...this.snapshot, operations: new Map(this.snapshot.operations).set(key, operation) }); }
  async execute<M extends WriteMethod>(key: string, method: M, params: ParamsOf<M>, options: { machine: MachineKey; preserveDraft?: boolean; draftRevision?: number; commandId?: string; signal?: AbortSignal; appWritten?: boolean }): Promise<ResultOf<M> | undefined> {
    if (this.disposed || unresolved(this.snapshot.operations.get(key))) return;
    const commandId = options.commandId ?? crypto.randomUUID();
    const staged = this.snapshot.dispatching.get(key);
    const submitted = staged?.commandId === commandId ? staged : undefined;
    const stagedAt = submitted?.stagedAt;
    const command = frozen({ method, params: structuredClone(withUndo(method, params, stagedAt === undefined ? 0 : Date.now() - stagedAt, options.appWritten ?? false)), commandId, machine: options.machine }) as Envelope;
    // A composer names the draft revision it sent, whose text the message trims and may prefix
    // with MCP context; another sender's message clears the draft only when it is the draft's text.
    const linkTo = (linked: string, text: string, restoreText?: string): DraftLink | undefined => {
      const current = this.snapshot.drafts.get(linked);
      if (options.preserveDraft || !current) return undefined;
      if (options.draftRevision !== undefined) return { key: linked, revision: options.draftRevision, ...(restoreText ? { restoreText } : {}) };
      return current.text === text ? { key: linked, revision: current.revision } : undefined;
    };
    let link: DraftLink | undefined;
    if (command.method === 'sessions.send' || command.method === 'sessions.steer' || command.method === 'sessions.queue' || command.method === 'sessions.editLastTurn') {
      link = linkTo(draftKey(command.machine, { sessionId: command.params.sessionId }), command.params.text, command.method === 'sessions.editLastTurn' ? undefined : submitted?.draft.text);
    } else if (command.method === 'sessions.create') {
      link = linkTo(draftKey(command.machine, { projectId: command.params.projectId }), command.params.initialMessage?.text ?? '');
    }
    return this.deliver(key, command, link, options.signal) as Promise<ResultOf<M> | undefined>;
  }
  async retry(key: string): Promise<Accepted | undefined> {
    if (this.disposed) return;
    const operation = this.snapshot.operations.get(key);
    if (operation?.kind !== 'uncertain') return;
    if (machineStatus(operation.command.machine).kind !== 'open') {
      const message = notOpenMessage(operation.command.machine);
      this.operation(key, { ...operation, message }); return;
    }
    if (await this.deliver(key, operation.command, operation.draft, undefined, true) === undefined) return;
    const accepted = this.snapshot.operations.get(key);
    return accepted?.kind === 'accepted' ? accepted : undefined;
  }
  private async deliver(key: string, command: Envelope, draft?: DraftLink, signal?: AbortSignal, retry = false): Promise<ResultOf<WriteMethod> | undefined> {
    this.operation(key, { kind: 'pending', command, draft });
    try {
      const runnerKey = JSON.stringify([command.machine, key, command.commandId]);
      const outcome = retry ? await this.runner.retry(runnerKey)
        : await this.runner.execute(runnerKey, command.machine, command.method, command.params, { commandId: command.commandId, signal });
      if (outcome.kind === 'pending' || this.disposed) return;
      if (outcome.kind !== 'accepted') throw outcome.error;
      const result = outcome.value;
      if (command.method === 'sessions.create') this.createdProjects.set(command.machine, command.params.projectId);
      const cleared = draft && this.snapshot.drafts.get(draft.key)?.revision === draft.revision ? this.snapshot.drafts.get(draft.key) : undefined;
      if (draft && cleared) this.clearDraft(draft.key);
      this.operation(key, { kind: 'accepted', method: command.method, result, command } as Accepted);
      const undoMs = heldWindow(command);
      if (undoMs !== undefined && !this.disposed) {
        const { sessionId, revision } = result as { sessionId: string; revision: number };
        // The draft as staged at the tap, with the model, checkout and access it was sent with, and
        // the worktree its dispatch made, which a refusal keeps for the next send.
        const staged = [...this.snapshot.dispatching.values()].find(entry => entry.commandId === command.commandId)?.draft;
        const keepWorktree = command.method === 'sessions.create' && !!command.params.autoWorktreeBranch;
        const kept = cleared && staged ? { ...staged, ...(keepWorktree && cleared.worktree ? { worktree: cleared.worktree } : {}) } : cleared;
        const hold: HeldSend = { commandId: command.commandId, machine: command.machine, sessionId, revision, heldAt: Date.now(), undoMs, opKey: key, ...(kept && draft ? { draftKey: draft.key, draft: kept } : {}) };
        this.publish({ ...this.snapshot, holds: new Map(this.snapshot.holds).set(command.commandId, hold) });
        this.track(hold);
      }
      // The runner answers for every command there is; this one was a `WriteMethod`.
      return this.disposed ? undefined : result as ResultOf<WriteMethod>;
    } catch (error) {
      // A command its machine's connection never delivered (the machine was disconnected) stays
      // retryable under its id like an uncertain one; nothing resends it on its own (root E29).
      if (error instanceof HostError && (error.uncertain || error.kind === 'disconnected')) {
        this.operation(key, { kind: 'uncertain', command, draft, message: errorMessage(error) });
        return;
      }
      const pending = this.snapshot.operations.get(key);
      if (draft?.restoreText && pending?.kind === 'pending' && pending.command === command) {
        const current = this.snapshot.drafts.get(draft.key);
        if (current && current.revision !== draft.revision) this.edit(draft.key, current.text ? `${draft.restoreText}\n${current.text}` : draft.restoreText);
      }
      this.operation(key, { kind: 'refused', message: errorMessage(error), ...(error instanceof HostError && error.wire?.reason ? { reason: error.wire.reason } : {}),
        ...(error instanceof HostError && error.wire?.current != null ? { current: error.wire.current } : {}) });
    }
  }
}
