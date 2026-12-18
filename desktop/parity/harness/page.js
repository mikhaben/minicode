const APPEARANCE_DEFAULT = { hue: 240, saturation: 0, lightness: 9 };
const APPEARANCE_RANGES = { hue: [0, 360], saturation: [0, 100], lightness: [0, 30] };
const SIDEBAR_OPACITY_RANGE = [0.15, 1];
const SIDEBAR_OPACITY_DEFAULT = 0.85;
const WINDOW_BACKGROUND_OPACITY_DEFAULT = 0.4;
const SHELL_OPACITY_RANGE = [0.15, 1];

function clampNumber(value, [min, max]) {
  return Math.min(max, Math.max(min, value));
}

function clampedKnob(appearance, key) {
  const value = appearance[key];
  return typeof value === "number" && Number.isFinite(value)
    ? Math.round(clampNumber(value, APPEARANCE_RANGES[key]))
    : APPEARANCE_DEFAULT[key];
}

function hslToRgb(hue, saturation, lightness) {
  const sat = clampNumber(saturation, [0, 100]) / 100;
  const light = clampNumber(lightness, [0, 100]) / 100;
  const h = ((hue % 360) + 360) % 360;
  const c = (1 - Math.abs(2 * light - 1)) * sat;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = light - c / 2;
  const [r, g, b] = [
    [c, x, 0],
    [x, c, 0],
    [0, c, x],
    [0, x, c],
    [x, 0, c],
    [c, 0, x],
  ][Math.floor(h / 60) % 6];
  const channel = (value) => Math.round(clampNumber(value + m, [0, 1]) * 255);
  return { r: channel(r), g: channel(g), b: channel(b) };
}

function nativeTint({ appearance, sidebarOpacity, windowBackgroundOpacity }) {
  const background = hslToRgb(
    clampedKnob(appearance, "hue"),
    clampedKnob(appearance, "saturation"),
    clampedKnob(appearance, "lightness"),
  );
  const glass = clampNumber(Number.parseFloat(sidebarOpacity) || SIDEBAR_OPACITY_DEFAULT, SIDEBAR_OPACITY_RANGE);
  const storedBase = Number.parseFloat(windowBackgroundOpacity);
  const base = Number.isFinite(storedBase) ? clampNumber(storedBase, [0, 1]) : WINDOW_BACKGROUND_OPACITY_DEFAULT;
  return { background, opacity: base + glass * (1 - base) };
}

function shellFill({ background, opacity }) {
  return {
    red: background.r / 255,
    green: background.g / 255,
    blue: background.b / 255,
    alpha: clampNumber(opacity, SHELL_OPACITY_RANGE),
  };
}

const parityWait = async (find, what, timeoutMs) => {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const found = find();
    if (found) return found;
    if (Date.now() > deadline) throw new Error(`${what} did not appear within ${timeoutMs} ms`);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
};

const parityVisible = (element) =>
  !!element && element.getClientRects().length > 0 && getComputedStyle(element).visibility !== "hidden";

const parityQuery = (selector) => [...document.querySelectorAll(selector)].find(parityVisible);

const parityByLabel = (prefix) =>
  [...document.querySelectorAll("button, a, [role=button], [role=tab], [role=menuitem], [role=option], [role=radio], [role=switch]")].find(
    (element) =>
      parityVisible(element) &&
      ((element.getAttribute("aria-label") ?? "").startsWith(prefix) || element.textContent.trim().startsWith(prefix)),
  );

function parityPress(element) {
  const box = element.getBoundingClientRect();
  const at = { bubbles: true, cancelable: true, composed: true, clientX: box.left + box.width / 2, clientY: box.top + box.height / 2, button: 0, view: window };
  element.dispatchEvent(new PointerEvent("pointerdown", { ...at, pointerId: 1, pointerType: "mouse", isPrimary: true, buttons: 1 }));
  element.dispatchEvent(new MouseEvent("mousedown", { ...at, buttons: 1 }));
  if (typeof element.focus === "function") element.focus();
  element.dispatchEvent(new PointerEvent("pointerup", { ...at, pointerId: 1, pointerType: "mouse", isPrimary: true }));
  element.dispatchEvent(new MouseEvent("mouseup", at));
  element.dispatchEvent(new MouseEvent("click", at));
}

