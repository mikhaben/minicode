import { AccessibilityInfo, AppState } from 'react-native';


// The app's only timers for motion (D50, PC-9). Continuous motion runs on the UI-thread clock in
// MotionProvider; text that changes over time reads the 1 Hz clock here. Both run only while the
// app is active, and continuous motion also stops under Reduce Motion.

type ClockState = { appActive: boolean; reduceMotion: boolean };
let clock: ClockState = { appActive: AppState.currentState === 'active', reduceMotion: false };
const stateListeners = new Set<() => void>();
function setClock(patch: Partial<ClockState>) {
  const next = { ...clock, ...patch };
  if (next.appActive === clock.appActive && next.reduceMotion === clock.reduceMotion) return;
  const resumed = next.appActive && !clock.appActive;
  clock = next;
  for (const listener of stateListeners) listener();
  syncSeconds();
  if (resumed) tick();
}
export function clockState(): ClockState { return clock; }
export function subscribeClock(listener: () => void): () => void {
  stateListeners.add(listener);
  return () => { stateListeners.delete(listener); };
}

/** Follows AppState and Reduce Motion; MotionProvider binds it once for the app's lifetime. */
export function bindClock(): () => void {
  setClock({ appActive: AppState.currentState === 'active' });
  const appState = AppState.addEventListener('change', value => setClock({ appActive: value === 'active' }));
  const reduce = AccessibilityInfo.addEventListener('reduceMotionChanged', value => setClock({ reduceMotion: value }));
  let bound = true;
  void AccessibilityInfo.isReduceMotionEnabled().then(value => { if (bound) setClock({ reduceMotion: value }); }, () => {});
  return () => { bound = false; appState.remove(); reduce.remove(); };
}

const SECOND = 1000;
const secondListeners = new Set<(now: number) => void>();
let timer: ReturnType<typeof setInterval> | undefined;
function tick() { const now = Date.now(); for (const listener of secondListeners) listener(now); }
function syncSeconds() {
  const wanted = clock.appActive && secondListeners.size > 0;
  if (wanted && timer === undefined) timer = setInterval(tick, SECOND);
  if (!wanted && timer !== undefined) { clearInterval(timer); timer = undefined; }
}
/** One shared 1 Hz tick while the app is active; returning to active ticks at once. */
export function subscribeSeconds(listener: (now: number) => void): () => void {
  secondListeners.add(listener);
  syncSeconds();
  return () => { secondListeners.delete(listener); syncSeconds(); };
}
