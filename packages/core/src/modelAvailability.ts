import { isKnownBlock, type AgentModel, type Block, type FallbackModel, type FavoriteModel, type HostModelCatalog, type LastUsedModel, type ModelDefaults } from "@minicode/protocol";
import type { AccessMode } from "./labels";
import { HARNESS_ORDER, newChatAccess, projectModelSettings } from "./newChat";

export type ModelPreference = {
  harness: string;
  model?: string | null;
  modelSettings?: Readonly<Record<string, string>>;
  runtimeMode?: AccessMode;
};

export type ModelAvailabilityInput = {
  catalog: HostModelCatalog;
  pending?: readonly string[];
  readErrors?: Readonly<Record<string, string>>;
  hidden?: readonly string[];
  connection?: string;
  authRequired?: readonly string[];
  signIn?: readonly string[];
  defaultIds?: Readonly<Record<string, string>>;
  selection: { kind: "draft"; preferred?: ModelPreference; recent?: readonly ModelPreference[]; defaultRuntimeMode?: AccessMode }
    | { kind: "pick"; preference: ModelPreference; access: AccessMode }
    | { kind: "bound"; harness: string }
    | { kind: "offers" };
  favorites?: readonly FavoriteModel[];
  recents?: readonly FavoriteModel[];
  fallbacks?: readonly FallbackModel[];
};

export type ModelFailure = { harness: string; message: string; action: "signIn" | "retry" };
export type EffectiveModel = { harness: string; model: string; modelSettings: Record<string, string>; runtimeMode: AccessMode };
export type ModelSelection =
  | { kind: "waiting" | "offers" | "bound" }
  | { kind: "readFailed"; message: string }
  | { kind: "empty"; failures: ModelFailure[] }
  | { kind: "blocked"; failure: ModelFailure }
  | { kind: "chosen"; source: "preferred" | "recent" | "default"; effective: EffectiveModel };

export function failedFirstStart(blocks: readonly Block[]): string | undefined {
  const turns = blocks.filter(isKnownBlock).filter(block => block.role === "user" && block.turn);
  const first = turns.length === 1 ? turns[0] : undefined;
  return first?.role === "user" && first.turn?.state === "failed" && first.turn.acceptedAt == null ? first.id : undefined;
}

export function modelAuthRequired(blocks: readonly Block[], harness: string): boolean {
  let auth = false;
  for (let index = blocks.length - 1; index >= 0; index--) {
    const block = blocks[index];
    if (!block || !isKnownBlock(block)) continue;
    if (block.role === "user") return auth && (!block.turnModel || block.turnModel.harness === harness);
    if (block.role === "system" && block.authRequired) auth = true;
  }
  return auth;
}

export function newModelSelection(defaults: ModelDefaults, last: LastUsedModel, picks: readonly ModelPreference[] = []): Extract<ModelAvailabilityInput["selection"], { kind: "draft" }> {
  const lastPick: ModelPreference | undefined = last.harness && last.model ? {
    harness: last.harness, model: last.model, modelSettings: last.settingsByHarness?.[last.harness], runtimeMode: newChatAccess({}, last),
  } : undefined;
  const mode = newChatAccess(defaults, last);
  const machine: ModelPreference | undefined = defaults.defaultHarness ? {
    harness: defaults.defaultHarness, model: defaults.defaultModels?.[defaults.defaultHarness],
    modelSettings: defaults.defaultModelSettings?.[defaults.defaultHarness], runtimeMode: mode,
  } : lastPick && { ...lastPick, runtimeMode: mode };
  const preferred = picks[0] ?? machine;
  const recent = [...picks.slice(1), ...(lastPick ? [lastPick] : [])];
  return { kind: "draft", ...(preferred ? { preferred } : {}), recent, defaultRuntimeMode: mode };
}

