import type { FavoriteModel, ModelProvider } from "@minicode/protocol";
import { HARNESSES, HARNESS_TITLE, harnessTitle, type HarnessId } from "./labels";

/**
 * What both apps' model pickers show: a Favorites tab and one tab per harness, the daemon's list
 * for that harness (Pi's already scoped to its `enabledModels`, D245), grouped by the provider
 * that serves each model where a harness routes to several, filtered by the search.
 */

/** What the picker needs of a catalog model. */
export type PickerModel = {
  id: string;
  harness: string;
  name: string;
  nativeId?: string | null;
  provider?: ModelProvider | null;
};

export type ModelPickerTab = "favorites" | HarnessId;

/** Harnesses that route to several providers; their native ids are `<provider>/<model>`. */
export const PROVIDER_ROUTED_HARNESSES: readonly HarnessId[] = ["opencode", "pi"];

/** Provider names the title-cased id gets wrong, as Pi 1.2.0 names them (`pi-ai/dist/providers/*.js`). */
const PROVIDER_NAMES: Record<string, string> = {
  "amazon-bedrock": "Amazon Bedrock",
  "cloudflare-ai-gateway": "Cloudflare AI Gateway",
  "cloudflare-workers-ai": "Cloudflare Workers AI",
  deepseek: "DeepSeek",
  "github-copilot": "GitHub Copilot",
  huggingface: "Hugging Face",
  "kimi-coding": "Kimi For Coding",
  minimax: "MiniMax",
  "minimax-cn": "MiniMax CN",
  moonshotai: "Moonshot AI",
  "moonshotai-cn": "Moonshot AI CN",
  nvidia: "NVIDIA",
  openai: "OpenAI",
  "openai-codex": "OpenAI Codex",
  opencode: "OpenCode Zen",
  "opencode-go": "OpenCode Go",
  openrouter: "OpenRouter",
  typesafe: "TypeSafe",
  "vercel-ai-gateway": "Vercel AI Gateway",
  xai: "xAI",
  zai: "Z.AI",
};

const isRouted = (harness: string) => (PROVIDER_ROUTED_HARNESSES as readonly string[]).includes(harness);

/**
 * Who serves a model: the daemon's provider (D245), else, for a provider-routed harness, the
 * provider its `<provider>/<model>` native id names.
 */
export function modelProvider(model: Pick<PickerModel, "harness" | "nativeId" | "provider">): ModelProvider | undefined {
  if (model.provider) return model.provider;
  if (!isRouted(model.harness)) return undefined;
  const nativeId = model.nativeId ?? undefined;
  const id = nativeId?.split("/")[0];
  if (!id || id === nativeId) return undefined;
  return { id, name: PROVIDER_NAMES[id] ?? id.split("-").map((word) => word.charAt(0).toUpperCase() + word.slice(1)).join(" ") };
}

/** The harness tabs a picker shows, in the apps' order: installed ones the machine doesn't hide. */
export function pickerHarnesses(installed: (harness: HarnessId) => boolean, hidden: readonly string[] = []): HarnessId[] {
  return HARNESSES.filter((harness) => installed(harness) && !hidden.includes(harness));
}

/** `tab` while the picker still shows it, else Favorites. */
export function coercePickerTab(tab: ModelPickerTab, harnesses: readonly HarnessId[]): ModelPickerTab {
  return tab === "favorites" || harnesses.includes(tab) ? tab : "favorites";
}

/** Owner rule: the picker opens on Favorites when the current model is a favorite, else on its harness. */
export function openingPickerTab(
  current: { id: string; harness: string } | undefined,
  favorites: readonly string[],
  harnesses: readonly HarnessId[],
): ModelPickerTab {
  if (!current) return harnesses[0] ?? "favorites";
  if (favorites.includes(current.id)) return "favorites";
  return coercePickerTab(current.harness as HarnessId, harnesses);
}

/** Owner rule (2026-10-29, MiniBot composer mock 10 · Grows): a tab listing at least this many models gets a search field. */
export const MODEL_SEARCH_FROM = 15;

