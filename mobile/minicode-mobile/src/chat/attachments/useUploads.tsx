import { useCallback, useMemo, useSyncExternalStore } from 'react';
import { createUploadQueue, nativeFileSize } from '@minicode/platform-native';
import { host } from '@minicode/host';
import { attachmentCategory, attachmentLimitWarning, attachmentSizeError, kindFromMime, mergeAttachments, newMcpTag, noteComposerCard, sameMcpServer, taggedMcpServers } from '@minicode/core';
import type { Attachment } from '@minicode/protocol';
import { useClientCommands } from '../../app/ClientContext';
import { errorMessage } from '../../app/types';
import { emptyDraft, type ClientCommands, type UploadItem } from '../../data/commands';
import type { MachineKey } from '../../data/machines';
import type { SheetKind, SheetProps, SheetResult } from '../../sheets/sheetContext';
import { toast } from '../../ui/Toast';
import { pickFrom, type Picked } from './pickers';


/** One file at a time leaves room for transcript deltas (perf.md §5); the owner is app-wide. */
const uploadQueues = new WeakMap<ClientCommands, ReturnType<typeof createUploadQueue>>();

/** Uploads one tile's file under the draft; its progress and result land on the tile unless the tile is gone. */
function upload(client: ClientCommands, key: string, item: UploadItem, env: MachineKey, register: (abort: () => void) => boolean) {
  const abort = new AbortController();
  if (!register(() => abort.abort())) return;
  let queue = uploadQueues.get(client);
  if (!queue) { queue = createUploadQueue(host); uploadQueues.set(client, queue); }
  void queue.upload(item, { environmentId: env, signal: abort.signal,
    onProgress: (sent, total) => { if (!abort.signal.aborted) client.updateUpload(key, item.id, { progress: total ? sent / total : 1 }); },
  }).then(({ blobId }) => {
    if (!abort.signal.aborted) client.updateUpload(key, item.id, { state: 'ready', progress: 1, blobId });
  }, error => {
    if (!abort.signal.aborted) {
      const message = errorMessage(error);
      if (client.updateUpload(key, item.id, { state: 'failed', error: message })) toast({ text: message });
    }
  });
}

function sizeOf(file: Picked): number {
  if (file.size !== undefined) return file.size;
  try { return nativeFileSize(file.uri); } catch { return 0; }
}

export type Uploads = {
  items: readonly UploadItem[];
  /** Adds and starts the picked files; a batch over the size or count limit shows the limit. */
  add: (picked: readonly Picked[]) => void;
  remove: (id: string) => void;
  retry: (id: string) => void;
  /** The uploaded files as a message sends them. */
  ready: Attachment[];
  /** A tile still uploading or failed: sending now would leave it out. */
  pending: boolean;
};

/**
 * The draft's attachments (D23, D65): each picked file uploads at once through core `uploadBlob`
 * and becomes an `Attachment` when its blob is complete. The limits and their messages are the
 * desktop's (core `attachmentSizeError`, `mergeAttachments`, `attachmentLimitWarning`).
 */
/** The uploads that completed, as a message's attachments. */
export const readyAttachments = (items: readonly UploadItem[]): Attachment[] => items.flatMap((item): Attachment[] => item.state === 'ready' && item.blobId
  ? [{ blobId: item.blobId, name: item.name, mimeType: item.mimeType, size: item.size, kind: kindFromMime(item.mimeType) }] : []);
/** A sent message's files as completed uploads, to send again from the draft (desktop `lastTurnRecall`). */
export const sentUploads = (attachments: readonly Attachment[]): UploadItem[] => attachments.flatMap((file): UploadItem[] => file.blobId
  ? [{ id: crypto.randomUUID(), name: file.name, mimeType: file.mimeType, size: file.size, kind: attachmentCategory(file.name, file.mimeType), state: 'ready', progress: 1, uri: '', blobId: file.blobId }] : []);

export function useUploads(key: string, env: MachineKey): Uploads {
  const client = useClientCommands();
  // Only this draft's files: a change anywhere else in the client's state renders nothing here.
  const items = useSyncExternalStore(client.subscribe, () => (client.getSnapshot().drafts.get(key) ?? emptyDraft).attachments);
  const add = useCallback((picked: readonly Picked[]) => {
    if (!picked.length) return;
    const sized = picked.map(file => ({ ...file, size: sizeOf(file) }));
    const tooLarge = attachmentSizeError(sized);
    if (tooLarge) { toast({ text: tooLarge }); return; }
    const existing = client.getSnapshot().drafts.get(key)?.attachments ?? [];
    const incoming: UploadItem[] = sized.map(file => ({
      id: crypto.randomUUID(), name: file.name, mimeType: file.mimeType, size: file.size, kind: attachmentCategory(file.name, file.mimeType),
      state: 'uploading', progress: 0, uri: file.uri,
    }));
    const accepted = mergeAttachments(existing, incoming);
    const warning = attachmentLimitWarning(existing, incoming, accepted);
    for (const item of accepted.slice(existing.length)) upload(client, key, item, env, abort => { client.addUpload(key, item, abort); return true; });
    if (warning) toast({ text: warning });
  }, [client, key, env]);
  const remove = useCallback((id: string) => client.removeUpload(key, id), [client, key]);
  const retry = useCallback((id: string) => {
    const item = client.getSnapshot().drafts.get(key)?.attachments.find(entry => entry.id === id);
    if (item) upload(client, key, item, env, abort => client.restartUpload(key, id, abort));
  }, [client, key, env]);
  const ready = useMemo(() => readyAttachments(items), [items]);
  return { items, add, remove, retry, ready, pending: items.some(item => item.state !== 'ready') };
}