export function resolveModelAvailability(input: ModelAvailabilityInput) {
  const { catalog, selection, pending = [], hidden = [], readErrors = {} } = input;
  const verified = (harness: string) => !pending.includes(harness) && !catalog.errors[harness] && !readErrors[harness] && !input.authRequired?.includes(harness);
  const models: Record<string, AgentModel[]> = {};
  const bound = selection.kind === "bound" ? selection.harness : undefined;
  const failure = (harness: string, message: string): ModelFailure => ({
    harness, message, action: input.authRequired?.includes(harness) && input.signIn?.includes(harness) ? "signIn" : "retry",
  });
  const boundFailed = bound !== undefined && !pending.includes(bound) && (!verified(bound) || catalog.models[bound] === undefined);
  if (!boundFailed) {
    for (const harness of HARNESS_ORDER) {
      const offered = catalog.models[harness];
      if (verified(harness) && !hidden.includes(harness) && offered?.length) models[harness] = offered;
    }
  }
  const find = (harness: string, id: string | null | undefined) => models[harness]?.find(model => model.id === id);
  const fallback = (harness: string) => find(harness, input.defaultIds?.[harness]) ?? models[harness]?.[0];
  const exact = (preference: ModelPreference | undefined) => preference
    ? preference.model ? find(preference.harness, preference.model) : fallback(preference.harness)
    : undefined;
  const include = (entry: FavoriteModel) => !!find(entry.harness, entry.model);
  const choice = (model: AgentModel, preference: ModelPreference | undefined, source: "preferred" | "recent" | "default", runtimeMode: AccessMode): ModelSelection => ({
    kind: "chosen", source, effective: { harness: model.harness, model: model.id, modelSettings: projectModelSettings(model.settings ?? [], preference?.modelSettings), runtimeMode },
  });
  function decide(): ModelSelection {
    if (input.connection && !Object.keys(catalog.models).length && !Object.keys(catalog.errors).length) return { kind: "readFailed", message: input.connection };
    if (selection.kind === "offers") return { kind: "offers" };
    if (selection.kind === "pick") {
      const model = exact(selection.preference);
      if (!model) return { kind: "waiting" };
      const mode = selection.access;
      return choice(model, selection.preference, "preferred", mode === "auto" && model.harness !== "claude" && model.harness !== "codex" && model.harness !== "antigravity" ? "supervised" : mode);
    }
    if (selection.kind === "bound") {
      const { harness } = selection;
      if (pending.includes(harness)) return { kind: "waiting" };
      return boundFailed
        ? { kind: "blocked", failure: failure(harness, catalog.errors[harness] ?? readErrors[harness] ?? "This CLI is unavailable on this machine.") }
        : { kind: "bound" };
    }
    const preferred = exact(selection.preferred);
    if (!preferred && pending.some(harness => !hidden.includes(harness))) return { kind: "waiting" };
    const recent = selection.recent?.find(item => !!exact(item));
    const model = preferred ?? exact(recent) ?? HARNESS_ORDER.map(fallback).find(Boolean);
    if (!model) {
      const requestFailure = HARNESS_ORDER.map(harness => readErrors[harness]).find(Boolean);
      if (requestFailure) return { kind: "readFailed", message: requestFailure };
      return { kind: "empty", failures: HARNESS_ORDER.flatMap(harness => catalog.errors[harness] && !hidden.includes(harness) ? [failure(harness, catalog.errors[harness])] : []) };
    }
    const runtimeMode = (preferred ? selection.preferred?.runtimeMode : selection.preferred ? undefined : selection.defaultRuntimeMode) ?? "supervised";
    return choice(model, preferred ? selection.preferred : recent, preferred ? "preferred" : recent ? "recent" : "default", runtimeMode);
  }
  return { selection: decide(), models, favorites: (input.favorites ?? []).filter(include), recents: (input.recents ?? []).filter(include),
    fallbacks: (input.fallbacks ?? []).flatMap((entry, rawIndex) => {
      const model = find(entry.harness, entry.model);
      return model ? [{ rawIndex, entry: { ...entry, modelSettings: projectModelSettings(model.settings ?? [], entry.modelSettings) } }] : [];
    }) };
}
