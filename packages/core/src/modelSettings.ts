const EFFORT_SETTING_IDS = new Set([
  "effort",
  "reasoning",
  "reasoningEffort",
  // Pi exposes its reasoning level as a `thinking` select.
  "thinking",
  // OpenCode exposes reasoning levels as `variant`.
  "variant",
]);

/** True for the select setting ids that control reasoning effort. */
export function isEffortSettingId(id: string): boolean {
  return EFFORT_SETTING_IDS.has(id);
}

export function effortLevelLabel(id: string, value: string, label = value): string {
  if (id !== "reasoningEffort" || label !== value || !/^[a-z]+$/.test(value)) return label;
  return value === "xhigh" ? "Extra High" : value.charAt(0).toUpperCase() + value.slice(1);
}

/** A model's settings as both apps' model menus show them: all but OpenCode's agent, which never shows. */
export function menuVisibleSettings<S extends { id: string }>(model: { harness: string; settings?: readonly S[] | null }): S[] {
  return (model.settings ?? []).filter(setting => !(model.harness === "opencode" && setting.id === "agent"));
}
