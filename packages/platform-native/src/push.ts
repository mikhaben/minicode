import * as ExpoNotifications from 'expo-notifications';
import { anyAlert, pushTokenFailure, type AlertKey, type AlertToggles } from '@minicode/core';
import { reconcilePush, type MachineAccess, type PushFailure, type PushTarget, type PushWant } from '@minicode/client';
import type { HostDataSource } from '@minicode/host';

export type PushSessionTarget = { environmentId: string; sessionId: string };
export type PushTapTarget = PushSessionTarget | { environmentId: string; automationId: string };
export type PushPermission = 'granted' | 'denied' | 'undetermined';
export type NotificationsModule = Pick<typeof ExpoNotifications,
  'getPermissionsAsync' | 'requestPermissionsAsync' | 'getExpoPushTokenAsync' | 'addPushTokenListener' | 'setNotificationChannelAsync' | 'setNotificationHandler' |
  'addNotificationResponseReceivedListener' | 'getLastNotificationResponse' | 'clearLastNotificationResponse' | 'registerTaskAsync'> & { DEFAULT_ACTION_IDENTIFIER: string };
type TapResponse = Pick<ExpoNotifications.NotificationResponse, 'actionIdentifier' | 'notification'>;

/** Expo's own request has no deadline, and a dead network would leave the switch spinning: 15 s, as the daemon's request to Expo gets. */
const PUSH_TOKEN_MS = 15_000;
/** Expo sends to this channel when an alert names none. */
const ANDROID_CHANNEL = 'default';

/** Tap data isn't authenticated (no Expo access token), so it's read as untrusted input. */
function tapTarget(data: unknown): PushTapTarget | undefined {
  if (!data || typeof data !== 'object') return undefined;
  const { environmentId, sessionId, automationId } = data as Record<string, unknown>;
  if (typeof environmentId !== 'string' || !environmentId) return undefined;
  if (typeof sessionId === 'string' && sessionId) return { environmentId, sessionId };
  return typeof automationId === 'string' && automationId ? { environmentId, automationId } : undefined;
}

function withinDeadline<T>(work: Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`no answer in ${PUSH_TOKEN_MS / 1000} s`)), PUSH_TOKEN_MS);
    work.then(value => { clearTimeout(timer); resolve(value); }, error => { clearTimeout(timer); reject(error); });
  });
}

/**
 * Has iOS run the expo-task-manager task `name` for each background push, while the app is closed
 * too, unless the user swiped it away (expo-notifications `registerTaskAsync`).
 */
export function registerBackgroundPushTask(name: string, notifications: Pick<NotificationsModule, 'registerTaskAsync'> = ExpoNotifications): Promise<unknown> {
  return notifications.registerTaskAsync(name);
}

/** The only code that talks to expo-notifications: permission, this phone's token, the foreground handler and taps. */
export function createPush({ onTap, isVisible, notifications = ExpoNotifications }: {
  onTap(target: PushTapTarget): void; isVisible(target: PushSessionTarget): boolean; notifications?: NotificationsModule;
}) {
  const tokenListeners = new Set<(token: string) => void>();
  let active = false, disposed = false, lastTap: string | undefined;
  async function fetchToken(devicePushToken?: ExpoNotifications.DevicePushToken): Promise<string> {
    return (await withinDeadline(notifications.getExpoPushTokenAsync(devicePushToken ? { devicePushToken } : undefined))).data;
  }
  notifications.setNotificationHandler({
    handleNotification: async notification => {
      const target = tapTarget(notification.request.content.data), shown = !target || !('sessionId' in target) || !isVisible(target);
      return { shouldShowBanner: shown, shouldShowList: shown, shouldPlaySound: shown, shouldSetBadge: false };
    },
  });
  function handleTap(response: TapResponse) {
    if (response.actionIdentifier !== notifications.DEFAULT_ACTION_IDENTIFIER) return;
    const { identifier, content } = response.notification.request;
    if (identifier === lastTap) return;
    lastTap = identifier;
    // The native side keeps the last response for the next launch; this one is handled.
    notifications.clearLastNotificationResponse();
    const target = tapTarget(content.data);
    if (target) onTap(target);
  }
  const taps = notifications.addNotificationResponseReceivedListener(handleTap);
  const rotation = notifications.addPushTokenListener(device => {
    if (!active) return;
    void fetchToken(device).then(token => { if (active && !disposed) for (const listener of [...tokenListeners]) listener(token); }, () => {});
  });
  const launchTap = notifications.getLastNotificationResponse();
  if (launchTap) handleTap(launchTap);
  return {
    async permission(): Promise<PushPermission> {
      const { granted, canAskAgain } = await notifications.getPermissionsAsync();
      return granted ? 'granted' : canAskAgain ? 'undetermined' : 'denied';
    },
    /** Asks the OS when it hasn't been asked, which it does at most once, then gets the token. It resolves why not, never rejects. */
    async enable(): Promise<{ token: string } | { failure: string }> {
      try {
        await notifications.setNotificationChannelAsync(ANDROID_CHANNEL, { name: 'Alerts', importance: ExpoNotifications.AndroidImportance.HIGH });
        let permission = await notifications.getPermissionsAsync();
        if (!permission.granted && permission.canAskAgain) permission = await notifications.requestPermissionsAsync();
        if (!permission.granted) return { failure: 'Blocked in Settings' };
        const token = await fetchToken();
        active = !disposed;
        return { token };
      } catch (error) {
        const missingProject = error instanceof Error && 'code' in error && error.code === 'ERR_NOTIFICATIONS_NO_EXPERIENCE_ID';
        return { failure: pushTokenFailure(missingProject ? 'this build has no project ID' : error instanceof Error ? error.message : String(error)) };
      }
    },
    /** Stops following token changes; the OS keeps the app's push registration, which a later `enable` reuses. */
    disable() { active = false; },
    subscribeToken(fn: (token: string) => void) { tokenListeners.add(fn); return () => { tokenListeners.delete(fn); }; },
    dispose() {
      disposed = true; active = false; tokenListeners.clear();
      taps.remove(); rotation.remove();
      notifications.setNotificationHandler(null);
    },
  };
}
export type Push = ReturnType<typeof createPush>;

