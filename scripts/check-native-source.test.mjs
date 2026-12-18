import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { ALLOWLIST, BARE_LABEL_MESSAGE, COMMENT_MESSAGE, FRAMED_FIELD_MESSAGE, RADIUS_LITERAL_MESSAGE, CLICK_CURSOR_MESSAGE, FAMILY_LITERAL_MESSAGE, FONT_HOME, FORMATTER_IN_DRAW_MESSAGE, FONT_SIZE_MESSAGE, REM_STEP_MESSAGE, TYPE_SCALE_HOME, NAMED_HOME, RAW_TAB_STOP_MESSAGE, SCROLL_BOUND_MESSAGE, SCROLL_REFRESH_MESSAGE, SCROLL_UNNAMED_MESSAGE, TAB_STOP_HOMES, WINDOW_REFRESH_MESSAGE, PROVIDER_FOLDER_MESSAGE, CLICK_HELPER_MESSAGE, TIME_HOME, TIME_WORDING_MESSAGE, checkNativeSource, scanText, staleScrollEntries } from "./check-native-source.mjs";

const UI = "desktop/crates/ui/src/a.rs";
const APP = "desktop/apps/minicode/src/main.rs";
const THEME = "desktop/crates/theme/src/tokens.rs";
const DROPPED = (call) => `${call}() while drawing, which GPUI drops; call minicode_ui::redraw::redraw_next_frame`;

test("popover pickers use the shared kit unless their custom content is reasoned", () => {
  const source = 'Popover::new("hand-built-picker", anchor).child(div().children(rows))';
  const flagged = (path, text, allowlist = []) => scanText(path, text, allowlist).filter((finding) => finding.includes("shared picker kit"));
  assert.equal(flagged(APP, source).length, 1);
  assert.deepEqual(flagged(UI, source), []);
  assert.deepEqual(flagged(APP, 'picker_popover("picker", anchor)'), []);
  assert.deepEqual(flagged(APP, 'let label = "Popover::new(";'), []);
  assert.deepEqual(flagged(APP, source, [{file: APP, literal: "Popover::new(", reason: "custom multi-field confirmation form"}]), []);
  assert.equal(flagged(APP, source, [{file: APP, literal: "Popover::new(", reason: ""}]).length, 1);
});

test("a clickable div shows the pointing hand", () => {
  const flagged = (source) => scanText(APP, source).filter((finding) => finding.endsWith(CLICK_CURSOR_MESSAGE));
  for (const source of [
    "div().id(\"a\").hover(|s| s.bg(fill)).on_click(open)",
    "div().id(\"a\").when(enabled, |row| row.on_click(open))",
    "machine_bar(div().child(title), div().id(\"b\").on_click(open))",
    "let row = div().id(\"a\").on_click(open);",
  ]) {
    assert.equal(flagged(source).length, 1, source);
  }
  for (const source of [
    "div().id(\"a\").cursor_pointer().on_click(open)",
    "div().id(\"a\").on_click(open).cursor_pointer()",
    "div().id(\"a\").reachable(ring).on_click(open)",
    "div().id(\"a\").track_button(&focus).on_click(open)",
    "div().id(\"a\").button_stop().on_click(open)",
    "div().id(\"a\").cursor_pointer().when(enabled, |row| row.on_click(open))",
    "div().id(\"a\").when(enabled, |row| row.cursor_pointer().on_click(open))",
    "div().id(\"backdrop\").cursor_default().on_click(dismiss)",
    "div().id(\"field\").on_click(|_, _, cx| cx.stop_propagation())",
    "IconButton::new(\"x\", icon, size, label).on_click(open)",
    "rows.iter().map(|row| row.on_click(open))",
  ]) {
    assert.deepEqual(flagged(source), [], source);
  }
  assert.deepEqual(scanText("desktop/crates/ui/tests/press.rs", "div().id(\"a\").on_click(open)"), []);
  assert.deepEqual(scanText(APP, "#[cfg(test)]\nmod tests {\n    fn a() { div().id(\"a\").on_click(open); }\n}\n"), []);
});

test("whole-window refreshes outside the redraw module need a counted, reasoned exception", () => {
  const settings = "impl Preferences {\n    fn apply(&self, cx: &mut App) {\n        cx.set_global(self.clone());\n        cx.refresh_windows();\n    }\n}\n";
  assert.deepEqual(scanText(APP, settings), [`${APP}:4: ${WINDOW_REFRESH_MESSAGE}`]);
  const timer = "fn fade(window: &mut Window) { cx.spawn(async move |_, cx| { window.refresh(); }); }";
  assert.deepEqual(scanText(APP, timer), [`${APP}:1: ${WINDOW_REFRESH_MESSAGE}`]);
  assert.deepEqual(scanText(APP, "fn redraw() { cx.to_async().refresh(); win.refresh(); }"), Array(2).fill(`${APP}:1: ${WINDOW_REFRESH_MESSAGE}`));
  const frozen = [{file: APP, literal: "cx.refresh_windows()".slice(3), occurrence: 1, reason: "theme change repaints every window"}];
  assert.deepEqual(scanText(APP, settings, frozen), []);
  assert.equal(scanText(APP, `${settings}fn again(cx: &mut App) { cx.refresh_windows(); }\n`, frozen).length, 1);
  assert.deepEqual(scanText("desktop/crates/ui/src/redraw.rs", "pub fn redraw_next_frame(window: &Window) { window.on_next_frame(|window, _| window.refresh()); }"), []);
  assert.deepEqual(scanText(APP, "#[cfg(test)]\nmod tests {\n    fn settle(cx: &mut App) { cx.refresh_windows(); }\n}\n"), []);
  assert.deepEqual(scanText("desktop/apps/minicode/src/a_tests.rs", "fn settle(window: &mut Window) { window.refresh(); }"), []);
  assert.deepEqual(scanText(APP, "fn reload(page: &mut Page, cx: &mut App) { page.refresh(cx); }"), []);
});

