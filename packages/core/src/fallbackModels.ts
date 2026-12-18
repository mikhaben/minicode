import type { FallbackModel } from "@minicode/protocol";

/** The daemon's `models_fallbacks` limit (backend model-fallback plan D401). */
export const FALLBACK_MODELS_MAX = 5;

const same = (a: FallbackModel, b: FallbackModel) => a.harness === b.harness && a.model === b.model;

/** Whether `list` takes another entry. */
export function canAddFallback(list: readonly FallbackModel[]): boolean {
  return list.length < FALLBACK_MODELS_MAX;
}

/** The words a full list shows beside its disabled Add, so the limit is never a silent cap. */
export function fallbackLimitText(list: readonly FallbackModel[]): string | undefined {
  return canAddFallback(list) ? undefined : `Up to ${FALLBACK_MODELS_MAX} fallback models`;
}

/**
 * The first of `candidates`, in the order the app lists models, that `list` doesn't hold and that
 * isn't `primary`, so Add never proposes a model already in the chain.
 */
export function nextFallbackCandidate(
  list: readonly FallbackModel[],
  candidates: readonly FallbackModel[],
  primary?: FallbackModel,
): FallbackModel | undefined {
  return candidates.find((candidate) => !list.some((entry) => same(entry, candidate)) && !(primary && same(primary, candidate)));
}

/** `list` with `entry` last; unchanged when full or when it already holds that model. */
export function addFallback(list: readonly FallbackModel[], entry: FallbackModel): FallbackModel[] {
  if (!canAddFallback(list) || list.some((existing) => same(existing, entry))) return [...list];
  return [...list, entry];
}

export function fallbackRoom(list: readonly FallbackModel[], visible: readonly { rawIndex: number }[]): FallbackModel[] {
  const firstHidden = list.findIndex((_, rawIndex) => !visible.some(row => row.rawIndex === rawIndex));
  return !canAddFallback(list) && firstHidden >= 0 ? removeFallback(list, firstHidden) : [...list];
}

export function editVisibleFallback(list: readonly FallbackModel[], visible: readonly { rawIndex: number }[], index: number, action: "up" | "down" | "remove" | number): FallbackModel[] {
  const row = visible[index];
  if (!row) return [...list];
  if (action === "remove") return removeFallback(list, row.rawIndex);
  const to = typeof action === "number" ? action : index + (action === "up" ? -1 : 1);
  if (!visible[to]) return [...list];
  const result = [...list];
  const entries = moveFallback(visible.map(slot => list[slot.rawIndex]!), index, to - index);
  for (const [i, slot] of visible.entries()) result[slot.rawIndex] = entries[i]!;
  return result;
}

/** `list` with entry `index` replaced by `entry`; unchanged when another entry already holds that model. */
export function replaceFallback(list: readonly FallbackModel[], index: number, entry: FallbackModel): FallbackModel[] {
  if (list.some((existing, at) => at !== index && same(existing, entry))) return [...list];
  return list.map((existing, at) => (at === index ? entry : existing));
}

export function removeFallback(list: readonly FallbackModel[], index: number): FallbackModel[] {
  return list.filter((_, at) => at !== index);
}

/** `list` with entry `index` moved by `delta` places; unchanged when that leaves the list. */
export function moveFallback(list: readonly FallbackModel[], index: number, delta: number): FallbackModel[] {
  const target = index + delta;
  if (index < 0 || index >= list.length || target < 0 || target >= list.length) return [...list];
  const next = [...list];
  const [moved] = next.splice(index, 1);
  next.splice(target, 0, moved!);
  return next;
}

/** What a fallback entry's menu offers, by the words it shows. */
export const FALLBACK_ACTION_LABELS = { change: "Change model", up: "Move up", down: "Move down", remove: "Remove" } as const;
export type FallbackAction = keyof typeof FALLBACK_ACTION_LABELS;

/** The actions entry `index` of a `length`-entry list offers: no move that would leave the list. */
export function fallbackActions(index: number, length: number): FallbackAction[] {
  return (["change", "up", "down", "remove"] as const).filter((action) => !(action === "up" && index === 0) && !(action === "down" && index === length - 1));
}

/** The action whose label is `label`, as a choice dialog answers. */
export function fallbackActionOf(label: string | undefined): FallbackAction | undefined {
  return (Object.keys(FALLBACK_ACTION_LABELS) as FallbackAction[]).find((action) => FALLBACK_ACTION_LABELS[action] === label);
}

/** `list` after a move or removal of entry `index`. */
export function applyFallbackAction(list: readonly FallbackModel[], index: number, action: "up" | "down" | "remove"): FallbackModel[] {
  if (action === "remove") return removeFallback(list, index);
  return moveFallback(list, index, action === "up" ? -1 : 1);
}

/** The entry a model picked for `previous` (or a new entry) becomes: settings carry over only within the same harness. */
export function pickedFallback(picked: { harness: string; id: string }, previous?: FallbackModel): FallbackModel {
  const keep = previous && previous.harness === picked.harness && previous.modelSettings;
  return { harness: picked.harness, model: picked.id, ...(keep ? { modelSettings: previous.modelSettings } : {}) };
}
