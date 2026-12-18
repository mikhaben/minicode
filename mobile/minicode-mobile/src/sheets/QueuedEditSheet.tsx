import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';
import { AppState, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { attachmentCategory, editHoldNotice, queuedEditChanged, queuedEditTag, queuePosition } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { Attachment, HostSession } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { operationKey, unresolved } from '../data/commands';
import type { MachineKey } from '../data/machines';
import { sessionState, useSessionSelector } from '../data/sessionStore';
import { AttachmentTile } from '../chat/attachments/AttachmentTile';
import { useAttach, useUploads, type OpenSheet } from '../chat/attachments/useUploads';
import { fileSource, keepQueuedVersion, patchQueuedEdit, queuedEditDraftKey, queuedEditResult, useQueuedEdit, type QueuedEditResult } from '../chat/queuedEdits';
import { GONE_NOTICE, QueuedEditNotice } from '../chat/QueuedEditNotice';
import { activeRun } from '../chat/requestState';
import { font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { openSheetUntilClosed, type SheetContentProps } from './sheetContext';


export type QueuedEditProps = {
  machineKey: MachineKey; sessionId: string; queueId: string;
  /** Puts a decision back on the machine and answers whether it went through; the sheet closes only then. */
  decide: (result: QueuedEditResult) => Promise<boolean>;
};

const NO_FILES: readonly Attachment[] = [];
/** The queue as the sheet reads it: whether the session is loaded, whether a turn runs, whether the queue is paused, and every queued id. */
const queueOf = (state: LoadState<HostSession>) => {
  const value = retained(state);
  const ids = (value?.session.queuedMessages ?? []).map(item => item.id).join('\n');
  return `${!!value}\t${!!value && (value.status === 'running' || !!value.session.busy)}\t${value?.session.queueStatus === 'paused'}\t${ids}`;
};

/**
 * The session's queued edit (`queuedEdits`) whole, in a sheet, when the composer's field held a
 * draft as the edit began (mock 04 · iPhone): its field on the edit's tint, the files it has and the composer's Attach for more and
 * for skills, its tag and place in the queue. Save puts it back; emptied, Save reads Remove;
 * Cancel gives it back unchanged. The sheet closes once the machine confirmed the decision and
 * shows why otherwise, the edit kept; while the decision travels the edit is read-only. Stop sits
 * beside Save while the turn runs. Once the message left the queue, an untouched edit closes and
 * a changed one offers Send as new message or Discard; a file Attach is still picking counts as a
 * change. One sent without the machine confirming it is read-only, and Send again repeats it.
 * Going to the background saves the edit if nothing still uploads, before the dropped connection
 * ends the hold; swiped away, the composer decides (`Composer.openEdit`). The tag says when the
 * message is not held. Once the machine refused a save because another device changed the
 * message after the edit began (`conflict`), nothing saves until the user keeps the newer version
 * or their edit.
 */
export function QueuedEditSheet({ machineKey, sessionId, queueId, decide, resolve }: SheetContentProps<'queued-edit'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { client, snapshot } = useClient();
  const stored = useQueuedEdit(machineKey, sessionId);
  const edit = stored?.queueId === queueId ? stored : undefined;
  const key = queuedEditDraftKey(machineKey, sessionId, queueId);
  const uploads = useUploads(key, machineKey);
  const setText = (text: string) => patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, text }));
  // A skill picked through Attach lands in this field, as the composer's does in its own.
  const insert = useCallback((word: string) => patchQueuedEdit(machineKey, sessionId, queueId, current =>
    ({ ...current, text: `${current.text}${current.text && !/\s$/.test(current.text) ? ' ' : ''}${word} ` })), [machineKey, sessionId, queueId]);
  const open: OpenSheet = (kind, props) => openSheetUntilClosed(kind, props, { stackBehavior: 'push' });
  const attach = useAttach({ draft: key, machineKey, catalog: { sessionId }, mcp: undefined, uploads, open, insert, queuedEdit: true });
  const [loadedText, runningText, pausedText, idsText] = useSessionSelector(machineKey, sessionId, queueOf).split('\t');
  const ids = idsText ? idsText.split('\n') : [];
  const running = runningText === 'true';
  const gone = loadedText === 'true' && !ids.includes(queueId);
  const text = edit?.text ?? '';
  const kept = edit?.kept ?? NO_FILES;
  const saving = !!edit?.saving;
  const conflict = edit?.conflict;
  const locked = saving || !!edit?.unconfirmed;
  // Attach is open (its sheet, then the picker): a file it picks lands in the edit afterwards.
  const [attaching, setAttaching] = useState(false);
  const changed = !!edit && (attaching || uploads.items.length > 0
    || queuedEditChanged({ text: edit.original.text, files: edit.original.files.map(fileSource) }, { text, files: kept.map(fileSource) }));
  const content = !!text.trim() || kept.length > 0 || uploads.items.length > 0;

  const settled = useRef(false);
  const finish = async (value: QueuedEditResult) => {
    if (settled.current || !edit || edit.saving) return;
    if (!await decide(value) || settled.current) return;
    settled.current = true;
    resolve(value);
  };
  const result = () => edit && queuedEditResult(edit, uploads.items, gone);
  // An edit that ended elsewhere leaves nothing to show.
  useEffect(() => {
    if (edit || settled.current) return;
    settled.current = true;
    resolve({ action: 'cancel' });
  });
  const background = useEffectEvent(() => {
    const value = result();
    if (value && !gone && !conflict && !attaching && !uploads.pending) void finish(value);
  });
  useEffect(() => {
    // The machine ends a hold when the phone's connection drops, so the edit goes back before iOS suspends the app.
    const subscription = AppState.addEventListener('change', next => { if (next === 'background') background(); });
    return () => subscription.remove();
  }, []);
  useEffect(() => { if (gone && !changed && !saving) void finish({ action: 'cancel' }); });
  const pickFiles = () => {
    setAttaching(true);
    void attach().finally(() => setAttaching(false));
  };
  // The newer version replaces the edit, the files added to it included; or the edit is kept, to save over it.
  const keepVersion = (newer: boolean) => {
    if (!conflict || saving) return;
    if (newer) for (const item of uploads.items) uploads.remove(item.id);
    keepQueuedVersion(machineKey, sessionId, queueId, newer);
  };

  const stopKey = operationKey(machineKey, `stop:${sessionId}`);
  const stopping = unresolved(snapshot.operations.get(stopKey));
  const stop = () => {
    const value = retained(sessionState(machineKey, sessionId));
    const runId = value ? activeRun(value) ?? value.runId ?? undefined : undefined;
    if (runId) void client.execute(stopKey, 'sessions.cancel', { sessionId, runId }, { machine: machineKey });
  };

  const tag = gone ? 'No longer queued' : edit?.hold.kind === 'asking' ? 'Holding…' : queuedEditTag({ ids, running, paused: pausedText === 'true' }, queueId);
  const position = gone ? undefined : queuePosition(ids, queueId);
  const notice = gone ? GONE_NOTICE : edit && editHoldNotice(edit.hold);
  const primary = saving ? (gone ? 'Sending…' : 'Saving…') : edit?.unconfirmed ? 'Send again' : gone ? 'Send as new message' : content ? 'Save' : 'Remove';
  return <View>
    <View style={styles.head}>
      <Icon name="pencil" size={14} color={theme.accent} />
      <Text accessibilityRole="header" style={styles.tag}>{tag}</Text>
      {position && <Text style={styles.position}>· {position}</Text>}
    </View>
    <QueuedEditNotice conflict={!gone && !!conflict} {...(notice ? { notice } : {})} saving={saving} onKeep={keepVersion} style={styles.notice} />
    <View testID="queued-edit-field" style={styles.field}>
      {(kept.length > 0 || uploads.items.length > 0) && <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" contentContainerStyle={styles.files}>
        {kept.map(file => <AttachmentTile key={fileSource(file)} edge="composer" kind={attachmentCategory(file.name, file.mimeType)} name={file.name} origin={file.origin}
          onRemove={() => { if (!locked) patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, kept: current.kept.filter(item => item !== file) })); }} />)}
        {uploads.items.map(item => <AttachmentTile key={item.id} edge="composer" kind={item.kind} name={item.name} {...(item.kind === 'image' ? { imageUri: item.uri } : {})}
          {...(item.state === 'uploading' ? { progress: item.progress } : {})} failed={item.state === 'failed'}
          onRemove={() => { if (!locked) uploads.remove(item.id); }} onRetry={() => uploads.retry(item.id)} />)}
      </ScrollView>}
      <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel="Queued message" multiline autoFocus value={text} onChangeText={setText} editable={!locked}
        placeholderTextColor={theme.textTertiary} style={styles.input} />
      <Pressable accessibilityRole="button" accessibilityLabel="Attach" hitSlop={8} disabled={locked || attaching} onPress={pickFiles} style={({ pressed }) => [styles.attach, pressed && styles.pressed]}>
        <Icon name="plus" size={20} color={theme.textTertiary} />
      </Pressable>
    </View>
    {edit?.error && <Text accessibilityRole="alert" style={styles.error}>{edit.error}</Text>}
    <View style={styles.actions}>
      <View style={styles.grow}><Button label={gone ? 'Discard' : 'Cancel'} disabled={saving} onPress={() => { void finish({ action: 'cancel' }); }} /></View>
      {running && <Button label="Stop" disabled={stopping} onPress={stop} />}
      <View style={styles.grow}><Button label={primary} variant={!gone && !content ? 'danger' : 'primary'} disabled={saving || (!gone && !!conflict) || (gone && !content) || uploads.pending || attaching}
        onPress={() => { const value = result(); if (value) void finish(value); }} /></View>
    </View>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  head: { flexDirection: 'row', alignItems: 'center', gap: 6, marginHorizontal: 10, marginTop: 4, marginBottom: 10 },
  tag: { color: theme.accent, fontSize: font.meta, fontWeight: '600' },
  position: { color: theme.textTertiary, fontSize: font.meta },
  notice: { marginHorizontal: 10, marginBottom: 10 },
  error: { marginHorizontal: 10, marginTop: 8, color: theme.failed, fontSize: font.meta },
  // 02 · Unfold: the edit's accent tint, without an outline of its own (owner, 2026-10-23).
  field: { marginHorizontal: 4, padding: 4, paddingBottom: 42, borderRadius: radius.md, borderWidth: 1, borderColor: theme.accentLine, backgroundColor: theme.accentSoft },
  files: { gap: 8, paddingHorizontal: 6, paddingTop: 6, paddingBottom: 4 },
  input: { minHeight: 88, maxHeight: 240, color: theme.text, fontSize: font.body, lineHeight: 22, paddingVertical: 8, paddingHorizontal: 8, textAlignVertical: 'top' },
  attach: { position: 'absolute', left: 4, bottom: 4, width: 38, height: 38, alignItems: 'center', justifyContent: 'center' },
  pressed: { transform: [{ scale: 0.92 }] },
  actions: { flexDirection: 'row', alignItems: 'center', gap: 8, marginTop: 12, marginHorizontal: 4 },
  grow: { flex: 1 },
});
