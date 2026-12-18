import type { SearchScope } from "./appSearch";

export type Modifier = "Command" | "Control" | "Option" | "Shift";

const MODIFIER_ORDER: Modifier[] = ["Command", "Control", "Option", "Shift"];

export function chord(modifiers: Modifier[], code: string): string {
  return [...MODIFIER_ORDER.filter((part) => modifiers.includes(part)), code].join("+");
}

/** Cmd or Ctrl with a key: the default handlers take either modifier on every platform. */
function mod(code: string, ...extra: Modifier[]): string[] {
  return [chord(["Command", ...extra], code), chord(["Control", ...extra], code)];
}

export const DIGITS = [1, 2, 3, 4, 5, 6, 7, 8];

export type KeybindingDefault = { command: string; when: string; chords: string[] };

/**
 * Every binding the workspace handles, with its default chords: the one
 * source both the runtime handlers and the conflict check read. The macOS
 * Quick Composer hotkey is stored apart from these.
 */
export const APP_KEYBINDINGS: KeybindingDefault[] = [
  { command: "App: New Session", when: "Always", chords: mod("KeyN") },
  { command: "App: Settings", when: "Always", chords: mod("Comma") },
  { command: "App: Search", when: "Always", chords: mod("KeyK") },
  { command: "App: Go to File", when: "Always", chords: mod("KeyP") },
  { command: "App: Command Palette", when: "Always", chords: mod("KeyP", "Shift") },
  { command: "App: Find in Files", when: "Always", chords: mod("KeyF", "Shift") },
  { command: "App: Open Project", when: "Always", chords: mod("KeyO") },
  { command: "App: New Window", when: "Always", chords: mod("KeyN", "Shift") },
  { command: "App: Toggle Sidebar", when: "Always", chords: mod("KeyB") },
  { command: "App: Toggle Session Sidebar", when: "Always", chords: mod("KeyB", "Shift") },
  { command: "App: Switch Recent Model", when: "Always", chords: mod("Period") },
  { command: "App: Choose Model", when: "Always", chords: mod("Period", "Shift") },
  { command: "Composer: Focus Chat", when: "!overlay && !textFocus", chords: mod("KeyL") },
  { command: "Composer: Toggle Workspace", when: "Draft session composer", chords: mod("KeyG", "Shift") },
  { command: "View: Reload", when: "Always", chords: mod("KeyR", "Shift") },
  { command: "View: Zoom In", when: "Always", chords: [...mod("Equal"), ...mod("Equal", "Shift"), ...mod("NumpadAdd")] },
  { command: "View: Zoom Out", when: "Always", chords: [...mod("Minus"), ...mod("Minus", "Shift"), ...mod("NumpadSubtract")] },
  { command: "View: Reset Zoom", when: "Always", chords: [...mod("Digit0"), ...mod("Numpad0")] },
  { command: "Session: New", when: "Always", chords: mod("KeyT") },
  { command: "Tab: Close Others", when: "Always", chords: mod("KeyT", "Option") },
  { command: "Tab: Close All", when: "Always", chords: mod("KeyW", "Shift") },
  { command: "Tab: Next", when: "Always", chords: mod("BracketRight", "Shift") },
  { command: "Tab: Previous", when: "Always", chords: mod("BracketLeft", "Shift") },
  { command: "Tab: Cycle Next", when: "Always", chords: ["Control+Tab"] },
  { command: "Tab: Cycle Previous", when: "Always", chords: ["Control+Shift+Tab"] },
  { command: "Tab: Back", when: "Always", chords: mod("BracketLeft") },
  { command: "Tab: Forward", when: "Always", chords: mod("BracketRight") },
  { command: "Tab: Activate 1–8", when: "Always", chords: DIGITS.flatMap((digit) => mod(`Digit${digit}`)) },
  { command: "Tab: Activate Last", when: "Always", chords: mod("Digit9") },
  { command: "Session: Archive", when: "sessionFocus && !overlay", chords: mod("KeyA", "Shift") },
  { command: "Session: Previous in Current Tab", when: "!overlay && (!textFocus || emptyComposer)", chords: mod("ArrowUp") },
  { command: "Session: Next in Current Tab", when: "!overlay && (!textFocus || emptyComposer)", chords: mod("ArrowDown") },
  { command: "Project: Previous", when: "!overlay && (!textFocus || emptyComposer)", chords: mod("ArrowLeft", "Shift") },
  { command: "Project: Next", when: "!overlay && (!textFocus || emptyComposer)", chords: mod("ArrowRight", "Shift") },
  { command: "Tab: Close", when: "Always", chords: mod("KeyW") },
  { command: "Terminal: New", when: "Always", chords: mod("Backquote") },
  { command: "Terminal: New Tab", when: "Always", chords: mod("Backquote", "Shift") },
  { command: "Terminal: Toggle Dock", when: "Always", chords: mod("KeyJ") },
  { command: "Editor: Find", when: "editorFocus", chords: mod("KeyF") },
  { command: "Editor: Replace", when: "editorFocus", chords: mod("KeyF", "Option") },
  { command: "Editor: Find Next", when: "findOpen", chords: [...mod("KeyG"), "F3"] },
  { command: "Editor: Find Previous", when: "findOpen", chords: [...mod("KeyG", "Shift"), "Shift+F3"] },
  { command: "Search: All", when: "searchOpen", chords: mod("Digit1") },
  { command: "Search: Conversations", when: "searchOpen", chords: mod("Digit2") },
  { command: "Search: Files", when: "searchOpen", chords: mod("Digit3") },
  { command: "Search: Projects", when: "searchOpen", chords: mod("Digit4") },
];

