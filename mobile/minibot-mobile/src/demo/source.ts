import {
  createMockMinibot,
  SCENARIOS,
  timerScheduler,
  type Scenario,
  type Scheduler,
} from "@minicode/minibot/demo";
export function parseScenario(value: string | undefined): Scenario | undefined {
  if (value === undefined) return undefined;
  if (SCENARIOS.includes(value as Scenario)) return value as Scenario;
  throw new Error(
    'minibot scenario: unknown "' +
      value +
      '", expected one of ' +
      SCENARIOS.join(", "),
  );
}
let visible = false;
const waiting = new Set<() => void>();
const scheduler: Scheduler = {
  after(ms, run) {
    let cancelTimer: (() => void) | undefined;
    const begin = () => {
      cancelTimer = timerScheduler.after(ms, run);
    };
    if (visible) begin();
    else waiting.add(begin);
    return () => {
      waiting.delete(begin);
      cancelTimer?.();
    };
  },
};
export function startAppSource() {
  if (visible) return;
  visible = true;
  for (const begin of waiting) begin();
  waiting.clear();
}
export const appSource = createMockMinibot({
  scenario: parseScenario(process.env.EXPO_PUBLIC_MINIBOT_SCENARIO),
  scheduler,
});