/** The composer's sheet opener: resolves once the sheet has closed, so the next sheet or picker never overlaps it (D04). */
export type OpenSheet = <K extends SheetKind>(kind: K, props: SheetProps<K>) => Promise<SheetResult<K> | undefined>;
export type AttachChoice = 'camera' | 'photos' | 'files' | 'objective' | 'operator' | 'mcp' | 'notes' | 'commands';
/** The folder and harness whose MCP servers MCP tools lists. */
export type McpTarget = { cwd: string; harness: string };

/**
 * The composer's + button (mockup `attach` sheet, app.js:735-741): Camera, Photos and Files pick
 * and upload; Objective (offered with `onObjective`) and Operator (offered with `operator`, whether
 * it is on) hand over to the composer (D107); MCP tools inserts the picked server's tag as the
 * desktop composer does (core `newMcpTag`, one tag per server), Notes sets the draft's note card,
 * and Skills inserts `/{invocation}`. `objectives` counts the ones already there.
 * MCP tools needs the session's folder and harness. A refused permission shows where to allow it.
 * A queued message's edit (`queuedEdit`) offers the pickers and Skills.
 */
export function useAttach({ draft, machineKey, catalog, mcp, uploads, open, insert, operator, onOperator, objectives = 0, onObjective, queuedEdit = false }: {
  draft: string; machineKey: MachineKey; catalog: { sessionId: string; harness?: string | undefined } | { projectId: string }; mcp: McpTarget | undefined;
  uploads: Uploads; open: OpenSheet; insert: (text: string) => void; operator?: boolean; onOperator?: () => void;
  objectives?: number; onObjective?: () => void; queuedEdit?: boolean;
}): () => Promise<void> {
  const client = useClientCommands();
  const { add } = uploads;
  const sessionId = 'sessionId' in catalog ? catalog.sessionId : undefined;
  const harness = 'sessionId' in catalog ? catalog.harness : undefined;
  const projectId = 'projectId' in catalog ? catalog.projectId : undefined;
  const mcpCwd = mcp?.cwd, mcpHarness = mcp?.harness;
  return useCallback(async () => {
    const choice = await open('attach', {
      mcp: mcpCwd !== undefined && mcpHarness !== undefined, ...(onObjective ? { objectives } : {}), ...(operator === undefined ? {} : { operator }),
      ...(queuedEdit ? { queuedEdit } : {}),
    });
    if (!choice) return;
    if (choice === 'objective') { onObjective?.(); return; }
    if (choice === 'operator') { onOperator?.(); return; }
    if (choice === 'mcp') {
      const server = mcpCwd !== undefined && mcpHarness !== undefined && await open('mcp-tools', { machine: machineKey, cwd: mcpCwd, harness: mcpHarness });
      if (!server) return;
      const current = client.getSnapshot().drafts.get(draft) ?? emptyDraft;
      const tags = current.mcpTags ?? [];
      const tagged = tags.find(tag => sameMcpServer(tag.server, server));
      const tag = tagged ?? newMcpTag(server, tags);
      if (!tagged) client.addMcpTag(draft, tag);
      if (!tagged || !taggedMcpServers(current.text, [tag]).length) insert(tag.token);
      return;
    }
    if (choice === 'notes') {
      const note = await open('attach-notes', { machineKey });
      if (note) client.setNoteCard(draft, noteComposerCard(note));
      return;
    }
    if (choice === 'commands') {
      const skill = await open('commands', sessionId !== undefined ? { machine: machineKey, sessionId, harness } : { machine: machineKey, projectId: projectId ?? '' });
      if (skill) insert(`/${skill.invocation}`);
      return;
    }
    try {
      add(await pickFrom(choice));
    } catch (error) {
      toast({ text: errorMessage(error) });
    }
  }, [open, machineKey, client, draft, sessionId, harness, projectId, mcpCwd, mcpHarness, insert, add, operator, onOperator, objectives, onObjective, queuedEdit]);
}
