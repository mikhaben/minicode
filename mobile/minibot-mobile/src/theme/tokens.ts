import { useSyncExternalStore } from 'react';
import { Appearance, type ViewStyle } from 'react-native';
import { palettes, resolveTheme, type MiniTokens, type ThemeMode, type ThemeName } from '@minicode/minibot';

let mode: ThemeMode = 'system';
let current: ThemeName = resolveTheme(mode, schemeOf(Appearance.getColorScheme()));
const listeners = new Set<() => void>();
function schemeOf(scheme: string | null | undefined): ThemeName | null {
  return scheme === 'light' || scheme === 'dark' ? scheme : null;
}
function refresh() {
  const next = resolveTheme(mode, schemeOf(Appearance.getColorScheme()));
  if (next === current) return;
  current = next;
  for (const listener of [...listeners]) listener();
}
Appearance.addChangeListener(refresh);

/** Applies this phone's Appearance choice: the palette, and the system keyboards and sheets with it. */
export function setThemeMode(next: ThemeMode): void {
  mode = next;
  Appearance.setColorScheme(next === 'system' ? 'unspecified' : next);
  refresh();
}
/** The palette on screen; a change remounts what is under `key={useThemeName()}`, which re-reads `colors` and every themed sheet. */
export function useThemeName(): ThemeName {
  return useSyncExternalStore(listener => { listeners.add(listener); return () => { listeners.delete(listener); }; }, () => current);
}

/** An object whose fields are read from `make()`'s value for the current palette, built once per palette. */
export function themed<T extends object>(make: () => T): T {
  const built = new Map<ThemeName, T>();
  const value = () => {
    let found = built.get(current);
    if (!found) { found = make(); built.set(current, found); }
    return found;
  };
  return new Proxy({} as T, {
    get: (_, key) => Reflect.get(value(), key),
    has: (_, key) => Reflect.has(value(), key),
    ownKeys: () => Reflect.ownKeys(value()),
    getOwnPropertyDescriptor: (_, key) => {
      const found = Reflect.getOwnPropertyDescriptor(value(), key);
      return found && { ...found, configurable: true };
    },
  });
}
/** The current palette's tokens. */
export const colors: MiniTokens = themed(() => palettes[current]);
const FLOAT_SHADOW: Record<ThemeName, ViewStyle> = {
  dark: { shadowColor: '#000000', shadowOpacity: 0.28, shadowRadius: 10, shadowOffset: { width: 0, height: 4 }, elevation: 3 },
  light: { shadowColor: '#000000', shadowOpacity: 0.12, shadowRadius: 10, shadowOffset: { width: 0, height: 4 }, elevation: 3 },
};
export const shadows = themed(() => ({ float: FLOAT_SHADOW[current] }));