test("desktop code names no provider CLI folder outside tests and reasoned exceptions", () => {
  const widget = "desktop/apps/minicode-widget/src/readings.rs";
  const read = "fn usage(home: &Path) -> String { std::fs::read_to_string(home.join(\".claude/.credentials.json\")).unwrap_or_default() }";
  assert.deepEqual(scanText(widget, read).map((finding) => finding.split(": ").slice(1).join(": ")), [PROVIDER_FOLDER_MESSAGE]);
  for (const folder of [".codex", ".claude.json", ".gemini/antigravity-cli", ".pi/agent", ".config/opencode/opencode.json", ".local/share/opencode"]) {
    assert.equal(scanText(widget, `const ROOT: &str = "${folder}";`).length, 1, folder);
  }
  assert.deepEqual(scanText(widget, 'const ROOT: &str = ".claudeignore";'), []);
  assert.deepEqual(scanText(widget, 'const ROOT: &str = ".cargo/bin";'), []);
  assert.deepEqual(scanText("desktop/apps/minicode-widget/src/readings_tests.rs", read), []);
  assert.deepEqual(scanText(widget, read, [{file: widget, literal: ".claude/.credentials.json", reason: "test input"}]), []);
});

test("tests click through the shared settled helper, not a local click helper", () => {
  const path = "desktop/apps/minibot/tests/accounts.rs";
  const local = "fn click(cx: &mut VisualTestContext, id: &'static str) {\n    let at = cx.debug_bounds(id).unwrap();\n    cx.simulate_click(at.center(), Modifiers::none());\n}\n";
  assert.deepEqual(scanText(path, local), [`${path}:1: ${CLICK_HELPER_MESSAGE}`]);
  assert.deepEqual(scanText(path, local.replace("fn click", "fn click_drawn")), [`${path}:1: ${CLICK_HELPER_MESSAGE}`]);
  assert.deepEqual(scanText(path, "fn click(cx: &mut VisualTestContext) { settled::click(cx, ID); }"), []);
  assert.deepEqual(scanText(path, "use minicode_ui::settled::click;\nfn dismiss(cx: &mut VisualTestContext) { click(cx, \"dismiss\"); }\n"), []);
  assert.deepEqual(scanText(path, "fn clicking_dismiss_closes_the_notice() {}\n"), []);
  assert.deepEqual(scanText("desktop/crates/ui/src/settled.rs", local), []);
  const frozen = [{file: path, literal: "fn click", occurrence: 1, reason: "frozen"}];
  assert.deepEqual(scanText(path, local, frozen), []);
  assert.equal(scanText(path, `${local}mod more { ${local} }\n`, frozen).length, 1);
});

test("native thread sleeps require a counted, reasoned baseline exception", () => {
  const path = "desktop/apps/minicode/src/workspace/flow/mock/inbox_activity.rs";
  const source = "std::thread::sleep(POLL);";
  assert.ok(scanText(path, source).some((finding) => finding.includes("thread sleep")));
  const baseline = [{file: path, literal: "std::thread::sleep(POLL)", occurrence: 1, reason: "waits on a real mock socket"}];
  assert.deepEqual(scanText(path, source, baseline), []);
  assert.equal(scanText(path, `${source}\n${source}`, baseline).length, 1);
  assert.equal(scanText(path, "std::thread::sleep(OTHER);", baseline).length, 1);
  assert.equal(scanText(UI, source, baseline).length, 1);
  assert.deepEqual(scanText(path, 'let text = "std::thread::sleep(POLL)";', []), []);
});

