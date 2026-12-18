import * as BackgroundTask from 'expo-background-task';
import * as TaskManager from 'expo-task-manager';
import { registerBackgroundPushTask } from '@minicode/platform-native';
import { setMachines, startHostRuntime, wakeInBackground } from '../app/hostRuntime';
import { machineUnpaired, peekMachineCredentials } from '../data/machineList';
import { loadPrefsSync } from '../data/prefs';
import { startWidgetSnapshots, widgetWriter, type WidgetWriter } from './writer';

/**
 * How long a background refresh waits for its machines. Apple gives an app a background push wakes
 * 30 s ("Pushing background updates to your app"); the other 5 s are for the write, the widget
 * reload and suspending the connections.
 */
export const BACKGROUND_REFRESH_MS = 25_000;
/** Runs for each refresh nudge a machine sends after its sessions change. */
export const WIDGET_PUSH_TASK = 'minicode-widget-push';
/** Runs when iOS grants the app background time. */
export const WIDGET_REFRESH_TASK = 'minicode-widget-refresh';
/** The interval asked of iOS, in minutes: Expo's minimum; iOS runs it later, when it chooses. */
const REFRESH_MINUTES = 15;

/** `written`: every machine answered in time; `partial`: the deadline came first; `idle`: no writer could start. */
export type RefreshResult = 'written' | 'partial' | 'idle';

type Wake = () => { woke: boolean; release(): void };

/**
 * One refresh of the widgets from a background run: starts or finds the writer, wakes the
 * connections, waits until every paired machine answered on a new connection or is unreachable,
 * writes the snapshot and releases the connections, all within `deadlineMs` of the call. A refresh
 * asked for while one runs shares it, unless that one outlived its deadline, which happens when
 * iOS froze the app mid-run: it ends then, released, and a new one wakes the connections.
 */
export function createWidgetRefresh({ writer, wake, deadlineMs = BACKGROUND_REFRESH_MS }: {
  writer(): Promise<WidgetWriter | undefined>; wake: Wake; deadlineMs?: number;
}): () => Promise<RefreshResult> {
  type Run = { promise: Promise<RefreshResult>; endsAt: number; end(): void };
  let running: Run | undefined;
  function start(): Run {
    const endsAt = Date.now() + deadlineMs;
    let end = () => {};
    const promise = new Promise<RefreshResult>(resolve => {
      let done = false, stop = () => {}, release = () => {}, current: WidgetWriter | undefined;
      const finish = (result: RefreshResult) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        stop();
        current?.write();
        release();
        resolve(current ? result : 'idle');
      };
      end = () => finish('partial');
      const timer = setTimeout(end, deadlineMs);
      writer().then(found => {
        if (done) return;
        if (!found) return finish('idle');
        current = found;
        const before = found.connections();
        const woken = wake();
        release = woken.release;
        const stale = woken.woke ? before : new Map<string, object>();
        const check = () => { if (found.settled(stale)) finish('written'); };
        stop = found.subscribe(check);
        check();
      }, () => finish('idle'));
    });
    const run: Run = { promise, endsAt, end: () => end() };
    void promise.finally(() => { if (running === run) running = undefined; });
    return run;
  }
  return () => {
    if (running && Date.now() < running.endsAt) return running.promise;
    running?.end();
    running = start();
    return running.promise;
  };
}

let headless: Promise<WidgetWriter | undefined> | undefined;
/**
 * The writer, started here when iOS launched the app in the background without its root: the
 * preferences, the connections and the writer run until the process ends, and a root that mounts
 * later shares them. With a token the Keychain won't give up, as while the phone is locked, it
 * starts nothing: the widgets would show that machine offline. The next run tries again.
 */
function backgroundWriter(): Promise<WidgetWriter | undefined> {
  const running = widgetWriter();
  if (running) return Promise.resolve(running);
  headless ??= (async () => {
    loadPrefsSync();
    const { credentials, complete } = await peekMachineCredentials();
    if (!complete) return undefined;
    startHostRuntime({ onUnpaired: (environmentId, live, deviceToken) => { machineUnpaired(environmentId, live, deviceToken).catch(() => {}); } });
    setMachines(credentials);
    startWidgetSnapshots();
    return widgetWriter();
  })().finally(() => { headless = undefined; });
  return headless;
}

const refresh = createWidgetRefresh({ writer: backgroundWriter, wake: wakeInBackground });

async function refreshLogged(source: string): Promise<RefreshResult> {
  const result = await refresh();
  console.warn(`widget refresh (${source}): ${result}`);
  return result;
}

/** Defines both tasks; iOS may launch the app for one before anything renders, so this runs at module scope. */
export function defineWidgetTasks() {
  TaskManager.defineTask(WIDGET_PUSH_TASK, () => refreshLogged('push'));
  TaskManager.defineTask(WIDGET_REFRESH_TASK, async () => {
    try {
      await refreshLogged('task');
      return BackgroundTask.BackgroundTaskResult.Success;
    } catch {
      return BackgroundTask.BackgroundTaskResult.Failed;
    }
  });
}

/** Asks iOS for both kinds of background run; a failure leaves the widgets updating while the app is open. */
export async function registerWidgetTasks(): Promise<void> {
  try {
    await registerBackgroundPushTask(WIDGET_PUSH_TASK);
    if (await BackgroundTask.getStatusAsync() === BackgroundTask.BackgroundTaskStatus.Available) {
      await BackgroundTask.registerTaskAsync(WIDGET_REFRESH_TASK, { minimumInterval: REFRESH_MINUTES });
    }
  } catch (error) {
    console.warn('Widget background refresh not registered', error);
  }
}
