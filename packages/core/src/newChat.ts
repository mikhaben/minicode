import type { LastUsedModel, ModelDefaults } from "@minicode/protocol";
import type { AccessMode, HarnessId } from "./labels";

/** `models.lastUsed` of a machine. */
export type ModelsLastUsed = LastUsedModel;

/** A catalog setting's default and offered values, without platform controls. */
export type NewChatModelSetting = {
  readonly id: string;
  readonly value: string;
  readonly options: readonly { readonly value: string }[];
};

function offeredSettingValue(setting: NewChatModelSetting, value: string | undefined): value is string {
  return value != null && setting.options.some((option) => option.value === value);
}

/** Keep only supplied settings, using an offered value or the catalog default for each. */
export function projectModelSettings(
  settings: readonly NewChatModelSetting[],
  values: Readonly<Record<string, string>> = {},
): Record<string, string> {
  return Object.fromEntries(settings.map((setting) => [
    setting.id,
    offeredSettingValue(setting, values[setting.id]) ? values[setting.id] : setting.value,
  ]));
}

export type NewChatChoice = {
  harness: HarnessId;
  model: string;
  modelSettings: Record<string, string>;
};

/** The order a fallback walks, wrapping: the iOS mock's order. */
export const HARNESS_ORDER: readonly HarnessId[] = ["claude", "codex", "opencode", "pi", "antigravity"];

/**
 * Whether new chats reuse the last used harness, model, settings and access (D251): the machine's
 * `models.defaults` names none of them.
 */
export function reusesLastUsed(defaults: ModelDefaults): boolean {
  return !defaults.defaultHarness && !defaults.runtimeMode
    && Object.keys(defaults.defaultModels ?? {}).length === 0
    && Object.keys(defaults.defaultModelSettings ?? {}).length === 0;
}

/** `models.defaults` that make new chats reuse the last used choices (D251). */
export function reuseLastUsedDefaults(): ModelDefaults {
  return { defaultModels: {}, defaultModelSettings: {} };
}

export function fixedLastUsedDefaults(last: LastUsedModel): ModelDefaults {
  const runtimeMode = newChatAccess({}, last);
  if (!last.harness || !last.model) return { ...reuseLastUsedDefaults(), runtimeMode };
  return fixedNewChatDefaults({ harness: last.harness as HarnessId, model: last.model, modelSettings: last.settingsByHarness?.[last.harness] ?? {} }, runtimeMode);
}

/** `models.defaults` that start every new chat with `choice` and `runtimeMode` (D251). */
export function fixedNewChatDefaults(
  choice: Pick<NewChatChoice, "harness" | "model" | "modelSettings">,
  runtimeMode: AccessMode,
): ModelDefaults {
  return {
    defaultHarness: choice.harness,
    defaultModels: { [choice.harness]: choice.model },
    defaultModelSettings: { [choice.harness]: { ...choice.modelSettings } },
    runtimeMode,
  };
}

/** The access a new chat starts with: the machine's default, else the last picked, else Supervised. */
export function newChatAccess(defaults: ModelDefaults, lastUsed: ModelsLastUsed): AccessMode {
  const known = (mode: ModelDefaults["runtimeMode"]): mode is AccessMode => mode != null && mode !== "unknown";
  return [defaults.runtimeMode, lastUsed.runtimeMode].find(known) ?? "supervised";
}
