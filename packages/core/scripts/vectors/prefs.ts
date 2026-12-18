import type { SettingChange as DaemonSettingChange, SettingKey as DaemonSettingKey, SettingsState } from "@minicode/protocol";
import {
  normalizeChatBackgroundOpacity,
  normalizeProjectRailWidth,
  normalizeSidebarBlur,
  normalizeSidebarOpacity,
  parseChangesView,
  parseChatBackgroundPath,
  parseChatBackgroundScope,
  parseFlag,
  parseNewThreadBackgroundEffect,
  parseTranscriptLayout,
  storedFlag,
  storedNumber,
} from "../../src/appearancePrefs";
import { normalizeUiScale, storedUiScale, UI_SCALE_PERCENTS, zoomedUiScale } from "../../src/uiScale";
import {
  acceptSettingChange,
  appSettings,
  autoArchiveChoices,
  autoArchiveLabel,
  defaultBackendSettings,
  pendingSettingValues,
  snapshotSettingChanges,
  type SettingChange,
} from "../../src/settings";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;
const json = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

const NUMBERS: (number | null)[] = [null, -5, 0, 0.1, 0.15, 0.5, 0.849, 1, 1.4, 23.5, 24.5, 64, 99, 179.4, 200, 360.6, 400];
const NORMALIZERS = {
  sidebarOpacity: normalizeSidebarOpacity,
  sidebarBlur: normalizeSidebarBlur,
  projectRailWidth: normalizeProjectRailWidth,
  chatBackgroundOpacity: normalizeChatBackgroundOpacity,
} as const;
const STORED: (string | null)[] = [null, "", " ", "0", "1", "true", "false", "yes", "0.35", " 12 ", "1e2", "abc", "Infinity", "-Infinity", "NaN", "12px"];
const CHOICES: unknown[] = [null, "", "full", "chat", "wide", "FULL", "list", "tree", "empty", "all", "none", "dither", "ascii", "halftone", "scanlines", "gradient-blur", "haze", 3];
const PARSERS = {
  transcriptLayout: parseTranscriptLayout,
  changesView: parseChangesView,
  chatBackgroundScope: parseChatBackgroundScope,
  newThreadBackgroundEffect: parseNewThreadBackgroundEffect,
} as const;
const PATHS: (string | null)[] = [null, "", "   ", "/Users/me/art.png", "  /tmp/a b.jpg \n"];

const SCALES: unknown[] = [3, 2, 1.25, 1.04, 0.5, 0.2, -1, 0, null, true, "1.5", " 0.75 ", "", "abc", "Infinity", "2.06", 1.95];
const STORED_SCALES: (string | null)[] = [null, "", "1.4", "3", "abc", "0.05"];
const ZOOMS: { current: number; direction: 1 | -1 }[] = [
  { current: 1, direction: 1 }, { current: 1, direction: -1 }, { current: 2, direction: 1 }, { current: 0.5, direction: -1 }, { current: 1.3, direction: 1 }, { current: 0.7, direction: -1 },
];

const ARCHIVE_DAYS: (number | null | undefined)[] = [null, undefined, 1, 7, 14, 2, 30, 90];
const APP_DOCUMENTS: unknown[] = [
  null, [], "settings", {},
  { "notifications.enabled": true, "editor.formatOnSave": false, "editor.autosave": true },
  { "notifications.enabled": "yes", "editor.autosave": 1, "editor.formatOnSave": null, other: true },
];

type MergeStep =
  | { snapshot: SettingsState }
  | { accept: DaemonSettingChange; revision: number }
  | { edit: SettingChange };
const MERGES: { name: string; steps: MergeStep[]; read: DaemonSettingKey[] }[] = [
  { name: "a snapshot fills keys it lacks with their defaults", read: ["sessions.followUpBehavior", "models.favorites", "sessions.autoArchiveDays.minibot"], steps: [
    { snapshot: { revision: 3, settings: { "sessions.followUpBehavior": "queue" } } as unknown as SettingsState },
  ] },
  { name: "an older revision of a key never replaces a newer one", read: ["sessions.followUpBehavior", "providers.claudeHooks"], steps: [
    { accept: { key: "sessions.followUpBehavior", value: "queue" }, revision: 5 },
    { snapshot: { revision: 4, settings: { "sessions.followUpBehavior": "steer", "providers.claudeHooks": false } } as unknown as SettingsState },
    { accept: { key: "providers.claudeHooks", value: true }, revision: 4 },
    { accept: { key: "providers.claudeHooks", value: true }, revision: 6 },
  ] },
  { name: "an unsaved edit reads over the confirmed value", read: ["models.pickerHidden", "editor.autosave", "providers.claudeHooks"], steps: [
    { snapshot: { revision: 1, settings: { "models.pickerHidden": ["pi"] } } as unknown as SettingsState },
    { edit: { key: "models.pickerHidden", value: ["pi", "codex"] } },
    { edit: { key: "editor.autosave", value: true } },
    { edit: { key: "models.pickerHidden", value: [] } },
  ] },
];

function mergeTrace(input: typeof MERGES[number]): unknown[] {
  const state = { confirmed: defaultBackendSettings(), revisions: new Map<DaemonSettingKey, number>() };
  const pending = new Map<string, SettingChange>();
  const reads: unknown[] = [];
  for (const step of input.steps) {
    if ("snapshot" in step) for (const change of snapshotSettingChanges(step.snapshot)) acceptSettingChange(state, change, step.snapshot.revision);
    else if ("accept" in step) acceptSettingChange(state, step.accept, step.revision);
    else pending.set(step.edit.key, step.edit);
    const values = pendingSettingValues(state.confirmed, pending.values());
    reads.push(Object.fromEntries(input.read.map((key) => [key, json(values[key])])));
  }
  return reads;
}

export const PREF_VECTORS: Record<string, () => string> = {
  "appearance/prefs": () =>
    vectorFile([
      ...Object.entries(NORMALIZERS).flatMap(([name, run]) => NUMBERS.map((value) => ({ input: { normalize: name, value }, output: run(value) }))),
      ...STORED.map((raw) => ({ input: { stored: raw }, output: { number: storedNumber(raw), flag: storedFlag(raw), flagOrTrue: parseFlag(raw, true) } })),
      ...Object.entries(PARSERS).flatMap(([name, run]) => CHOICES.map((raw) => ({ input: { parse: name, raw }, output: run(raw) }))),
      ...PATHS.map((raw) => ({ input: { path: raw }, output: parseChatBackgroundPath(raw) })),
    ]),
  "appearance/ui-scale": () =>
    vectorFile([
      { input: { percents: true }, output: UI_SCALE_PERCENTS },
      ...SCALES.map((value) => ({ input: { normalize: value }, output: normalizeUiScale(value) })),
      ...STORED_SCALES.map((raw) => ({ input: { stored: raw }, output: storedUiScale(raw) })),
      ...ZOOMS.map((input) => ({ input: { zoom: input }, output: zoomedUiScale(input.current, input.direction) })),
    ]),
  "settings/merge": () =>
    vectorFile([
      { input: { defaults: true }, output: json(defaultBackendSettings()) },
      ...ARCHIVE_DAYS.map((days) => ({ input: { archive: days === undefined ? "unset" : days }, output: { label: days === undefined ? null : autoArchiveLabel(days), choices: autoArchiveChoices(days) } })),
      ...APP_DOCUMENTS.map((value) => ({ input: { app: value }, output: appSettings(value) })),
      ...MERGES.map((input) => ({ input, output: mergeTrace(input) })),
    ]),
};