test("untrusted images cannot bypass the restricted shared decoder", () => {
  for (const source of [
    "gpui::Image::from_bytes(format, bytes)",
    "Image { format, bytes, id: 0 }",
    "gpui::Image { bytes, format, id: 0 }",
    "Image { id: 0, format, bytes }",
    "gpui::ImageSource::from(SharedUri::from(url))",
    "ImageSource::Resource(resource)",
    "img(SharedUri::from(url))",
    "img(url)",
    "gpui::img(std::path::PathBuf::from(path))",
    "image.to_image_data(cx.svg_renderer())",
  ]) {
    assert.ok(scanText(APP, source).some((finding) => finding.includes("restricted image decoder")), source);
  }
  assert.deepEqual(scanText(APP, "decoded_img(image.image.clone())"), []);
  assert.deepEqual(scanText(APP, "resource_img(Resource::Uri(url))"), []);
  assert.deepEqual(scanText(APP, 'let label = "Image::from_bytes(format, bytes)";'), []);
  assert.deepEqual(scanText("desktop/crates/ui/src/photos.rs", "Image::from_bytes(format, bytes)"), []);
  const trusted = [{file: APP, literal: "img(BUNDLED)", reason: "checked-in SVG asset"}];
  assert.deepEqual(scanText(APP, "img(BUNDLED)", trusted), []);
  assert.ok(scanText(UI, "img(BUNDLED)", trusted).length);
});

const RED = [
  ["line comment", UI, "fn a() {}\n// x\n", `${UI}:2: ${COMMENT_MESSAGE}`],
  ["doc comment", UI, "/// Docs.\nfn a() {}\n", `${UI}:1: ${COMMENT_MESSAGE}`],
  ["inner doc comment", UI, "//! Crate docs.\n", `${UI}:1: ${COMMENT_MESSAGE}`],
  ["block comment", UI, "fn a() {\n    let x = 1; /* why */\n}\n", `${UI}:2: ${COMMENT_MESSAGE}`],
  ["trailing comment after a string", UI, 'let a = "x"; // y\n', `${UI}:1: ${COMMENT_MESSAGE}`],
  ["comment after a char quote", UI, "let q = '\"'; // y\n", `${UI}:1: ${COMMENT_MESSAGE}`],
  ["doc attribute", UI, 'fn a() {}\n#[doc = "Docs."]\nfn b() {}\n', `${UI}:2: ${COMMENT_MESSAGE}`],
  ["inner doc attribute with a raw string", UI, '#![doc = r#"Crate "docs"."#]\n', `${UI}:1: ${COMMENT_MESSAGE}`],
  ["hex rgba in an app crate", APP, "let c = rgba(0x000000aa);\n", `${APP}:1: colour literal rgba(`],
  ["hex rgb", UI, "div().bg(rgb(0x161616))\n", `${UI}:1: colour literal rgb(`],
  ["hsla call", UI, "let c = gpui::hsla(0.5, 0.2, 0.1, 1.);\n", `${UI}:1: colour literal hsla(`],
  ["hex string", UI, 'let c = "#7c3aed";\n', `${UI}:1: colour literal "#7c3aed"`],
  ["short hex string", APP, 'parse("#fff")\n', `${APP}:1: colour literal "#fff"`],
  ["a refresh in prepaint", UI, "fn prepaint(&mut self, window: &mut Window) {\n    if moved {\n        window.refresh();\n    }\n}\n", `${UI}:3: ${DROPPED("refresh")}`],
  ["a refresh in a canvas paint closure", UI, "canvas(|_, _, _| {}, move |bounds, (), window, cx| {\n    if changed { window.refresh(); }\n})\n", `${UI}:2: ${DROPPED("refresh")}`],
  ["a notify in render", APP, "fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {\n    cx.notify();\n    div()\n}\n", `${APP}:2: ${DROPPED("notify")}`],
  ["a label without a role, as the access picker trigger had", APP, 'div().id("access-picker").aria_label(runtime_mode_label(value))\n', `${APP}:1: ${BARE_LABEL_MESSAGE}`],
  ["a label beside a separate role", UI, "div().id(\"x\").role(Role::Button)\n    .aria_label(name)\n", `${UI}:2: ${BARE_LABEL_MESSAGE}`],
  ["a raw element tab stop, as the kit toggle had", UI, "toggle.focusable()\n    .tab_stop(true)\n", `${UI}:2: ${RAW_TAB_STOP_MESSAGE}`],
  ["a raw tab index, as palette rows had", APP, "div().id(\"row\").tab_index(0)\n", `${APP}:1: ${RAW_TAB_STOP_MESSAGE}`],
  ["a raw tab-stop handle, as the viewer close button had", UI, "let focus = cx.focus_handle().tab_stop(true);\n", `${UI}:1: ${RAW_TAB_STOP_MESSAGE}`],
  ["a notify in a canvas closure without braces", UI, "canvas(move |_, _, cx| cx.notify(view), |_, _, _, _| {})\n", `${UI}:1: ${DROPPED("notify")}`],
  ["the generic monospace family, as the notes view had", APP, 'div().font_family("monospace")\n', `${APP}:1: ${FAMILY_LITERAL_MESSAGE}`],
  ["a family constant, as MONO_FAMILY was", APP, 'pub const MONO_FAMILY: &str = "Menlo";\n', `${APP}:1: ${FAMILY_LITERAL_MESSAGE}`],
  ["any literal family in a font call", UI, 'let f = gpui::font( "Helvetica");\n', `${UI}:1: ${FAMILY_LITERAL_MESSAGE}`],
  ["a mono family handed to a look", APP, 'MarkdownLook::minicode(theme, "monospace")\n', `${APP}:1: ${FAMILY_LITERAL_MESSAGE}`],
  ["a literal pixel font size, as 348 call sites had", APP, "div().text_size(px(12.))\n", `${APP}:1: ${FONT_SIZE_MESSAGE}`],
  ["a literal size through gpui's path", UI, "row.text_size(gpui::px(12.5))\n", `${UI}:1: ${FONT_SIZE_MESSAGE}`],
  ["a size constant typed as pixels, as menu items had", UI, "const ITEM_TEXT: Pixels = px(12.5);\nrow.text_size(ITEM_TEXT)\n", `${UI}:2: ${FONT_SIZE_MESSAGE}`],
  ["an f32 size constant wrapped at the call", APP, "const META: f32 = 11.;\ndiv().text_size(px(META))\n", `${APP}:2: ${FONT_SIZE_MESSAGE}`],
  ["a size chosen between two literals", APP, "div().text_size(px(if panel { 18. } else { 20. }))\n", `${APP}:1: ${FONT_SIZE_MESSAGE}`],
  ["a size derived in pixels instead of with TextStep::em", APP, "div().text_size(px(BIG / 2.))\n", `${APP}:1: ${FONT_SIZE_MESSAGE}`],
  ["a markdown crate literal", "desktop/crates/markdown/src/a.rs", "div().text_size(px(14.))\n", `desktop/crates/markdown/src/a.rs:1: ${FONT_SIZE_MESSAGE}`],
  ["an editor crate literal", "desktop/crates/editor/src/element/render.rs", "div().text_size(px(13.))\n", `desktop/crates/editor/src/element/render.rs:1: ${FONT_SIZE_MESSAGE}`],
  ["GPUI's rem step, whose line height is not Tailwind's", UI, "div().text_xs()\n", `${UI}:1: ${REM_STEP_MESSAGE}`],
];

