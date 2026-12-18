import { MOTION, RADIUS } from '@minicode/theme';

// Type, sizes, spacing and motion from the approved mockup (refs/2026-10-10-ios-redesign/
// mockup/app.css; scouts/mockup-inventory.md §10). Colors come from `useTheme()`; radii and the
// shared durations from `@minicode/theme`.

export const fontFamily = { mono: 'Menlo' } as const;

export const font = {
  pageTitle: 20,
  chatTitle: 16,
  rowTitle: 16,
  rowTitleSmall: 15.5,
  meta: 13,
  body: 16,
  bodySmall: 14,
  sheetTitle: 22,
  settingsValue: 14.5,
  button: 15.5,
  buttonSmall: 14,
  cardHeader: 15,
  emptyTitle: 19,
  emptyText: 14.5,
  code: 12.5,
  badge: 11,
  /** A project and machine picker under a form's title. */
  scopeLarge: 15,
} as const;

export const lineHeight = { body: 23, meta: 17, markdown: 25, bubble: 23 } as const;

export const radius = RADIUS.native;

export const size = {
  hit: 44, headerRow: 56, fade: 20, fab: 54, fabIcon: 26, button: 44, buttonSmall: 32, headerButton: 40, headerIcon: 21,
  icon: 18, rowIcon: 20, switchWidth: 44, switchHeight: 26, switchThumb: 20, handleWidth: 32, handleHeight: 4,
  dot: 8, badge: 18, seg: 30, groupRow: 52, sheetRow: 48,
  projectHeader: 40,
  homeRow: 54,
  /**
   * A harness logo beside 13 pt metadata. Its SVG pads the glyph to 29/37 of the box, so it draws
   * about 11.4 pt, the same as `metaMascot`, which fills its box.
   */
  metaLogo: 14.5,
  metaMascot: 11.5,
  /** A mascot beside `font.scopeLarge` text, scaled from `metaMascot` beside 13 pt. */
  scopeMascot: 13.5,
} as const;

/** `header`: the gap between the header row and page content (`useScreenInsets().top`), where the header's fade ends. */
export const space = { xs: 4, sm: 8, md: 12, lg: 16, xl: 24, sheet: 12, page: 16, bottom: 4, header: 12 } as const;

/** Durations in ms; easings as cubic-bezier control points. */
export const motion = {
  ease: MOTION.ease,
  pop: [0.2, 1.2, 0.4, 1],
  fade: MOTION.base,
  sheet: MOTION.slow,
  toastIn: MOTION.base,
  bubble: MOTION.slow,
  /** A reply's rise into place. */
  reveal: MOTION.slow,
  switch: MOTION.base,
  caret: 1000,
  /** One sweep of the pairing viewfinder's scan line, then back (css `.vf .line` 2.2s alternate). */
  scan: 2200,
  /** One mascot frame (rest or talk); a cycle is two (css `.masc.on` .92s steps(1)). */
  mascotFrame: 460,
  /** One rise and fall of a loading state's glyph: slower than the caret's 1 s blink, so a page-size glyph reads calm (design choice). */
  loadingBob: 2400,
  /** Toast lifetime; with an Undo button it stays longer (mockup app.js:709-711). */
  toast: 1700,
  toastUndo: 3500,
  /** Long press on a session row, chat message or account card (mockup app.js:1137, 480 ms). */
  longPress: 480,
} as const;

export const sheetSpring = { damping: 500, stiffness: 1000, mass: 3, overshootClamping: true, energyThreshold: 1e-5 } as const;
