export const UI_SCALE_DEFAULT = 1;
export const UI_SCALE_MIN = 0.5;
export const UI_SCALE_MAX = 2;
export const UI_SCALE_STEP = 0.1;
export const UI_SCALE_PERCENTS = Array.from(
  { length: Math.round((UI_SCALE_MAX - UI_SCALE_MIN) / UI_SCALE_STEP) + 1 },
  (_, i) => Math.round((UI_SCALE_MIN + i * UI_SCALE_STEP) * 100),
);

function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value));
}

function roundStep(value: number) {
  return Math.round(value * 10) / 10;
}

export function normalizeUiScale(value: unknown): number {
  const parsed = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(parsed)) return UI_SCALE_DEFAULT;
  return roundStep(clamp(parsed, UI_SCALE_MIN, UI_SCALE_MAX));
}

export function storedUiScale(raw: string | null): number {
  return raw === null ? UI_SCALE_DEFAULT : normalizeUiScale(raw);
}

export function zoomedUiScale(current: number, direction: 1 | -1): number {
  return normalizeUiScale(current + direction * UI_SCALE_STEP);
}
