import { createNavigationContainerRef, StackActions } from '@react-navigation/native';
import type { LiveMinibotSource, SessionRef } from '@minicode/minibot';
import { RECONNECT_GRACE_MS, type PushTapTarget } from '@minicode/platform-native';
import type { LiveRoutes } from './runtime';

/** Lets a tapped alert navigate, from outside any screen. */
export const liveNavigation = createNavigationContainerRef<LiveRoutes>();

type HomeLease = ReturnType<LiveMinibotSource['home']>;
function homeSessionIn(state: ReturnType<HomeLease['getSnapshot']>): string | undefined {
  const value = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
  return value && 'home' in value ? value.home?.sessionId : undefined;
}
/**
 * The machine's home session once it has said. A machine still connecting gets as long as a connect may show a spinner;
 * an offline one then answers nothing, and the tap opens the session's own offline state.
 */
function readHomeSession(source: LiveMinibotSource, environmentId: string): Promise<string | undefined> {
  return new Promise(resolve => {
    const lease = source.home(environmentId);
    let stop = () => {};
    const timer = setTimeout(() => finish(undefined), RECONNECT_GRACE_MS);
    function finish(session: string | undefined) { clearTimeout(timer); stop(); lease.release(); resolve(session); }
    if (lease.getSnapshot().kind !== 'loading') { finish(homeSessionIn(lease.getSnapshot())); return; }
    stop = lease.subscribe(() => { const state = lease.getSnapshot(); if (state.kind !== 'loading') finish(homeSessionIn(state)); });
  });
}
function chosenHome(source: LiveMinibotSource, environmentId: string): string | undefined {
  const lease = source.home(environmentId), session = homeSessionIn(lease.getSnapshot());
  lease.release();
  return session;
}

/** Whether the alert's session is the screen on top now: its conversation, or Home on the machine whose home it is. */
export function sessionOnScreen(source: LiveMinibotSource, target: SessionRef): boolean {
  if (!liveNavigation.isReady()) return false;
  const route = liveNavigation.getCurrentRoute();
  if (route?.name === 'Conversation') {
    const shown = route.params as LiveRoutes['Conversation'];
    return shown.environmentId === target.environmentId && shown.sessionId === target.sessionId;
  }
  if (route?.name !== 'Home') return false;
  const chosen = source.machine.getSnapshot();
  return (chosen.kind === 'live' || chosen.kind === 'stale') && chosen.value === target.environmentId && chosenHome(source, target.environmentId) === target.sessionId;
}

/**
 * Opens a tapped alert: a machine's home session is Home on that machine, any other its conversation. The tap's data isn't
 * authenticated, so a machine this phone isn't paired with does nothing.
 */
export function createTapRouter({ source, paired }: { source: LiveMinibotSource; paired(environmentId: string): boolean }) {
  let latest = 0;
  return async (target: PushTapTarget) => {
    if (!paired(target.environmentId)) return;
    if ('automationId' in target) {
      ++latest;
      if (liveNavigation.isReady()) liveNavigation.dispatch(StackActions.push('SettingsPage', { page: 'routine', id: target.automationId }));
      return;
    }
    const tap = ++latest, home = await readHomeSession(source, target.environmentId);
    if (tap !== latest || !liveNavigation.isReady()) return;
    if (home === target.sessionId) {
      await source.chooseMachine(target.environmentId).catch(() => undefined);
      if (tap === latest && liveNavigation.isReady() && liveNavigation.canGoBack()) liveNavigation.dispatch(StackActions.popToTop());
    } else if (!sessionOnScreen(source, target)) {
      source.holdOpen('side', { environmentId: target.environmentId, sessionId: target.sessionId });
      liveNavigation.dispatch(StackActions.push('Conversation', target));
    }
  };
}
