import {
  APP_KEYBINDINGS,
  appShortcutFor,
  commandPressed,
  customHolders,
  defaultEventChord,
  type KeybindingOverrides,
  searchScopeShortcutFor,
  type ShortcutEvent,
  zoomActionFor,
} from "../../src/appShortcuts";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const keyEvent = (code: string, key: string, modifiers: Partial<Omit<ShortcutEvent, "code" | "key">> = {}): ShortcutEvent => ({ code, key, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...modifiers });
const cmd = { metaKey: true };
type ResolveInput = { name: string; event: ShortcutEvent; physical: string | null; overrides: KeybindingOverrides; isComposing: boolean; localFiles: boolean };
const resolveCase = (name: string, event: ShortcutEvent, physical: string | null, overrides: KeybindingOverrides = {}, extra: Partial<ResolveInput> = {}): ResolveInput => ({ name, event, physical, overrides, isComposing: false, localFiles: true, ...extra });
const SHORTCUT_RESOLVE_INPUTS: ResolveInput[] = [
  resolveCase("a default runs its command", keyEvent("KeyN", "n", cmd), "Command+KeyN"),
  resolveCase("Control takes the same default", keyEvent("KeyK", "k", { ctrlKey: true }), "Control+KeyK"),
  resolveCase("a user override hides its default", keyEvent("KeyN", "n", cmd), "Command+KeyN", { "App: New Session": { shortcut: "Command+Option+KeyN" } }),
  resolveCase("the override runs its command", keyEvent("KeyN", "˜", { metaKey: true, altKey: true }), "Command+Option+KeyN", { "App: New Session": { shortcut: "Command+Option+KeyN" } }),
  resolveCase("a rebound chord holds the press against another default", keyEvent("KeyK", "k", cmd), "Command+KeyK", { "App: Settings": { shortcut: "Command+KeyK" } }),
  resolveCase("a disabled command runs nothing", keyEvent("KeyB", "b", cmd), "Command+KeyB", { "App: Toggle Sidebar": { disabled: true } }),
  resolveCase("a single chord beats a rebound range", keyEvent("Digit3", "3", { metaKey: true, altKey: true }), "Command+Option+Digit3", { "Tab: Activate 1–8": { shortcut: "Command+Option+Digit1" }, "App: Search": { shortcut: "Command+Option+Digit3" } }),
  resolveCase("a rebound range answers to each digit", keyEvent("Digit5", "5", { metaKey: true, altKey: true }), "Command+Option+Digit5", { "Tab: Activate 1–8": { shortcut: "Command+Option+Digit1" } }),
  resolveCase("a scope chord shares tab activation", keyEvent("Digit2", "2", cmd), "Command+Digit2"),
  resolveCase("a rebound scope chord never holds a global press", keyEvent("KeyK", "k", cmd), "Command+KeyK", { "Search: Files": { shortcut: "Command+KeyK" } }),
  resolveCase("composition runs nothing", keyEvent("KeyN", "n", cmd), "Command+KeyN", {}, { isComposing: true }),
  resolveCase("New Window needs local files", keyEvent("KeyN", "N", { metaKey: true, shiftKey: true }), "Command+Shift+KeyN", {}, { localFiles: false }),
  resolveCase("New Window with local files", keyEvent("KeyN", "N", { metaKey: true, shiftKey: true }), "Command+Shift+KeyN"),
  resolveCase("a hidden command's override holds nothing", keyEvent("KeyK", "k", cmd), "Command+KeyK", { "App: New Window": { shortcut: "Command+KeyK" } }, { localFiles: false }),
  resolveCase("zoom in with Shift", keyEvent("Equal", "+", { metaKey: true, shiftKey: true }), "Command+Shift+Equal"),
  resolveCase("zoom out on the keypad", keyEvent("NumpadSubtract", "-", cmd), "Command+NumpadSubtract"),
  resolveCase("reset zoom", keyEvent("Digit0", "0", cmd), "Command+Digit0"),
  resolveCase("AZERTY digit row reads as digits", keyEvent("Digit1", "&", cmd), "Command+Digit1"),
  resolveCase("a Dvorak letter reads as the typed key", keyEvent("KeyL", "p", cmd), "Command+KeyL"),
  resolveCase("a Cyrillic letter reads as the physical key", keyEvent("KeyP", "з", cmd), "Command+KeyP"),
  resolveCase("a named key keeps its name", keyEvent("ArrowUp", "ArrowUp", cmd), "Command+ArrowUp"),
  resolveCase("Control Tab cycles", keyEvent("Tab", "Tab", { ctrlKey: true }), "Control+Tab"),
  resolveCase("F3 steps find without a modifier", keyEvent("F3", "F3"), null),
  resolveCase("the backquote opens a terminal", keyEvent("Backquote", "`", cmd), "Command+Backquote"),
  resolveCase("a missing key reads the physical code", { code: "KeyW", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }, "Command+KeyW"),
  resolveCase("find next yields to the workspace toggle's override", keyEvent("KeyG", "g", cmd), "Command+KeyG", { "Composer: Toggle Workspace": { shortcut: "Command+KeyG" } }),
  resolveCase("focus chat answers to Mod+L by default", keyEvent("KeyL", "l", cmd), "Command+KeyL"),
];

function resolveShortcut(input: ResolveInput) {
  const visible = new Set(APP_KEYBINDINGS.map((row) => row.command).filter((command) => input.localFiles || command !== "App: New Window"));
  const physical = input.physical;
  const press = { overrides: input.overrides, physical, typed: defaultEventChord(input.event), holder: physical ? (customHolders(input.overrides, visible).get(physical) ?? null) : null };
  return {
    typed: press.typed,
    holder: press.holder,
    pressed: APP_KEYBINDINGS.map((row) => row.command).filter((command) => commandPressed(command, press)),
    app: appShortcutFor(press, input.isComposing, input.localFiles),
    scope: searchScopeShortcutFor(press, input.isComposing),
    zoom: zoomActionFor(press, input.isComposing),
  };
}

export const SHORTCUT_VECTORS: Record<string, () => string> = {
  "shortcuts/resolve": () => vectorFile(SHORTCUT_RESOLVE_INPUTS.map((input) => ({ input, output: resolveShortcut(input) }))),
  "shortcuts/defaults": () => vectorFile([{ input: {}, output: APP_KEYBINDINGS }]),
};
