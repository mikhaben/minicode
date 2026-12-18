import { createContext, useContext, useMemo, type ReactNode } from 'react';
import { deriveTheme, DEFAULT_APPEARANCE, type Appearance, type ThemeTokens } from '@minicode/theme';
import { useAppearance } from '../data/appearance';


const ThemeContext = createContext<ThemeTokens>(deriveTheme(DEFAULT_APPEARANCE));

function Tokens({ children }: { children: ReactNode }) {
  const appearance = useAppearance();
  return <AppearanceTheme appearance={appearance}>{children}</AppearanceTheme>;
}

/** Overrides tokens only below this boundary, so an editor never invalidates the app's theme. */
export function AppearanceTheme({ appearance, children }: { appearance: Appearance; children: ReactNode }) {
  const theme = useMemo(() => deriveTheme(appearance), [appearance]);
  return <ThemeContext.Provider value={theme}>{children}</ThemeContext.Provider>;
}

/** Tokens from this iPhone's tint (root D17). */
export function ThemeProvider({ children }: { children: ReactNode }) {
  return <Tokens>{children}</Tokens>;
}

export function useTheme(): ThemeTokens { return useContext(ThemeContext); }

const cache = new WeakMap<ThemeTokens, Map<unknown, unknown>>();
/** Styles built from the theme, created once per theme and shared by every caller of `factory`. */
export function useStyles<T>(factory: (theme: ThemeTokens) => T): T {
  const theme = useTheme();
  let styles = cache.get(theme);
  if (!styles) { styles = new Map(); cache.set(theme, styles); }
  if (!styles.has(factory)) styles.set(factory, factory(theme));
  return styles.get(factory) as T;
}
