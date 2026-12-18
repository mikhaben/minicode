import type { NotificationsModule } from './push';

type Listener<T> = (value: T) => void;
const response = (identifier: string, data: unknown, actionIdentifier = 'expo.modules.notifications.actions.DEFAULT') =>
  ({ actionIdentifier, notification: { date: 0, request: { identifier, content: { data }, trigger: null } } }) as unknown as ReturnType<NotificationsModule['getLastNotificationResponse']>;

/** expo-notifications without a device: permission, token and taps are what a test sets. `prompts` counts the OS prompts iOS would show. */
export function createFakeNotifications() {
  const taps = new Set<Listener<NonNullable<ReturnType<NotificationsModule['getLastNotificationResponse']>>>>(), tokens = new Set<Listener<{ type: 'ios'; data: string }>>();
  let handler: Parameters<NotificationsModule['setNotificationHandler']>[0] = null;
  const fake = {
    permission: 'undetermined' as 'granted' | 'denied' | 'undetermined',
    /** What the OS answers at the prompt. */
    answer: 'granted' as 'granted' | 'denied',
    token: 'ExponentPushToken[fake]' as string | Error,
    prompts: 0,
    lastResponse: null as ReturnType<NotificationsModule['getLastNotificationResponse']>,
    channels: [] as string[],
    /** The background push tasks registered. */
    tasks: [] as string[],
    module: undefined as unknown as NotificationsModule,
    tap(identifier: string, data: unknown, actionIdentifier?: string) { const value = response(identifier, data, actionIdentifier)!; for (const listener of [...taps]) listener(value); },
    launchedByTap(identifier: string, data: unknown) { fake.lastResponse = response(identifier, data); },
    rotate(next: string) { fake.token = next; for (const listener of [...tokens]) listener({ type: 'ios', data: next }); },
    present: (data: unknown) => handler!.handleNotification({ request: { identifier: 'presented', content: { data } } } as never),
    reset() { fake.permission = 'undetermined'; fake.answer = 'granted'; fake.token = 'ExponentPushToken[fake]'; fake.prompts = 0; fake.lastResponse = null; fake.channels = []; fake.tasks = []; handler = null; taps.clear(); tokens.clear(); },
  };
  const permissions = () => ({ status: fake.permission, granted: fake.permission === 'granted', canAskAgain: fake.permission === 'undetermined', expires: 'never' }) as never;
  fake.module = {
    DEFAULT_ACTION_IDENTIFIER: 'expo.modules.notifications.actions.DEFAULT',
    getPermissionsAsync: async () => permissions(),
    requestPermissionsAsync: async () => { fake.prompts++; fake.permission = fake.answer; return permissions(); },
    getExpoPushTokenAsync: async () => { if (fake.token instanceof Error) throw fake.token; return { type: 'expo', data: fake.token }; },
    addPushTokenListener: listener => { tokens.add(listener as never); return { remove() { tokens.delete(listener as never); } }; },
    setNotificationChannelAsync: async channel => { fake.channels.push(channel); return null; },
    setNotificationHandler: next => { handler = next; },
    addNotificationResponseReceivedListener: listener => { taps.add(listener); return { remove() { taps.delete(listener); } }; },
    getLastNotificationResponse: () => fake.lastResponse,
    clearLastNotificationResponse: () => { fake.lastResponse = null; },
    registerTaskAsync: async name => { fake.tasks.push(name); return null; },
  } as NotificationsModule;
  return fake;
}
export type FakeNotifications = ReturnType<typeof createFakeNotifications>;