const GREEN = [
  ["a named control", APP, 'div().id("send").named(Role::Button, "Send")\n'],
  ["the kit helper that sets both", NAMED_HOME, "self.role(role).aria_label(label)\n"],
  ...TAB_STOP_HOMES.map((home) => [`a tab stop in ${home}`, home, "let focus = cx.focus_handle().tab_stop(true);\n"]),
  ["a tab stop turned off", UI, "div().tab_stop(false)\n"],
  ["the family stacks in the font module", FONT_HOME, 'pub const MONO_FAMILIES: [&str; 2] = ["SF Mono", "Menlo"];\nfn f() -> Font { font("Menlo") }\n'],
  ["a family a test registers", "desktop/crates/ui/tests/text_fit.rs", 'div().font(font("Inter"))\n'],
  ["a family in an inline test module", APP, 'fn a() {}\n#[cfg(test)]\nmod tests {\n    fn look() { MarkdownLook::minicode(theme, "Menlo"); }\n}\n'],
  ["a family in a tests.rs module file", "desktop/apps/minicode/src/composer/queued/tests.rs", 'let look = font("Menlo");\n'],
  ["a CSS font stack for a web page", APP, 'const FONT_MONO: &str = "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace";\n'],
  ["a family taken from the font module", APP, "div().font_family(mono_family(cx))\n"],
  ["a step from the type scale", APP, "div().text_step(PX_12)\n"],
  ["a look's size forwarded as pixels", UI, "div().text_size(look.code_size)\n"],
  ["a size computed at run time, as the fluid big number is", APP, "div().text_size(px(big * DIM_SHARE))\n"],
  ["the scale's own text_size", TYPE_SCALE_HOME, "self.text_size(step.px())\n"],
  ["a literal size in a test file", "desktop/crates/ui/tests/text_fit.rs", "div().text_size(px(14.))\n"],
  ["a literal size in an inline test module", APP, "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn f() { div().text_size(px(13.)); }\n}\n"],
  ["a configurable editor metric", "desktop/crates/editor/src/element/render.rs", "div().text_size(self.look.font_size)\n"],
  ["a kit button stop", APP, 'div().id("send").button_stop()\n'],
  ["a label word inside a string", APP, 'let hint = ".aria_label(";\n'],
  ["the same colour inside the theme crate", THEME, "pub const SCRIM: Rgba = rgba(0x000000aa);\n"],
  ["hex string inside the theme crate", THEME, 'const WORKING: &str = "#459bf7";\n'],
  ["allow attribute with a reason", UI, '#[allow(dead_code, reason = "x")]\nfn a() {}\n'],
  ["inner attribute", UI, "#![deny(missing_docs)]\n"],
  ["shebang-like attribute and a URL in a string", APP, 'const URL: &str = "http://127.0.0.1/ws";\n'],
  ["raw string holding comment markers", UI, 'let s = r#"// not a comment /* nor this */"#;\n'],
  ["a string holding a doc attribute", UI, 'let s = "#[doc = \\"x\\"]";\n'],
  ["a raw string holding a doc attribute", UI, 'let s = r#"#[doc = "x"]"#;\n'],
  ["a doc attribute without prose", UI, "#[doc(hidden)]\nfn a() {}\n"],
  ["byte string holding a slash pair", UI, 'let s = b"a//b";\n'],
  ["escaped quote inside a string", UI, 'let s = "a\\"// b";\n'],
  ["lifetimes", UI, "fn a<'a>(x: &'a str) -> &'a str { x }\n"],
  ["colour function names inside strings", "desktop/crates/vectors/tests/vectors.rs", 'let body = text.strip_prefix("rgba(");\n'],
  ["hex digits that are not a colour string", UI, 'let id = "#12345678901";\n'],
  ["integer literal outside a colour call", UI, "const MASK: u32 = 0x00ff00ff;\n"],
  ["a refresh in a listener a canvas registers", UI, "canvas(|_, _, _| {}, move |b, (), window, cx| {\n    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, _| {\n        cx.notify();\n    });\n})\n"],
  ["a handler closure render stores for later", UI, "fn render(&mut self, cx: &mut Context<Self>) -> impl IntoElement {\n    let mover = move |window: &mut Window| {\n        cx.notify();\n    };\n    div().on_action(move |_: &Next, window, _| mover(window))\n}\n"],
  ["the next-frame helper in prepaint", UI, "fn prepaint(&mut self, window: &mut Window) {\n    redraw_next_frame(window);\n}\n"],
  ["a refresh in an event method", UI, "fn select(&mut self, window: &mut Window) {\n    cx.notify();\n}\n"],
  ["a notify in a listener render builds", APP, "fn render(&mut self, cx: &mut Context<Self>) -> impl IntoElement {\n    div().cursor_pointer().on_click(cx.listener(|this, _, _, cx| { this.open = true; cx.notify(); }))\n}\n"],
];