function parityKey({ key, meta = false, shift = false, alt = false, ctrl = false }) {
  const target = document.activeElement ?? document.body;
  const init = { key, code: key.length === 1 ? `Key${key.toUpperCase()}` : key, metaKey: meta, shiftKey: shift, altKey: alt, ctrlKey: ctrl, bubbles: true, cancelable: true, composed: true };
  target.dispatchEvent(new KeyboardEvent("keydown", init));
  target.dispatchEvent(new KeyboardEvent("keyup", init));
}

function parityType(element, text) {
  element.focus();
  const prototype = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(prototype, "value")?.set;
  if (setter && (element instanceof HTMLTextAreaElement || element instanceof HTMLInputElement)) {
    setter.call(element, text);
    element.dispatchEvent(new Event("input", { bubbles: true }));
    return;
  }
  document.execCommand("insertText", false, text);
}

async function settleFrame() {
  await document.fonts.ready;
  const style = document.createElement("style");
  style.dataset.parity = "settle";
  style.textContent = "*, *::before, *::after { transition: none !important; caret-color: transparent !important; }";
  document.head.append(style);
  for (const animation of document.getAnimations()) {
    const timing = animation.effect?.getComputedTiming();
    try {
      if (timing && Number.isFinite(timing.endTime)) animation.finish();
      else animation.cancel();
    } catch {
      animation.cancel();
    }
  }
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
}

async function runState({ id, actions, expect, timeoutMs = 15000, settleMs = 600 }) {
  const fail = (message) => {
    throw new Error(`state ${id}: ${message}`);
  };
  const failOnErrorScreen = () => {
    if (document.querySelector("vite-error-overlay")) fail("Vite error overlay is showing");
  };
  for (const action of actions) {
    failOnErrorScreen();
    try {
      if ("click" in action) parityPress(await parityWait(() => parityQuery(action.click), `click target ${action.click}`, timeoutMs));
      else if ("click_label" in action) parityPress(await parityWait(() => parityByLabel(action.click_label), `button labelled "${action.click_label}"`, timeoutMs));
      else if ("key" in action) parityKey(action);
      else if ("type" in action) parityType(await parityWait(() => parityQuery(action.into), `text field ${action.into}`, timeoutMs), action.type);
      else if ("wait" in action) await parityWait(() => parityQuery(action.wait), action.wait, timeoutMs);
      else if ("pause" in action) await new Promise((resolve) => setTimeout(resolve, action.pause));
      else fail(`unknown action ${JSON.stringify(action)}`);
    } catch (error) {
      fail(`action ${JSON.stringify(action)} failed: ${error.message}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 400));
  }
  try {
    if (id === "minicode-view-project-search-demo") {
      const result = await parityWait(() => {
        const input = document.querySelector('input[placeholder="Search"]');
        const panel = input?.parentElement?.parentElement?.parentElement;
        return panel?.querySelector("section li button");
      }, "project search results", timeoutMs);
      result.setAttribute("data-project-search-ready", "true");
    }
    await parityWait(() => parityQuery(expect), `expect selector ${expect}`, timeoutMs);
  } catch (error) {
    fail(error.message);
  }
  await new Promise((resolve) => setTimeout(resolve, settleMs));
  failOnErrorScreen();
  await settleFrame();
  return "ok";
}

async function readGlassInputs(timeoutMs = 15000) {
  await parityWait(() => document.documentElement.classList.contains("has-native-glass"), "the page's has-native-glass class", timeoutMs);
  const appearance = await import("/src/features/settings/model/appearance.ts");
  const style = getComputedStyle(document.documentElement);
  return {
    appearance: appearance.getAppearance(),
    sidebarOpacity: style.getPropertyValue("--sidebar-opacity"),
    windowBackgroundOpacity: style.getPropertyValue("--window-background-opacity"),
    blur: appearance.loadSidebarBlur(),
  };
}
