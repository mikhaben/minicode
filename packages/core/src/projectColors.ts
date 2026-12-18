import type { HostProject } from "@minicode/protocol";
import { HEX_COLOR_RE } from "@minicode/theme";
import { projectMascot, type ProjectMascot } from "./mascots";
import { projectName } from "./paths";

/** Chrome-like palette — saturated enough to read on dark glass. Index 0 is neutral. */
export const PROJECT_COLORS = [
  "hsl(210 8% 58%)",
  "hsl(211 92% 62%)",
  "hsl(12 80% 58%)",
  "hsl(45 90% 55%)",
  "hsl(142 55% 50%)",
  "hsl(330 70% 62%)",
  "hsl(280 55% 62%)",
  "hsl(175 55% 48%)",
  "hsl(25 85% 58%)",
] as const;

/** The palette color hashed from `seed`, the project's folder name; never the neutral one. */
export function projectColor(seed: string): string {
  let hash = 0;
  for (let i = 0; i < seed.length; i++) {
    hash = (hash * 31 + seed.charCodeAt(i)) >>> 0;
  }
  return PROJECT_COLORS[(hash % (PROJECT_COLORS.length - 1)) + 1];
}

/** A saved custom color, else a saved palette color, else the one hashed from `seed`. */
export function appearanceColor(
  custom: string | undefined,
  index: number | undefined,
  seed: string,
): string {
  if (custom && HEX_COLOR_RE.test(custom)) return custom;
  if (index != null && index >= 0 && index < PROJECT_COLORS.length) {
    return PROJECT_COLORS[index];
  }
  return projectColor(seed);
}

/** A folder's palette index, 1 to 8; 0, a fraction or one past the palette is no colour. */
export function sanitizeColorIndex(colorIndex: number | null | undefined): number | undefined {
  if (
    colorIndex == null ||
    !Number.isInteger(colorIndex) ||
    colorIndex <= 0 ||
    colorIndex >= PROJECT_COLORS.length
  ) {
    return undefined;
  }
  return colorIndex;
}

/** A custom `#rrggbb` in lowercase, or undefined for anything else. */
export function parseCustomHex(color: string | null | undefined): string | undefined {
  if (typeof color !== "string" || !HEX_COLOR_RE.test(color)) return undefined;
  return color.toLowerCase();
}

/** A folder's accent: its custom hex, else its saturated palette colour, else undefined for the default wash. */
export function folderAccent(colorIndex: number | null | undefined, customColor?: string | null): string | undefined {
  const hex = parseCustomHex(customColor);
  if (hex) return hex;
  const index = sanitizeColorIndex(colorIndex);
  return index == null ? undefined : PROJECT_COLORS[index];
}

export function resolveTabGroupMascot(
  project: string,
  overrides?: Record<string, string>,
): string | null {
  return overrides?.[project] ?? null;
}

export function resolveTabGroupColor(
  project: string,
  overrides?: Record<string, number>,
  customOverrides?: Record<string, string>,
  fallbackKey?: string,
): string {
  return appearanceColor(
    customOverrides?.[project],
    overrides?.[project],
    fallbackKey || project,
  );
}

export function resolveTabGroupCustomColor(
  project: string,
  overrides?: Record<string, string>,
): string | null {
  const custom = overrides?.[project];
  return custom && HEX_COLOR_RE.test(custom) ? custom : null;
}

export function resolveTabGroupLabel(
  project: string,
  overrides?: Record<string, string>,
  fallback = "Group",
): string {
  return overrides?.[project]?.trim() || fallback;
}

export function resolveTabGroupColorIndex(
  project: string,
  overrides?: Record<string, number>,
  customOverrides?: Record<string, string>,
): number | null {
  if (resolveTabGroupCustomColor(project, customOverrides)) return null;

  const index = overrides?.[project];
  if (index != null && index >= 0 && index < PROJECT_COLORS.length) {
    return index;
  }
  return null;
}

/** The fields a project's machine holds for it (root D16). */
export type ProjectFields = Pick<HostProject, "label" | "mascot" | "colorIndex" | "customColor" | "archived">;

/** A project's mascot, color and label: the fields its machine holds, else the ones its folder name picks. */
export function resolveProjectAppearance(
  cwd: string,
  fields?: ProjectFields | null,
): { mascot: ProjectMascot; color: string; label: string } {
  const name = projectName(cwd);
  return {
    mascot: projectMascot(name, fields?.mascot ?? undefined),
    color: appearanceColor(fields?.customColor ?? undefined, fields?.colorIndex ?? undefined, name),
    label: fields?.label?.trim() || name,
  };
}

/** Whether two answers for a project are the same in every field, so a change to any one of them shows. */
export function sameHostProject(a: HostProject, b: HostProject): boolean {
  return a.id === b.id && a.cwd === b.cwd && a.name === b.name &&
    (a.label ?? null) === (b.label ?? null) &&
    (a.mascot ?? null) === (b.mascot ?? null) &&
    (a.colorIndex ?? null) === (b.colorIndex ?? null) &&
    (a.customColor ?? null) === (b.customColor ?? null) &&
    (a.archived ?? false) === (b.archived ?? false) &&
    (a.unlisted ?? false) === (b.unlisted ?? false);
}

export function sameHostProjects(a: readonly HostProject[], b: readonly HostProject[]): boolean {
  return a.length === b.length && a.every((project, index) => sameHostProject(project, b[index]!));
}
