import { memo, useCallback, useEffect, useState, useSyncExternalStore } from 'react';
import { AppState, Pressable, StyleSheet, Text, View } from 'react-native';
import { host } from '@minicode/host';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { machineStatus, onMachineStatus } from '../app/hostRuntime';
import { useProjectAppearance } from '../data/appearance';
import type { MachineKey } from '../data/machines';
import { sessionState, subscribeSession, type SessionState } from '../data/sessionStore';
import { font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { useConnectionBannerVisible } from '../ui/ConnectionBanner';
import { HeaderBand, HeaderButton } from '../ui/PageHeader';
import { Icon } from '../ui/Icon';
import { MachineIcon } from '../ui/MachineIcon';
import { Mascot } from '../ui/Mascot';
import { ProjectMark } from '../ui/ProjectMark';
import { SyncSpinner } from '../ui/SyncSpinner';


type ChatHeaderNavigation = {
  isFocused(): boolean;
  addListener(event: 'blur', listener: () => void): () => void;
};

function isSessionRefreshing(state: SessionState): boolean {
  return state.kind === 'error' && !!state.previous && !!(state.resyncing || state.offline || state.savedAt !== undefined);
}

function useSessionRefreshing(machineKey: MachineKey, sessionId: string | undefined): boolean {
  const subscribe = useCallback(
    (listener: () => void) => sessionId === undefined ? () => {} : subscribeSession(machineKey, sessionId, listener),
    [machineKey, sessionId],
  );
  return useSyncExternalStore(
    subscribe,
    () => sessionId === undefined ? false : isSessionRefreshing(sessionState(machineKey, sessionId)),
  );
}

function useChatCatchUp(machineKey: MachineKey, navigation: ChatHeaderNavigation | undefined): boolean {
  const [waitingRound, setWaitingRound] = useState<number>();
  useEffect(() => {
    if (!navigation) return;
    let away = false;
    const appState = AppState.addEventListener('change', next => {
      if (next === 'background') away = true;
      else if (next === 'active' && away) {
        away = false;
        if (navigation.isFocused()) setWaitingRound(current => (current ?? 0) + 1);
      }
    });
    const blur = navigation.addListener('blur', () => setWaitingRound(undefined));
    return () => { appState.remove(); blur(); };
  }, [navigation]);
  useEffect(() => {
    if (waitingRound === undefined) return;
    const abort = new AbortController();
    let inFlight: AbortController | undefined;
    const ping = () => {
      if (abort.signal.aborted || machineStatus(machineKey).kind !== 'open') return;
      inFlight?.abort();
      const current = inFlight = new AbortController();
      host.call('backend.ping', {}, { env: machineKey, signal: current.signal }).then(() => {
        if (abort.signal.aborted || current.signal.aborted) return;
        setWaitingRound(round => round === waitingRound ? undefined : round);
      }, () => {
        if (abort.signal.aborted || current.signal.aborted) return;
        if (machineStatus(machineKey).kind === 'open') setWaitingRound(round => round === waitingRound ? undefined : round);
      });
    };
    ping();
    const stop = onMachineStatus(machineKey, status => {
      if (status.kind === 'open') ping();
      else { inFlight?.abort(); inFlight = undefined; }
    });
    return () => { abort.abort(); inFlight?.abort(); stop(); };
  }, [waitingRound, machineKey]);
  return waitingRound !== undefined;
}


/** The mockup's tile: the project's mark on its color at 16% (app.js:119). */
const TILE = 40;

/**
 * The chat header (mockup `chatHead`, app.js:395-400): the project's mark tile (its mascot hopping
 * while it works, an amber badge while it needs you, root D27), none for a project without a mark, the title, and "{project} · {machine}" with the
 * machine's icon. An agent's thread wears its own mascot (`agentMascot`) in neutral ink and names
 * the session that runs it (`parent`) instead (D237). Tapping it opens the session sheet; the trailing ••• opens the
 * session menu. It selects primitives only, so streaming never re-renders it (PC-7).
 */
export const ChatHeader = memo(function ChatHeader({ title, projectName, project, machineKey, machineName, parent, agentMascot, needs, working, syncing, sessionId, blank = false, unanswering = false, navigation, onDetails, onMenu, menuDisabled }: {
  title: string; projectName: string; project: { cwd: string; machine: MachineKey }; machineKey: MachineKey; machineName: string;
  parent?: string; agentMascot?: string | null; needs: boolean; working: boolean; syncing?: boolean;
  sessionId?: string; blank?: boolean; unanswering?: boolean; navigation?: ChatHeaderNavigation;
  onDetails: () => void; onMenu: () => void; menuDisabled: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { color, mark } = useProjectAppearance(project);
  const refreshing = useSessionRefreshing(machineKey, sessionId);
  const returning = useChatCatchUp(machineKey, navigation);
  const bannerVisible = useConnectionBannerVisible();
  const showSync = syncing ?? (sessionId !== undefined && !blank && !unanswering && !bannerVisible && (refreshing || returning));
  return <HeaderBand>
    <Pressable accessibilityRole="button" accessibilityLabel="Session details" accessibilityHint={title} onPress={onDetails} style={({ pressed }) => [styles.identity, pressed && styles.pressed]}>
      {(parent !== undefined || mark.kind !== 'none') && <View testID="identity-tile" style={[styles.tile, parent !== undefined && styles.agentTile]}>
        {parent !== undefined ? <Mascot mascot={agentMascot} size={Math.round(TILE * 0.46)} animated={working} /> : <>
          <View testID="mascot-tint" pointerEvents="none" style={[StyleSheet.absoluteFill, styles.tint, { backgroundColor: color }]} />
          <ProjectMark project={project} size={Math.round(TILE * 0.46)} animated={working} />
        </>}
        {needs && <View accessibilityLabel="Needs you" style={[styles.badge, { borderColor: theme.bg }]} />}
      </View>}
      <View style={styles.titles}>
        <Text accessibilityRole="header" numberOfLines={1} style={styles.title}>{title}</Text>
        {parent !== undefined ? <View style={styles.subtitle}>
          {showSync && <SyncSpinner size={font.meta} color={theme.textTertiary} testID="chat-sync-spinner" />}
          <Icon name="parent" size={font.meta} color={theme.textTertiary} />
          <Text numberOfLines={1} style={styles.subtitleText}>{parent}</Text>
        </View> : <View style={styles.subtitle}>
          {showSync && <SyncSpinner size={font.meta} color={theme.textTertiary} testID="chat-sync-spinner" />}
          <Text numberOfLines={1} style={styles.subtitleText}>{projectName}</Text>
          <Text style={styles.separator}>·</Text>
          <MachineIcon machineKey={machineKey} size={font.meta} color={theme.textTertiary} />
          <Text numberOfLines={1} style={styles.subtitleText}>{machineName}</Text>
        </View>}
      </View>
    </Pressable>
    <HeaderButton icon="more" label="Session actions" disabled={menuDisabled} onPress={onMenu} />
  </HeaderBand>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  identity: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 11 },
  pressed: { opacity: OPACITY.pressed },
  tile: { width: TILE, height: TILE, borderRadius: radius.md, alignItems: 'center', justifyContent: 'center' },
  tint: { borderRadius: radius.md, opacity: 0.16 },
  agentTile: { backgroundColor: theme.fillHover },
  badge: { position: 'absolute', right: -3, bottom: -3, width: 16, height: 16, borderRadius: radius.pill, borderWidth: 3, backgroundColor: theme.needs },
  titles: { flex: 1, minWidth: 0, gap: 2 },
  title: { color: theme.text, fontSize: font.chatTitle, fontWeight: '600', letterSpacing: -0.1 },
  subtitle: { flexDirection: 'row', alignItems: 'center', gap: 5, minWidth: 0 },
  subtitleText: { color: theme.textTertiary, fontSize: font.meta, flexShrink: 1 },
  separator: { color: theme.textFaint, fontSize: font.meta },
});
