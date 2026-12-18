import { createContext, useCallback, useContext, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { useStoreSelector } from '@minicode/client/react';
import { formatAgo, sessionDisplayTitle, type HarnessId } from '@minicode/core';
import { StyleSheet, Text, View } from 'react-native';
import { archiveHasMore, archivedSideChats, confirmDeleteAllArchived, confirmDeleteArchived, createArchivePages, deleteConversation, listEveryArchived, listFailureCopy, unarchiveConversation, type ArchiveFetch } from '@minicode/minibot';
import type { HostSessionSummary } from '@minicode/protocol';
import { refKey } from '../app/source';
import { liveModals as modals } from '../modals/modals';
import { Caption } from '../settings/controls';
import { ArchivedChatRow, DeleteAllAction } from '../settings/ArchivedChats';
import { Button } from '../ui/Button';
import { LiveDots } from '../ui/LiveDots';
import { RowsSkeleton } from '../ui/Skeleton';
import { StatePanel } from '../ui/StatePanel';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { useNow } from '@minicode/ui-native';
import { Page, useLease, useLiveNavigation, useMachineOpen, usePageEnd, useRuntime, useShownOffline } from './runtime';
import { CommandStatus, UnconfirmedActions } from './Requests';
import { useListFailureNotice, useMachineBanner } from './connectionNotices';

type GroupEnds = Map<string, () => boolean>;
const ArchiveEnds = createContext<GroupEnds | null>(null);

function useArchivePages(environmentId: string, active: boolean, changes: string) {
  const { host } = useRuntime();
  const fetchPage = useCallback<ArchiveFetch>((page, signal) => host.call('sessions.archive', page, { env: environmentId, signal }), [host, environmentId]);
  const pages = useMemo(() => createArchivePages(fetchPage), [fetchPage]);
  const state = useSyncExternalStore(pages.subscribe, pages.getSnapshot);
  useEffect(() => {
    if (!active) return;
    pages.refresh();
    return () => pages.stop();
  }, [pages, active, changes]);
  const ends = useContext(ArchiveEnds);
  useEffect(() => {
    if (!ends) return;
    ends.set(environmentId, () => {
      const now = pages.getSnapshot();
      if (!active || now.error || !archiveHasMore(now)) return false;
      pages.more();
      return true;
    });
    return () => { ends.delete(environmentId); };
  }, [ends, environmentId, pages, active]);
  return { pages, state, fetchPage };
}

function MachineArchives({ environmentId, name }: { environmentId: string; name: string }) {
  const { source, machines } = useRuntime(), navigation = useLiveNavigation(), open = useMachineOpen(environmentId), offline = useShownOffline(environmentId), now = useNow();
  const lease = useMemo(() => source.client.indexes.acquire(environmentId), [source, environmentId]), index = useLease(lease);
  const indexed = archivedSideChats(index.rows);
  const { pages, state, fetchPage } = useArchivePages(environmentId, open && index.loaded, indexed.map(row => row.id).sort().join(' '));
  const rows = state.rows;
  // Actions queued while reconnecting would run later against rows the user hasn't seen refreshed.
  const enabled = open && index.loaded && !index.error && rows.every(row => index.freshProjects.has(row.projectId));
  // A confirmation can stay open across a reconnect, so each command checks the list as it is now.
  const current = (row: HostSessionSummary) => {
    const now = lease.getSnapshot();
    return machines.status(environmentId).kind === 'open' && now.loaded && !now.error && now.freshProjects.has(row.projectId) && now.rows.some(item => item.id === row.id && item.archived);
  };
  useListFailureNotice(index.error && open ? { machine: environmentId, info: { tone: 'warn', ...listFailureCopy(index.error, name), action: { kind: 'reload', label: 'Retry' } } } : undefined);
  const [changed, setChanged] = useState(false), [unlisted, setUnlisted] = useState<string>();
  const [attempts, setAttempts] = useState<ReadonlyMap<string, HostSessionSummary>>(new Map());
  const outcomes = useStoreSelector(source.client.commands, state => state);
  function remember(key: string, row: HostSessionSummary) { setAttempts(previous => new Map(previous).set(key, row)); }
  async function remove(row: HostSessionSummary) {
    if (!await confirmDeleteArchived(props => modals.openUntilClosed('confirm', props))) return;
    await send([row]);
  }
  async function removeAll() {
    if (!await confirmDeleteAllArchived(props => modals.openUntilClosed('confirm', props))) return;
    setUnlisted(undefined);
    let every: HostSessionSummary[];
    try { every = await listEveryArchived(fetchPage, new AbortController().signal); }
    catch (error) { setUnlisted(`Nothing was deleted: ${error instanceof Error ? error.message : String(error)}`); return; }
    await send(every);
  }
  async function send(captured: readonly HostSessionSummary[]) {
    setChanged(false);
    for (const row of captured) {
      if (!current(row)) { setChanged(true); continue; }
      const key = `${refKey({ environmentId, sessionId: row.id })}:delete`;
      remember(key, row);
      await deleteConversation(source.client.commands, key, environmentId, { projectId: row.projectId, sessionId: row.id });
    }
  }
  const restore = async (row: HostSessionSummary, key: string) => { if (!current(row)) { setChanged(true); return; } remember(`${key}:restore`, row); await unarchiveConversation(source.client.commands, `${key}:restore`, environmentId, { projectId: row.projectId, sessionId: row.id }); };
  async function actions(row: HostSessionSummary, key: string) {
    const action = await modals.openUntilClosed('archived-chat', { title: sessionDisplayTitle(row.title, row.harness as HarnessId), enabled });
    if (action === 'restore') await restore(row, key);
    else if (action === 'delete') await remove(row);
  }
  return <View style={styles.machine}>
    <View style={styles.head}><Caption>{name}</Caption>{(rows.length > 1 || rows.length > 0 && archiveHasMore(state)) && <DeleteAllAction label={`Delete all on ${name}`} disabled={!enabled} onPress={() => { void removeAll(); }} />}</View>
    {rows.length > 0 && !open && <Text style={styles.note}>Offline · read-only</Text>}
    {changed && <Text accessibilityRole="alert" style={styles.note}>Archived conversations changed. Nothing was sent for them; review the list and try again.</Text>}
    {unlisted && <Text accessibilityRole="alert" style={styles.note}>{unlisted}</Text>}
    {!state.loaded && !state.error ? !offline ? <RowsSkeleton label={`Loading archives on ${name}`} rows={2} /> : <StatePanel compact surface mood="curious" badge="unplug" title={`${name} is offline`} />
      : state.loaded && !rows.length && !archiveHasMore(state) ? <StatePanel compact surface mood="empty" badge="archive" title="Nothing archived" />
      : rows.length > 0 && <View style={styles.rows}>
        {rows.map((row, position) => { const key = refKey({ environmentId, sessionId: row.id }); return <View key={row.id}>
          {position > 0 && <View style={styles.separator} />}
          <ArchivedChatRow title={sessionDisplayTitle(row.title, row.harness as HarnessId)} when={formatAgo(row.updatedAt, now, 'worded')} onActions={() => { void actions(row, key); }} onOpen={() => navigation.navigate('Conversation', { environmentId, sessionId: row.id })} />
          <CommandStatus operation={`${key}:restore`} /><CommandStatus operation={`${key}:delete`} />
        </View>; })}
      </View>}
    {state.loading && state.loaded && <View testID="archive-loading" accessible accessibilityRole="progressbar" accessibilityLabel={`Loading more archives on ${name}`} style={styles.status}><LiveDots /></View>}
    {state.error && <View testID="archive-error" style={styles.status}><Text accessibilityRole="alert" numberOfLines={2} style={styles.error}>{state.error}</Text><Button small label="Retry" variant="quiet" disabled={!open} onPress={() => pages.retry()} /></View>}
    {[...attempts].filter(([key, row]) => !rows.some(current => current.id === row.id) && outcomes.has(key) && outcomes.get(key)?.kind !== 'accepted').map(([key, row]) => <View key={key}><Text style={type.body}>{sessionDisplayTitle(row.title, row.harness as HarnessId)}</Text><CommandStatus operation={key} /></View>)}
  </View>;
}
export function ArchiveGroups() {
  const runtime = useRuntime(), state = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot);
  useMachineBanner(state.machines.filter(machine => machine.state === 'paired').map(machine => machine.environmentId));
  const [ends] = useState<GroupEnds>(() => new Map());
  const machines = state.machines;
  usePageEnd(useCallback(() => { for (const machine of machines) if (ends.get(machine.environmentId)?.()) return; }, [machines, ends]));
  return <ArchiveEnds.Provider value={ends}><View style={{ gap: 12 }}><UnconfirmedActions skip={['delete', 'restore']} />{machines.map(machine => <MachineArchives key={machine.environmentId} environmentId={machine.environmentId} name={machine.name} />)}{!machines.length && <StatePanel compact surface mood="curious" badge="unplug" title="No machines yet" detail="Archived chats stay on the machine that ran them." />}</View></ArchiveEnds.Provider>;
}
export function Archives() { return <Page title="Archived" scroll><ArchiveGroups /></Page>; }
const styles = themed(() => StyleSheet.create({
  machine: { gap: 8, marginBottom: 14 },
  head: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12, minHeight: 32, paddingRight: 4 },
  note: { ...type.meta, paddingHorizontal: 14 },
  rows: { borderRadius: 26, backgroundColor: colors.surface, overflow: 'hidden' },
  separator: { height: 1, marginHorizontal: 16, backgroundColor: colors.line },
  status: { minHeight: 44, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 10, paddingHorizontal: 14 },
  error: { ...type.meta, color: colors.attn, flexShrink: 1 },
}));