test("list scroll callbacks register only through the deferred helper", () => {
  const message = "raw ListState scroll callback runs with its state mutably borrowed; register through minicode_ui::list::after_scroll, which defers the callback until dispatch releases the state";
  for (const code of [
    "state.set_scroll_handler(move |_, _, cx| owner.update(cx, |view, cx| view.scrolled(cx)));\n",
    "ListState::set_scroll_handler(&state, callback);\n",
  ]) {
    assert.deepEqual(scanText(APP, code), [`${APP}:1: ${message}`]);
  }
  assert.deepEqual(scanText("desktop/crates/ui/src/list.rs", "state.set_scroll_handler(callback);\n"), []);
  assert.deepEqual(scanText(APP, "after_scroll(&state, callback);\n"), []);
  assert.deepEqual(scanText(APP, 'let label = "set_scroll_handler(callback)";\n'), []);
});

test("a scroll or wheel handler never refreshes the window", () => {
  const flagged = (source) => scanText(APP, source).filter((finding) => finding.endsWith(SCROLL_REFRESH_MESSAGE));
  for (const source of [
    "div().on_scroll_wheel(move |event, window, cx| {\n    if live_wheel(&handle, &following, delta) {\n        window.refresh();\n        cx.stop_propagation();\n    }\n})",
    "after_scroll(&state, move |_, window, cx| window.refresh());",
    "state.set_scroll_handler(move |_, _, cx| cx.refresh_windows());",
  ]) {
    assert.equal(flagged(source).length, 1, source);
  }
  for (const source of [
    "div().on_scroll_wheel(move |_, _, cx| cx.notify(owner))",
    "div().on_key_down(move |_, window, _| window.refresh())",
    "div().on_scroll_wheel(move |_, _, cx| workspace.refresh_rail(cx))",
    "after_scroll(&state, callback);\nwindow.refresh();",
  ]) {
    assert.deepEqual(flagged(source), [], source);
  }
});

test("no date formatter is built while drawing", () => {
  const flagged = (source, path = APP) => scanText(path, source).filter((finding) => finding.endsWith(FORMATTER_IN_DRAW_MESSAGE));
  for (const source of [
    "pub fn status(login: &LoginView, now: i64) -> Stateful<Div> {\n    let text = SystemDateText::new(None);\n    div().id(\"s\").child(when(now, &text))\n}",
    "fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {\n    let text = minicode_platform::date::SystemDateText::new(None);\n    div()\n}",
    "pub(super) fn dialog_view(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {\n    Some(div().child(day_time(at, &SystemDateText::new(None))))\n}",
    "fn group(&self) -> AnyElement {\n    rows.iter().map(|row| label(row, &SystemDateText::new(None))).collect()\n}",
  ]) {
    assert.equal(flagged(source).length, 1, source);
  }
  for (const source of [
    "pub fn new(cx: &mut Context<Self>) -> Self {\n    Self { dates: SystemDateText::new(None) }\n}",
    "fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {\n    let text = system_dates();\n    div()\n}",
    "fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {\n    div().on_click(cx.listener(|this, _, _, _| this.dates = SystemDateText::new(None)))\n}",
    "#[cfg(test)]\nmod tests {\n    fn render(&mut self) -> impl IntoElement { SystemDateText::new(Some(\"en-US\")) }\n}",
  ]) {
    assert.deepEqual(flagged(source), [], source);
  }
  assert.deepEqual(flagged("fn render(&mut self) -> impl IntoElement { SystemDateText::new(None) }", "desktop/apps/minicode/src/a_tests.rs"), []);
});

