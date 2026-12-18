export type TranscriptLayout = "full" | "chat";
export type ChatBackgroundScope = "empty" | "all";
export type NewThreadBackgroundEffect =
  "none" | "dither" | "ascii" | "halftone" | "scanlines" | "gradient-blur";
export type ChangesView = "list" | "tree";

export const NEW_THREAD_BACKGROUND_EFFECTS: readonly NewThreadBackgroundEffect[] =
  ["none", "dither", "ascii", "halftone", "scanlines", "gradient-blur"];
export const NEW_THREAD_BACKGROUND_EFFECT_DEFAULT: NewThreadBackgroundEffect = "none";

export const ACCENT_COLOR_DEFAULT = null;
export const TRANSCRIPT_LAYOUT_DEFAULT: TranscriptLayout = "chat";
export const CHANGES_VIEW_DEFAULT: ChangesView = "list";
export const TRANSCRIPT_ANCHOR_DEFAULT = true;
export const SHOW_EXCLUDED_FILES_DEFAULT = false;

export const SIDEBAR_OPACITY_MIN = 0.15;
export const SIDEBAR_OPACITY_MAX = 1;
export const SIDEBAR_OPACITY_DEFAULT = 0.85;

export const SIDEBAR_BLUR_MIN = 1;
export const SIDEBAR_BLUR_MAX = 64;
export const SIDEBAR_BLUR_DEFAULT = 24;

export const PROJECT_RAIL_WIDTH_MIN = 180;
export const PROJECT_RAIL_WIDTH_MAX = 360;
export const PROJECT_RAIL_WIDTH_DEFAULT = 200;

export const CHAT_BACKGROUND_OPACITY_MIN = 0.05;
export const CHAT_BACKGROUND_OPACITY_MAX = 0.65;
export const CHAT_BACKGROUND_OPACITY_DEFAULT = 0.24;
export const CHAT_BACKGROUND_EMPTY_OPACITY_DEFAULT = CHAT_BACKGROUND_OPACITY_DEFAULT;
export const CHAT_BACKGROUND_SESSION_OPACITY_DEFAULT = CHAT_BACKGROUND_OPACITY_DEFAULT;
export const CHAT_BACKGROUND_SCOPE_DEFAULT: ChatBackgroundScope = "all";

function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value));
}

export function storedNumber(raw: string | null): number | null {
  if (raw == null) return null;
  const parsed = Number(raw);
  return Number.isFinite(parsed) ? parsed : null;
}

export function storedFlag(raw: string | null): boolean | null {
  return raw == null ? null : raw === "1" || raw === "true";
}

export function parseFlag(raw: string | null, fallback: boolean): boolean {
  return storedFlag(raw) ?? fallback;
}

export function normalizeSidebarOpacity(value: number | null): number {
  return clamp(value ?? SIDEBAR_OPACITY_DEFAULT, SIDEBAR_OPACITY_MIN, SIDEBAR_OPACITY_MAX);
}

export function normalizeSidebarBlur(value: number | null): number {
  return Math.round(clamp(value ?? SIDEBAR_BLUR_DEFAULT, SIDEBAR_BLUR_MIN, SIDEBAR_BLUR_MAX));
}

export function normalizeProjectRailWidth(value: number | null): number {
  return Math.round(clamp(value ?? PROJECT_RAIL_WIDTH_DEFAULT, PROJECT_RAIL_WIDTH_MIN, PROJECT_RAIL_WIDTH_MAX));
}

export function normalizeChatBackgroundOpacity(value: number | null): number {
  return clamp(value ?? CHAT_BACKGROUND_OPACITY_DEFAULT, CHAT_BACKGROUND_OPACITY_MIN, CHAT_BACKGROUND_OPACITY_MAX);
}

export function parseTranscriptLayout(raw: unknown): TranscriptLayout {
  return raw === "full" || raw === "chat" ? raw : TRANSCRIPT_LAYOUT_DEFAULT;
}

export function parseChangesView(raw: unknown): ChangesView {
  return raw === "list" || raw === "tree" ? raw : CHANGES_VIEW_DEFAULT;
}

export function parseChatBackgroundScope(raw: unknown): ChatBackgroundScope {
  return raw === "empty" || raw === "all" ? raw : CHAT_BACKGROUND_SCOPE_DEFAULT;
}

export function parseNewThreadBackgroundEffect(raw: unknown): NewThreadBackgroundEffect {
  return NEW_THREAD_BACKGROUND_EFFECTS.includes(raw as NewThreadBackgroundEffect)
    ? raw as NewThreadBackgroundEffect
    : NEW_THREAD_BACKGROUND_EFFECT_DEFAULT;
}

export function parseChatBackgroundPath(raw: string | null): string | null {
  return raw?.trim() || null;
}
