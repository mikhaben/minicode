/** `agents` is the demo world plus an agent tree (D237): sessions other sessions started, and an Operator. */
export const SCENARIO_NAMES = ["demo", "empty", "stress", "agents"] as const;
export type ScenarioName = typeof SCENARIO_NAMES[number];
export function parseScenario(value: string | null): ScenarioName {
  const name = value ?? "demo";
  if (!(SCENARIO_NAMES as readonly string[]).includes(name)) throw new Error(`unknown scenario "${name}"; expected one of ${SCENARIO_NAMES.join(", ")}`);
  return name as ScenarioName;
}