/** Keeps a tap that arrives before the app can route it, and hands it over once, when the app can. A newer tap replaces it. */
export function holdTap() {
  let route: ((target: PushTapTarget) => void) | undefined, held: PushTapTarget | undefined;
  return {
    deliver(target: PushTapTarget) { if (route) route(target); else held = target; },
    ready(handler: (target: PushTapTarget) => void) {
      route = handler;
      const waiting = held; held = undefined;
      if (waiting) handler(waiting);
      return () => { if (route === handler) route = undefined; };
    },
  };
}

/** `permission`: undefined until the OS has answered. `refused`: the machines that turned this phone away, and why. */
export type PhoneAlertsState = { alerts: AlertToggles; permission: PushPermission | undefined; failure?: string; busy: boolean; refused: readonly PushFailure[] };

/**
 * A phone's Notifications page: three facts (the saved toggles, the OS permission, the token) decide what every paired machine
 * should hold, and reconciling on each open, foreground, token and toggle change covers offline machines, rapid toggling,
 * reinstall, a permission revoked in Settings and token rotation without code of their own. Nothing asks the OS until `manage`.
 */
export function createPhoneAlerts({ push, host, machines, listTargets, appState, toggles }: {
  push: Pick<Push, 'permission' | 'enable' | 'disable' | 'subscribeToken'>; host: Pick<HostDataSource, 'call'>; machines: MachineAccess; listTargets(): readonly PushTarget[];
  appState: { addEventListener(event: 'change', listener: (state: string) => void): { remove(): void } };
  toggles: { read(): AlertToggles; write(next: AlertToggles): void };
}) {
  let token: string | undefined, permission: PushPermission | undefined, failure: string | undefined, busy = false, disposed = false;
  const listeners = new Set<() => void>();
  // Until the permission is read, and while an allowed phone has no token back, machines keep what they hold.
  const want = (): PushWant | null | undefined => {
    const alerts = toggles.read();
    if (!anyAlert(alerts)) return null;
    if (permission === undefined) return undefined;
    if (permission !== 'granted') return null;
    return token === undefined ? undefined : { token, alerts };
  };
  const reconciler = reconcilePush(host, machines, listTargets, want);
  let state: PhoneAlertsState = { alerts: toggles.read(), permission, busy: false, refused: [] };
  function publish() {
    if (disposed) return;
    state = { alerts: toggles.read(), permission, busy, refused: reconciler.failures(), ...failure ? { failure } : {} };
    for (const listener of [...listeners]) listener();
  }
  const stopFailures = reconciler.subscribe(publish);
  /** Re-reads the OS and, when it allows alerts and one is wanted, fetches a token it doesn't have; then every machine hears the result. */
  async function refresh() {
    if (disposed) return;
    const read = await push.permission().catch((): PushPermission | undefined => undefined);
    if (disposed) return;
    if (read !== undefined) permission = read;
    if (anyAlert(toggles.read()) && permission === 'granted' && token === undefined) {
      const result = await push.enable();
      if (disposed) return;
      if ('token' in result) { token = result.token; failure = undefined; } else failure = result.failure;
    }
    publish();
    reconciler.sync();
  }
  const stopToken = push.subscribeToken(next => { token = next; failure = undefined; publish(); reconciler.sync(); });
  const foreground = appState.addEventListener('change', next => { if (next === 'active') void refresh(); });
  void refresh();
  return {
    getSnapshot: () => state,
    subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
    /** One toggle; a toggle on while the OS allows alerts fetches the token a phone with all off doesn't hold. */
    async setToggle(key: AlertKey, on: boolean) {
      if (disposed) return;
      failure = undefined;
      try { toggles.write({ ...toggles.read(), [key]: on }); }
      catch (error) { failure = `Not saved: ${error instanceof Error ? error.message : String(error)}`; }
      if (!anyAlert(toggles.read())) { push.disable(); token = undefined; }
      publish();
      if (anyAlert(toggles.read()) && token === undefined && permission === 'granted') await refresh();
      else reconciler.sync();
    },
    /** The card's button: asks the OS if it can still ask, and says `open-settings` when only Settings can change the answer. */
    async manage(): Promise<'done' | 'open-settings'> {
      if (busy || disposed) return 'done';
      if (permission === 'denied') return 'open-settings';
      busy = true; failure = undefined; publish();
      try {
        const result = await push.enable();
        if (disposed) return 'done';
        permission = await push.permission();
        if ('token' in result) token = result.token;
        else if (permission !== 'denied') failure = result.failure;
      } catch (error) {
        failure = error instanceof Error ? error.message : String(error);
      } finally {
        busy = false;
        publish();
        if (!disposed) reconciler.sync();
      }
      return 'done';
    },
    /** The machine list changed. */
    sync() { reconciler.sync(); },
    dispose() {
      disposed = true;
      foreground.remove(); stopToken(); stopFailures(); reconciler.dispose(); listeners.clear();
    },
  };
}
export type PhoneAlerts = ReturnType<typeof createPhoneAlerts>;