/**
 * What a picker shows for its `tab` (unset until the user picks one) and `query`: the tab, whether it searches, and
 * its rows. Every app's picker draws this; only the drawing differs.
 */
export function modelPickerView<M extends PickerModel>({ tab, query, models, errors, harnesses, favorites, current }: {
  tab?: ModelPickerTab; query: string; models: Partial<Record<string, readonly M[]>>; harnesses: readonly HarnessId[]; favorites: readonly string[]; current?: { id: string; harness: string };
  errors?: Partial<Record<string, string>>;
}): PickerList<M> & { shown: ModelPickerTab; searchable: boolean; needle: string; harnesses: readonly HarnessId[] } {
  const all = Object.values(models).flatMap((list) => list ?? []);
  const usable = harnesses.filter(id => !errors?.[id]);
  const active = current && !errors?.[current.harness] ? current : undefined;
  const shown = tab === undefined ? openingPickerTab(active, favorites, usable) : coercePickerTab(tab, usable);
  const pool = shown === "favorites" ? favoritePickerModels(favorites, (id) => all.find((model) => model.id === id), usable) : models[shown] ?? [];
  const searchable = pool.length >= MODEL_SEARCH_FROM, needle = searchable ? query.trim() : "";
  return { shown, searchable, needle, harnesses: usable, ...pickerList(shown, pool, needle) };
}

/** The starred models a picker can offer, in starring order: ones it knows of a harness it shows. */
export function favoritePickerModels<M extends PickerModel>(
  favorites: readonly string[],
  find: (id: string) => M | undefined,
  harnesses: readonly HarnessId[],
): M[] {
  return favorites.flatMap((id) => {
    const model = find(id);
    return model && (harnesses as readonly string[]).includes(model.harness) ? [model] : [];
  });
}

/** `models.favorites` with `model` starred last, or unstarred. */
export function toggledFavorites(favorites: readonly FavoriteModel[], model: Pick<PickerModel, "id" | "harness">): FavoriteModel[] {
  return favorites.some((favorite) => favorite.model === model.id)
    ? favorites.filter((favorite) => favorite.model !== model.id)
    : [...favorites, { harness: model.harness, model: model.id }];
}

/** A search matches the model's name, id, provider and harness, ignoring case. */
export function matchesModelQuery(model: PickerModel, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  const provider = modelProvider(model);
  const harness = harnessTitle(model.harness);
  return `${model.name} ${model.id} ${provider?.name ?? ""} ${provider?.id ?? ""} ${harness}`.toLowerCase().includes(needle);
}

export type PickerGroup<M> = {
  /** The provider's id; `""` for an ungrouped list. */
  id: string;
  /** The provider's name; absent for an ungrouped list. */
  name?: string;
  models: { model: M; index: number }[];
};

export type PickerList<M> = {
  groups: PickerGroup<M>[];
  /** The rows in the order the groups show them, which keys walk; `index` points into it. */
  rows: M[];
};

/**
 * The rows a tab shows for `query`. A provider-routed harness's models group under their
 * provider, in the order the catalog first names each one; Favorites and other harnesses are one
 * list in catalog (or starring) order.
 */
export function pickerList<M extends PickerModel>(tab: ModelPickerTab, models: readonly M[], query = ""): PickerList<M> {
  const matches = models.filter((model) => matchesModelQuery(model, query));
  if (tab === "favorites" || !isRouted(tab)) {
    return { groups: matches.length ? [{ id: "", models: matches.map((model, index) => ({ model, index })) }] : [], rows: matches };
  }
  const groups = new Map<string, PickerGroup<M>>();
  for (const model of matches) {
    const provider = modelProvider(model) ?? { id: "", name: HARNESS_TITLE[tab] };
    let group = groups.get(provider.id);
    if (!group) {
      group = { id: provider.id, name: provider.name, models: [] };
      groups.set(provider.id, group);
    }
    group.models.push({ model, index: -1 });
  }
  const rows: M[] = [];
  for (const group of groups.values()) for (const row of group.models) {
    row.index = rows.length;
    rows.push(row.model);
  }
  return { groups: [...groups.values()], rows };
}
