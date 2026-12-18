import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { WIDGET, quitWithin, widgetPlan, workspaceVersion } from "./install-widget.mjs";

const signing = plan => plan.build.find(([program, args]) => program === "/usr/bin/codesign" && args.includes("--sign"))[1];

test("the widget is signed with the owner's identity under the hardened runtime, and ad hoc only without one", () => {
  const owned = widgetPlan({ home: "/Users/someone", identity: "Apple Development: Someone (TEAM)", version: "1.2.3" });
  assert.deepEqual(signing(owned).slice(0, 5), ["--force", "--options", "runtime", "--sign", "Apple Development: Someone (TEAM)"]);
  assert.equal(owned.adHoc, false);
  assert.equal(owned.installed, "/Users/someone/Applications/Minicode Widget.app");
  for (const identity of [undefined, "-"]) {
    const plan = widgetPlan({ home: "/Users/someone", identity, version: "1.2.3" });
    assert.equal(signing(plan)[4], "-");
    assert.equal(plan.adHoc, true);
  }
});

test("the bundle stays out of the Dock and names the executable and icon the plan copies", async () => {
  const plist = await readFile(join(WIDGET.sources, "Info.plist"), "utf8");
  assert.match(plist, /<key>LSUIElement<\/key>\s*<true\/>/);
  assert.match(plist, new RegExp(`<key>CFBundleExecutable</key>\\s*<string>${WIDGET.executable}</string>`));
  assert.match(plist, new RegExp(`<key>CFBundleIdentifier</key>\\s*<string>${WIDGET.bundleIdentifier.replaceAll(".", "\\.")}</string>`));
  assert.match(plist, /<key>CFBundleIconFile<\/key>\s*<string>icon<\/string>/);
  const copies = widgetPlan({ identity: "-", version: "1.2.3" }).build.filter(([program]) => program === "/bin/cp").map(([, args]) => args[1]);
  assert.ok(copies.some(path => path.endsWith(`Contents/MacOS/${WIDGET.executable}`)), copies.join("\n"));
  assert.ok(copies.some(path => path.endsWith("Contents/Resources/icon.icns")), copies.join("\n"));
});

test("the bundle version comes from the desktop workspace and a manifest without one is refused", async () => {
  assert.match(await workspaceVersion(), /^\d+\.\d+\.\d+/);
  const scratch = await mkdtemp(join(tmpdir(), "widget-version-"));
  try {
    const manifest = join(scratch, "Cargo.toml");
    await writeFile(manifest, "[workspace]\nmembers = []\n[package]\nversion = \"9.9.9\"\n");
    await assert.rejects(workspaceVersion(manifest), /names no \[workspace\.package\] version/);
    await writeFile(manifest, "[workspace.package]\nversion = \"4.5.6\"\nedition = \"2024\"\n");
    assert.equal(await workspaceVersion(manifest), "4.5.6");
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
});

test("the installer waits for a quitting widget and names the deadline when it never quits", async () => {
  const counts = [1, 1, 0];
  await quitWithin(async () => counts.shift(), { deadline: 1_000, every: 1 });
  assert.deepEqual(counts, []);
  await assert.rejects(
    quitWithin(async () => 2, { deadline: 5, every: 1 }),
    /still running 5 ms after Quit \(2 running\)/,
  );
});