test("a scroll allowlist entry that matches no container in its file is stale", () => {
  const texts = new Map([[APP, "fn a() {\n    div().id(\"notes-list\").overflow_y_scroll().children(rows);\n}\n"]]);
  const live = { file: APP, scroll: "notes-list", reason: "virtualize: notes list onto RowList" };
  const gone = { file: APP, scroll: "note-detail", reason: "bounded: one note" };
  const moved = { file: UI, scroll: "notes-list", reason: "bounded: one note" };
  const literal = { file: APP, literal: "rgb(0x000000)", reason: "a colour, not a scroller" };
  assert.deepEqual(staleScrollEntries(texts, [live, gone, moved, literal]), [gone, moved]);
});

test("every app scroll container names its content bound in its own allowlist entry", () => {
  const scroll = (source, allowlist = []) => scanText(APP, source, allowlist)
    .filter((finding) => finding.endsWith(SCROLL_BOUND_MESSAGE) || finding.endsWith(SCROLL_UNNAMED_MESSAGE));
  const two = "fn a() {\n    div().id(\"notes-list\").overflow_y_scroll().children(rows);\n    div().id(\"note-detail\").overflow_y_scroll().child(body);\n}\n";
  assert.deepEqual(scroll(two), [`${APP}:2: ${SCROLL_BOUND_MESSAGE}`, `${APP}:3: ${SCROLL_BOUND_MESSAGE}`]);
  const list = { file: APP, scroll: "notes-list", reason: "virtualize: notes list onto RowList" };
  assert.deepEqual(scroll(two, [list]), [`${APP}:3: ${SCROLL_BOUND_MESSAGE}`], "one entry covers one container");
  const detail = { file: APP, scroll: "note-detail", reason: "bounded: one note" };
  assert.deepEqual(scroll(two, [list, detail]), []);
  assert.deepEqual(scroll(two, [{ ...list, file: UI }, detail]).length, 1, "an entry belongs to its file");
  assert.deepEqual(scroll("div().id(SharedString::from(selector.clone())).max_h(h).overflow_y_scroll()", [{ file: APP, scroll: "SharedString::from(selector.clone())", reason: "bounded: a phase's steps" }]), []);
  assert.deepEqual(scroll("div().id(\"a\").when(open, |d| d.overflow_scroll())", [{ file: APP, scroll: "a", reason: "bounded: one image" }]), [], "a builder closure belongs to its chain");
  assert.deepEqual(scroll("div().id(\"files\").when(expanded, |list| {\n    list.max_h(px(256.)).overflow_y_scroll()\n})", [{ file: APP, scroll: "files", reason: "bounded: one session's changed files" }]), [], "a block closure belongs to its chain");
  assert.deepEqual(scroll("div().child(div().id(\"inner\")).overflow_y_scroll()"), [`${APP}:1: ${SCROLL_UNNAMED_MESSAGE}`], "a child's id is not the container's");
  assert.deepEqual(scroll("base.overflow_y_scroll()"), [`${APP}:1: ${SCROLL_UNNAMED_MESSAGE}`]);
  assert.deepEqual(scanText("desktop/crates/ui/src/list.rs", "div().id(\"x\").overflow_y_scroll()"), [], "the kit owns its scrollers");
  assert.deepEqual(scanText("desktop/apps/minicode/src/a_tests.rs", "div().id(\"x\").overflow_y_scroll()"), [], "test sources");
  assert.deepEqual(scroll("div().id(\"x\").overflow_x_scroll()"), [], "horizontal strips are bounded by one row");
});

for (const [name, path, text, expected] of RED) {
  test(`rejects ${name}`, () => {
    assert.deepEqual(scanText(path, text), [expected]);
  });
}

for (const [name, path, text] of GREEN) {
  test(`accepts ${name}`, () => {
    assert.deepEqual(scanText(path, text), []);
  });
}

test("an allowlisted colour passes in its own file and still fails in any other", () => {
  const allowlist = [
    { file: APP, literal: "#A1B2C3", reason: "user-entered custom folder colour, test input" },
    { file: APP, literal: "rgb(", reason: "user-entered custom folder colour, test input" },
  ];
  const text = 'let next = set("#A1B2C3");\nlet c = rgb(0xa1b2c3);\n';
  assert.deepEqual(scanText(APP, text, allowlist), []);
  assert.deepEqual(scanText(UI, text, allowlist), [`${UI}:1: colour literal "#A1B2C3"`, `${UI}:2: colour literal rgb(`]);
  assert.deepEqual(scanText(APP, 'let c = "#a1b2c3";\n', allowlist), [`${APP}:1: colour literal "#a1b2c3"`]);
});