const DEFAULT_CHORDS = new Map(APP_KEYBINDINGS.map((row) => [row.command, row.chords]));

export function defaultChordsFor(command: string): string[] {
  return DEFAULT_CHORDS.get(command) ?? [];
}

export const QUICK_COMPOSER_COMMAND = "App: Quick Composer";
export const ACTIVATE_RANGE_COMMAND = "Tab: Activate 1–8";

/** Each Search scope and the command that selects it while the palette is open. */
export const SEARCH_SCOPE_KEYBINDINGS: [SearchScope, string][] = [
  ["all", "Search: All"],
  ["conversations", "Search: Conversations"],
  ["files", "Search: Files"],
  ["projects", "Search: Projects"],
];

export const SEARCH_SCOPE_COMMANDS = new Set(SEARCH_SCOPE_KEYBINDINGS.map(([, command]) => command));
const TAB_ACTIVATE_COMMANDS = new Set([ACTIVATE_RANGE_COMMAND, "Tab: Activate Last"]);
const OVERLAY_BLOCKED_COMMANDS = new Set(APP_KEYBINDINGS.filter((row) => row.when.includes("!overlay")).map((row) => row.command));
const FIND_STEP_COMMANDS = new Set(["Editor: Find Next", "Editor: Find Previous"]);

/**
 * Pairs the runtime never runs on the same key press. A scope chord acts only
 * while Search is open and wins there over every global binding, so it may
 * share a chord with tab activation and with commands that never run over an
 * overlay. Find Next and Previous never take a key from a text field outside
 * the find surfaces, and the workspace toggle runs only in the composer's
 * field. Other "when" labels are not exclusive at runtime, so every other
 * pair conflicts.
 */
export function chordsCoexist(a: string, b: string): boolean {
  const yields = (one: string, other: string) =>
    (SEARCH_SCOPE_COMMANDS.has(one) && (TAB_ACTIVATE_COMMANDS.has(other) || OVERLAY_BLOCKED_COMMANDS.has(other))) ||
    (FIND_STEP_COMMANDS.has(one) && other === "Composer: Toggle Workspace");
  return yields(a, b) || yields(b, a);
}

export type KeybindingOverride = {
  disabled?: boolean;
  shortcut?: string;
};

export type KeybindingOverrides = Record<string, KeybindingOverride>;

/**
 * The chords a stored shortcut stands for. The range stores its modifiers on
 * Digit1 and answers to each digit from 1 to 8 with them.
 */
export function overrideChords(command: string, shortcut: string): string[] {
  if (command !== ACTIVATE_RANGE_COMMAND) return [shortcut];
  return DIGITS.map((digit) => shortcut.replace(/Digit1$/, `Digit${digit}`));
}

/**
 * Which binding the runtime gives a shared chord to: the global Quick
 * Composer hotkey, then a single rebound chord, then a rebound range, then a
 * default, which stands down for any of them.
 */
export function chordRank(command: string, overrides: KeybindingOverrides): number {
  if (command === QUICK_COMPOSER_COMMAND) return 0;
  if (!overrides[command]?.shortcut) return 3;
  return command === ACTIVATE_RANGE_COMMAND ? 2 : 1;
}

export function customHolders(overrides: KeybindingOverrides, visible: ReadonlySet<string>): Map<string, string> {
  const holders = new Map<string, string>();
  Object.keys(overrides)
    .filter((command) => visible.has(command) && !SEARCH_SCOPE_COMMANDS.has(command))
    .sort((a, b) => chordRank(a, overrides) - chordRank(b, overrides))
    .forEach((command) => {
      const shortcut = overrides[command].shortcut;
      for (const held of shortcut ? overrideChords(command, shortcut) : []) {
        if (!holders.has(held)) holders.set(held, command);
      }
    });
  return holders;
}

