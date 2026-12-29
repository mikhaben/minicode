import type { SettingChange, SettingKey, Settings, SettingsState } from "@minicode/protocol";
import { checkLimit, limitError, serverError } from "../../errors";
import * as demo from "../fixtures/demo/settings";
import * as empty from "../fixtures/empty/settings";
import * as stress from "../fixtures/stress/settings";
import * as remote from "../fixtures/demo/remote";
import type { MockContext, MockDomain } from "../state";
import { publishJobsActive } from "./jobs";

declare module "../state" {
  interface MockSlices { settings: SettingsState }
}

const fixtures = { demo, empty, stress, agents: demo };
function read(state: SettingsState, key: SettingKey): SettingChange {
  if (!Object.prototype.hasOwnProperty.call(state.settings, key))
    throw serverError("bad_request", `settings key at /key: unknown setting ${key}`);
  return structuredClone({ key, value: state.settings[key] }) as SettingChange;
}

/**
 * One harness's model settings are bounded as a session command's are (backend
 * `settings/validate.rs`): at most 20 entries, each key a letter and at most 63
 * letters or digits, each value at most 128 characters without NUL.
 */
const MODEL_SETTINGS = 20;
const MODEL_SETTING_CHARS = 128;
const MODEL_SETTING_KEY = /^[A-Za-z][A-Za-z0-9]{0,63}$/;

function checkModelSettings(key: SettingKey, path: string, byHarness: Record<string, Record<string, string>> | undefined) {
  for (const [harness, settings] of Object.entries(byHarness ?? {})) {
    const at = `setting ${key} at ${path}.${harness}:`;
    const entries = Object.entries(settings);
    if (entries.length > MODEL_SETTINGS)
      throw limitError("model_settings", MODEL_SETTINGS, entries.length, `${at} too many or too long model settings.`);
    for (const [name, value] of entries) {
      if (!MODEL_SETTING_KEY.test(name))
        throw serverError("bad_request", `${at} model setting "${name}" is not a letter followed by at most 63 letters or digits`);
      if (value.includes("\0")) throw serverError("bad_request", `${at} model setting ${name} holds a NUL character`);
      const chars = [...value].length;
      if (chars > MODEL_SETTING_CHARS)
        throw limitError("model_setting_chars", MODEL_SETTING_CHARS, chars, `${at} too many or too long model settings.`);
    }
  }
}

/** BE settings/validate.rs: policy, ten years is beyond any useful age. */
const AUTO_ARCHIVE_DAYS = 3650;
/** BE settings/validate.rs `FALLBACK_MODELS`, model-fallback plan D401: one per harness and one more. */
const FALLBACK_MODELS = 5;

/** The model settings maps, access and auto-archive days a change carries, checked before it is saved. */
function checkChange(change: SettingChange) {
  if ((change.key === "worktrees.branchNamingMode" || change.key === "worktrees.keepLocalChanges") && change.value === "unknown")
    throw serverError("bad_request", `setting ${change.key}: unknown policy`);
  if ((change.key === "worktrees.inactiveDays" || change.key === "worktrees.settledDays") && change.value !== null) {
    if (change.key === "worktrees.inactiveDays" && change.value === 0)
      throw serverError("bad_request", "Inactive cleanup needs at least 1 day");
    checkLimit("worktree_retention_days", 3650, change.value);
  }
  if (change.key === "worktrees.branchInstructions")
    checkLimit("worktree_branch_instruction_chars", 8000, [...change.value].length);
  if (change.key === "worktrees.branchPrefix") {
    const prefix = change.value.replace(/\/$/, "");
    if (change.value !== "" && (!prefix || /^[-@]/.test(prefix) || /[\s~^:?*\[\\\0]/.test(prefix) || prefix.includes("..") || prefix.includes("@{") || prefix.split("/").some(part => !part || part.startsWith(".") || part.endsWith(".") || part.endsWith(".lock"))))
      throw serverError("bad_request", "Enter a valid Git branch namespace");
  }
  if (change.key === "models.defaults") checkModelSettings(change.key, "value.defaultModelSettings", change.value.defaultModelSettings);
  if (change.key === "models.lastUsed") checkModelSettings(change.key, "value.settingsByHarness", change.value.settingsByHarness);
  if ((change.key === "models.defaults" || change.key === "models.lastUsed") && change.value.runtimeMode === "unknown")
    throw serverError("bad_request", `setting ${change.key} at value.runtimeMode: expected supervised, auto-accept-edits, auto or full-access`);
  if ((change.key === "sessions.autoArchiveDays.minicode" || change.key === "sessions.autoArchiveDays.minibot") && change.value !== null) {
    if (change.value === 0) throw serverError("bad_request", `setting ${change.key}: expected 1 or more, or null for off`);
    checkLimit("auto_archive_days", AUTO_ARCHIVE_DAYS, change.value);
  }
  if (change.key === "models.fallbacks") {
    if (change.value.length > FALLBACK_MODELS)
      throw limitError("models_fallbacks", FALLBACK_MODELS, change.value.length, `setting ${change.key}: too many fallback models.`);
    change.value.forEach((entry, index) => {
      if (!entry.model) throw serverError("bad_request", `setting ${change.key} at value[${index}].model: expected a model`);
      checkModelSettings(change.key, `value[${index}]`, { modelSettings: entry.modelSettings ?? {} });
    });
  }
}

export function writeSetting(ctx: MockContext, key: SettingKey, value: Settings[SettingKey]) {
  const state = ctx.slice("settings");
  Object.assign(state.settings, { [key]: structuredClone(value) });
  state.revision++;
  state.invalid = state.invalid?.filter((item) => item.key !== key);
  ctx.publish("settings", () => true, { kind: "event", data: structuredClone(state), cursor: String(state.revision) });
  if (key === "jobs.slots" || key === "jobs.acceptRemote" || key === "jobs.battery") {
    publishJobsActive(ctx);
  }
  return { saved: read(state, key), revision: state.revision };
}

export const settingsDomain = {
  // The remote machine stores its own values; the empty scenario starts blank everywhere.
  createSlice: (scenario, _workspace, world) => ({
    settings: structuredClone(world?.remote && scenario !== "empty" ? remote.settings : fixtures[scenario].settings),
  }),
  methods: {
    "settings.get": (ctx, params) => ({ values: params.keys.map((key) => read(ctx.slice("settings"), key)) }),
    "settings.set": (ctx, params) => {
      if (params.key === "providers.dataFolders")
        ctx.fail("bad_request", "use_set_data_folder", "Change a data folder with providers.setDataFolder");
      if (params.key === "accounts.autoRotate" || params.key === "accounts.rotationExcluded")
        ctx.fail("bad_request", "use_rotation_set", "Change account rotation with accounts.rotation.set");
      if (params.key === "plugins.settings")
        ctx.fail("bad_request", "use_plugins_settings_set", "plugins.settings is changed with plugins.settings.set");
      read(ctx.slice("settings"), params.key);
      checkChange(params as SettingChange);
      return writeSetting(ctx, params.key, params.value);
    },
  },
  topics: {
    settings: (ctx, _params, sink) => {
      const state = ctx.slice("settings");
      sink.snapshot(structuredClone(state), String(state.revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