test("the checked-in allowlist gives every entry a file, a literal and a reason", () => {
  assert.ok(ALLOWLIST.length > 0);
  for (const entry of ALLOWLIST) {
    assert.ok(entry.file.startsWith("desktop/"), entry.file);
    assert.ok((entry.literal || entry.scroll) && entry.reason.trim(), JSON.stringify(entry));
    if (entry.scroll) assert.match(entry.reason, /^(?:bounded|virtualize): \S/, JSON.stringify(entry));
  }
});

test("scans crates and apps, skips vendor and target", () => {
  const root = mkdtempSync(join(tmpdir(), "native-source-"));
  try {
    const plant = (path, text) => {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), text);
    };
    plant(UI, "fn a() {}\n// x\n");
    plant("desktop/apps/minibot/src/main.rs", "fn main() { let c = rgba(0x000000aa); }\n");
    plant("desktop/vendor/gpui-pre/src/a.rs", "// vendored code keeps its comments\n");
    plant("desktop/crates/ui/target/debug/build/out.rs", "// generated\n");
    plant(THEME, "pub const SCRIM: u32 = 0x000000aa;\nfn s() -> Rgba { rgba(SCRIM) }\n");
    const { files, findings } = checkNativeSource(root, []);
    assert.equal(files, 3);
    assert.deepEqual(findings, [`${UI}:2: ${COMMENT_MESSAGE}`, "desktop/apps/minibot/src/main.rs:1: colour literal rgba("]);
    const stale = ["window.refresh()", "fn click_drawn", ".codex"].map(literal => ({ file: APP, literal, occurrence: 1, reason: "deleted file" }));
    assert.equal(checkNativeSource(root, stale).findings.filter(message => message.includes("stale")).length, 3);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a new 1001-line native source fails, including outside apps and crates", () => {
  const root = mkdtempSync(join(tmpdir(), "native-line-limit-"));
  const file = "desktop/packaging/src/new.rs";
  try {
    for (const area of ["crates/example", "apps/example"]) {
      mkdirSync(join(root, "desktop", area, "src"), { recursive: true });
      writeFileSync(join(root, "desktop", area, "src/lib.rs"), "fn example() {}\n");
    }
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), "\n".repeat(1000) + "pub const ANSWER: u32 = 42;\n");
    assert.deepEqual(checkNativeSource(root, []).findings, [`${file}:1001: 1001 lines exceeds the 1000-line limit; split this file`]);
    writeFileSync(join(root, file), "\n".repeat(999) + "pub const ANSWER: u32 = 42;\n");
    assert.deepEqual(checkNativeSource(root, []).findings, []);
    writeFileSync(join(root, file), "\n".repeat(1000) + "pub const ANSWER: u32 = 42;");
    assert.deepEqual(checkNativeSource(root, []).findings, [`${file}:1001: 1001 lines exceeds the 1000-line limit; split this file`]);
    mkdirSync(join(root, "desktop/vendor/example"), { recursive: true });
    writeFileSync(join(root, "desktop/vendor/example/large.rs"), "\n".repeat(1001));
    writeFileSync(join(root, file), "");
    assert.deepEqual(checkNativeSource(root, []).findings, []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("missing or empty desktop source roots cannot report clean coverage", () => {
  const root = mkdtempSync(join(tmpdir(), "desktop-source-coverage-"));
  try {
    assert.ok(checkNativeSource(root, []).findings.some(line => line.includes("missing root desktop/crates")));
    for (const area of ["crates", "apps"]) mkdirSync(join(root, "desktop", area), { recursive: true });
    assert.ok(checkNativeSource(root, []).findings.some(line => line.includes("no Rust source in desktop/apps")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a Field drawn inside a hand-made frame fails; TextInput and plain layout pass", () => {
  const flagged = (source, path = APP) => scanText(path, source).filter((finding) => finding.endsWith(FRAMED_FIELD_MESSAGE));
  const owner = "struct Page {\n    url: Entity<Field>,\n    title: String,\n}\n";
  for (const source of [
    `${owner}fn a(&self) { div().h(px(28.)).px_2().border_1().border_color(c).child(self.url.clone()) }`,
    `${owner}fn a(&self) { div().rounded(r).bg(fill).child(div().flex_1().child(self.url.clone())) }`,
    "fn a(cx: &mut App) { let field = cx.new(|cx| Field::new(FieldKind::SingleLine, cx)); div().bg(fill).child(field) }",
  ]) {
    assert.equal(flagged(source).length, 1, source);
  }
  for (const source of [
    `${owner}fn a(&self) { TextInput::new("url", self.url.clone(), look).width(px(208.)) }`,
    `${owner}fn a(&self) { div().flex_1().min_w_0().child(self.url.clone()) }`,
    `${owner}fn a(&self) { div().rounded(r).bg(fill).child(self.title.clone()) }`,
    "struct Row {\n    url: String,\n}\nfn a(&self) { div().bg(fill).child(self.url.clone()) }",
    "fn a(cx: &mut App) { let field = cx.new(|cx| Field::new(FieldKind::SingleLine, cx)); }\nfn b() { div().bg(fill).child(field) }",
  ]) {
    assert.deepEqual(flagged(source), [], source);
  }
  const frame = `${owner}fn a(&self) { div().border_1().child(self.url.clone()) }`;
  assert.deepEqual(flagged(frame, "desktop/crates/ui/src/input.rs"), [], "the kit owns the frame");
  const members = new Map([["Page", ["url"]]]);
  const elsewhere = "impl Render for Page { fn render(&mut self) { div().bg(fill).child(self.url.clone()) } }";
  assert.equal(scanText(APP, elsewhere, ALLOWLIST, members).filter((finding) => finding.endsWith(FRAMED_FIELD_MESSAGE)).length, 1, "a struct declared in another file of the crate");
  const allowed = [{ file: APP, literal: ".child(self.url.clone())", reason: "composer" }];
  assert.deepEqual(scanText(APP, frame, allowed).filter((finding) => finding.endsWith(FRAMED_FIELD_MESSAGE)), []);
});

test("a surface radius from a literal fails; tokens, pills and glyph radii pass", () => {
  const flagged = (source, path = APP) => scanText(path, source).filter((finding) => finding.endsWith(RADIUS_LITERAL_MESSAGE));
  for (const source of [
    "div().rounded(px(999.))",
    "div().rounded_bl(px(6.))",
    "const FULL_RADIUS: f32 = 999.;\nfn a() { div().rounded(px(FULL_RADIUS)) }",
    "div().rounded(px(UNKNOWN))",
  ]) {
    assert.equal(flagged(source).length, 1, source);
  }
  for (const source of [
    "div().rounded(RADIUS_DESKTOP.sm)",
    "div().rounded(t.r_tail)",
    "div().rounded_full()",
    "div().rounded_t(px(0.))",
    "const STOP_RADIUS: f32 = 1.5;\nfn a() { div().rounded(px(STOP_RADIUS)) }",
  ]) {
    assert.deepEqual(flagged(source), [], source);
  }
  assert.deepEqual(flagged("div().rounded(px(999.))", THEME), [], "the theme defines the scale");
  assert.deepEqual(flagged("div().rounded(px(999.))", "desktop/crates/ui/tests/a.rs"), [], "test fixtures");
});

test("a screen that words a time itself fails; the time module, tests and reasoned literals pass", () => {
  const flagged = (path, source, allowlist = []) => scanText(path, source, allowlist).filter((finding) => finding.endsWith(TIME_WORDING_MESSAGE));
  for (const source of [
    'format!("Updated {minutes}m ago")',
    '"Just now".to_owned()',
    'format!("{} h ago", hours)',
    'text.date(day, false)',
    'dates.weekday(day, true)',
  ]) {
    assert.equal(flagged(APP, source).length, 1, source);
  }
  for (const source of [
    "at.date()",
    "self.date(event.at, cx)",
    '"Agora"',
    "format_ago(at, now, AgoStyle::Compact, &tz, &*text)",
    'format!("Updated {ago}")',
  ]) {
    assert.deepEqual(flagged(APP, source), [], source);
  }
  assert.deepEqual(flagged(TIME_HOME, '"just now"'), [], "the time module words times");
  assert.deepEqual(flagged("desktop/apps/minicode/src/usage_footer/tests.rs", '"5m ago"'), [], "test files");
  assert.deepEqual(flagged(APP, '#[cfg(test)]\nmod tests {\n    fn a() { assert_eq!(x, "5m ago"); }\n}\n'), [], "test modules");
  assert.deepEqual(flagged(APP, '"{count} ago"', [{file: APP, literal: "{count} ago", reason: "reported elsewhere"}]), []);
  assert.deepEqual(flagged(APP, "text.date(day, false)", [{file: APP, literal: "text.date(day,false)", reason: "reported elsewhere"}]), []);
});

test("a doc attribute ends at its own bracket, and its frozen copies pass while a new one fails", () => {
  const source = '#[doc = "a ] b"]\nfn a() {}\nlet c = rgb(0x161616);\n';
  assert.deepEqual(scanText(UI, source), [`${UI}:1: ${COMMENT_MESSAGE}`, `${UI}:3: colour literal rgb(`]);
  const frozen = [{ line: 1, signature: createHash("sha256").update('#[doc = "a ] b"]').digest("hex") }];
  assert.deepEqual(scanText(UI, '#[doc = "a ] b"]\nfn a() {}\n', [], new Map(), new Map(), frozen), []);
  assert.deepEqual(scanText(UI, '#[doc = "a ] b"]\n#[doc = "a ] b"]\nfn a() {}\n', [], new Map(), new Map(), frozen), [`${UI}:2: ${COMMENT_MESSAGE}`]);
  assert.deepEqual(scanText(UI, '#[doc = "changed"]\nfn a() {}\n', [], new Map(), new Map(), frozen), [`${UI}:1: ${COMMENT_MESSAGE}`]);
});