export type ShortcutEvent = {
  code: string;
  key?: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
};

/**
 * Typed symbols a default answers to, unshifted only, so a layout's own key
 * for "<" or "_" never reads as the US key under it. "+" stays: layouts with
 * a separate + key zoom with it.
 */
const KEY_CODES: Record<string, string> = {
  " ": "Space",
  "`": "Backquote",
  "[": "BracketLeft",
  "]": "BracketRight",
  ",": "Comma",
  ".": "Period",
  "=": "Equal",
  "+": "Equal",
  "-": "Minus",
  "\\": "Backslash",
};

/** Keys whose `key` is also their `code`. */
const NAMED_KEYS = /^(?:Arrow(?:Up|Down|Left|Right)|Tab|Enter|Home|End|PageUp|PageDown|F(?:[1-9]|1[0-9]|2[0-4]))$/;

/**
 * The chord a default answers to. The digit row always reads as digits
 * (AZERTY types symbols there); otherwise the key the layout types where it
 * is a Latin letter, a digit or one of the symbols above, else the physical
 * key (Option symbols, Cyrillic, ISO "<").
 */
export function defaultEventChord(event: ShortcutEvent): string {
  const key = event.key ?? "";
  const code = /^Digit[0-9]$/.test(event.code)
    ? event.code
    : /^[a-z]$/i.test(key)
      ? `Key${key.toUpperCase()}`
      : /^[0-9]$/.test(key)
        ? `Digit${key}`
        : NAMED_KEYS.test(key)
          ? key
          : (KEY_CODES[key] ?? event.code);
  return chord(
    [
      ...(event.metaKey ? ["Command" as const] : []),
      ...(event.ctrlKey ? ["Control" as const] : []),
      ...(event.altKey ? ["Option" as const] : []),
      ...(event.shiftKey ? ["Shift" as const] : []),
    ],
    code,
  );
}

export type KeyPress = {
  overrides: KeybindingOverrides;
  /** The physical chord a rebound binding answers to, or null. */
  physical: string | null;
  /** The chord a default answers to. */
  typed: string;
  holder: string | null;
};

/** Whether a key press is one of `command`'s default chords, whatever the user bound since. */
export function defaultChordPressed(command: string, press: Pick<KeyPress, "typed">): boolean {
  return defaultChordsFor(command).includes(press.typed);
}

/**
 * Whether a key press runs `command`: its rebound chord, else its defaults,
 * unless it is disabled or another command's rebound chord holds the press.
 */
export function commandPressed(command: string, press: KeyPress): boolean {
  const override = press.overrides[command];
  if (override?.disabled) return false;
  if (press.holder && press.holder !== command && !chordsCoexist(command, press.holder)) return false;
  if (override?.shortcut) return press.physical !== null && overrideChords(command, override.shortcut).includes(press.physical);
  return defaultChordPressed(command, press);
}

export const APP_COMMANDS = [
  "App: New Session",
  "App: New Window",
  "App: Open Project",
  "App: Toggle Sidebar",
  "App: Toggle Session Sidebar",
  "App: Go to File",
  "App: Command Palette",
  "View: Reload",
  "App: Search",
  "App: Settings",
  "App: Find in Files",
];

/**
 * Which app command a key press should run, or null. Ignores the press during
 * IME composition so a chord cannot interrupt a composition. New Window runs
 * only where the app opens local files.
 */
export function appShortcutFor(press: KeyPress, isComposing: boolean, localFiles: boolean): string | null {
  if (isComposing) return null;
  return APP_COMMANDS.find((command) => (command !== "App: New Window" || localFiles) && commandPressed(command, press)) ?? null;
}

/** Which Search scope a key press selects, or null. Only the open palette asks. */
export function searchScopeShortcutFor(press: KeyPress, isComposing: boolean): SearchScope | null {
  if (isComposing) return null;
  return SEARCH_SCOPE_KEYBINDINGS.find(([, command]) => commandPressed(command, press))?.[0] ?? null;
}

export type ZoomAction = "zoom-in" | "zoom-out" | "zoom-reset";

export const ZOOM_BY_COMMAND: [string, ZoomAction][] = [
  ["View: Zoom In", "zoom-in"],
  ["View: Zoom Out", "zoom-out"],
  ["View: Reset Zoom", "zoom-reset"],
];

/** Which zoom command a key press runs, or null; the app owns these chords instead of the native menu. */
export function zoomActionFor(press: KeyPress, isComposing: boolean): ZoomAction | null {
  if (isComposing) return null;
  return ZOOM_BY_COMMAND.find(([command]) => commandPressed(command, press))?.[1] ?? null;
}
