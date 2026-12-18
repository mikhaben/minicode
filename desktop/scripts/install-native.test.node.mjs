import assert from 'node:assert/strict';
import { spawnSync, execFileSync } from 'node:child_process';
import { mkdir, mkdtemp, readdir, rm, writeFile, readFile, cp, rename, chmod } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { nativeApp } from './package-macos.mjs';
import { checkAppIdentity, DESKTOP_APPS } from './app-identity.mjs';
import { createHash } from 'node:crypto';
import { readAppDescriptor } from './app-identity.mjs';
import { downloadAppRelease, installApp, runningAppsScript } from './install.mjs';

const repository = fileURLToPath(new URL('../../', import.meta.url));

test('the installer rejects the retired preview switch at its shared boundary', async () => {
  await assert.rejects(installApp(repository, await nativeApp('minicode', 'release'), ['--native', '--dry-run']), /Unknown argument: --native/);
});
test('the running-app check matches only the chosen GUI by bundle id and executable', async () => {
  for (const key of ['minicode', 'minibot']) {
    const preview = await nativeApp(key, 'preview');
    const script = runningAppsScript(preview, 'count');
    assert.ok(script.includes(`runningApplicationsWithBundleIdentifier($(${JSON.stringify(preview.bundleIdentifier)}))`), script);
    assert.ok(script.includes(`!== ${JSON.stringify(preview.executable)}`), script);
    assert.ok(!script.includes(JSON.stringify(DESKTOP_APPS[key].bundleIdentifier)), 'never the release app');
  }
});

test('a preview app signed like its helper passes the identity check, and one signed as the release app does not', async t => {
  const preview = await nativeApp('minicode', 'preview');
  const clauses = ' and anchor apple generic and certificate leaf[subject.OU] = "SYNTHETIC-TEAM"';
  const root = await mkdtemp(join(tmpdir(), 'native-identity-')); t.after(() => rm(root, { recursive: true, force: true }));
  const app = join(root, `${preview.productName}.app`), payload = join(app, 'Contents/Resources/host-payload/darwin-arm64');
  await mkdir(payload, { recursive: true });
  for (const name of ['minicode-host', 'Info.plist', 'CodeResources']) await writeFile(join(payload, name), name);
  const signedAs = identifier => args => ({ status: 0, stderr: '', stdout: args[0] === '--verify' ? '' : `designated => identifier "${args.at(-1) === app ? identifier : 'com.minicode.desktop'}"${clauses}` });
  await checkAppIdentity(app, { clientIdentifier: preview.bundleIdentifier, requireSigned: true, run: signedAs(preview.bundleIdentifier) });
  await assert.rejects(checkAppIdentity(app, { clientIdentifier: preview.bundleIdentifier, run: signedAs('com.minicode.desktop') }));
});

const nativeInstall = (home, args, envFile) => spawnSync(process.execPath, [
  ...(envFile ? [`--env-file=${envFile}`] : []), join(repository, "desktop/scripts/install-app.mjs"), ...args,
], {
  cwd: home, encoding: "utf8", timeout: 10_000,
  env: { PATH: "/usr/bin:/bin", HOME: home, MINICODE_GH_BINARY: "/synthetic/never-run-gh", MINICODE_RELEASE_REPO: "example/project" },
});

test("the native CLI selects only release bundles and preserves previews, preferences and app data", async t => {
  const home = await mkdtemp(join(tmpdir(), "native-release-dry-"));
  t.after(() => rm(home, { recursive: true, force: true }));
  const sentinels = ["Applications/Minicode Native.app/keep", "Applications/Mini Native.app/keep",
    "Library/Preferences/com.minicode.desktop.native.plist", "Library/Preferences/com.mikeben.minibot.desktop.native.plist",
    "Library/Application Support/com.minicode.desktop/keep", "Library/Application Support/com.minicode.native/keep",
    "Library/Application Support/com.mikeben.minibot.native/keep"];
  for (const path of sentinels) { await mkdir(join(home, path, ".."), { recursive: true }); await writeFile(join(home, path), path); }
  for (const [app, name, archive] of [["minicode", "Minicode", "Minicode"], ["minibot", "Mini", "MiniBot"]]) {
    for (const extra of [[], ["--release", "v0.0.0"]]) {
      const result = nativeInstall(home, ["--app", app, ...extra, "--dry-run"]);
      assert.equal(result.status, 0, result.stderr);
      assert.ok(result.stdout.includes(`Replace ${join(home, "Applications", name + ".app")};`), result.stdout);
      const other = app === "minicode" ? "Mini" : "Minicode";
      assert.ok(!result.stdout.includes(join(home, "Applications", other + ".app")) && !result.stdout.includes("Native.app"), result.stdout);
      assert.ok(result.stdout.includes("hashes, modes and helper signature"), result.stdout);
      if (extra.length) assert.ok(result.stdout.includes(`--pattern ${archive}-darwin-arm64.zip`));
    }
  }
  assert.equal(nativeInstall(home, ["--app", "minicode", "--native", "--dry-run"]).status, 1);
  for (const path of sentinels) assert.equal(await readFile(join(home, path), "utf8"), path);
});

test("two selected apps share one packaging command instead of building the payload twice", async t => {
  const home = await mkdtemp(join(tmpdir(), "native-two-apps-"));
  t.after(() => rm(home, { recursive: true, force: true }));
  const result = nativeInstall(home, ["--app", "minicode", "--app", "minibot", "--dry-run"]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.split("\n").filter(line => line.startsWith("node ") && line.includes("package-macos.mjs")).length, 1);
  assert.match(result.stdout, /--app minicode --app minibot --identity release/);
  assert.equal(result.stdout.split("\n").filter(line => line === "Signed ad hoc: macOS will ask for this app's permissions again after each rebuild.").length, 1);
  for (const name of ["Minicode", "Mini"]) assert.ok(result.stdout.includes(`Replace ${join(home, "Applications", name + ".app")};`), result.stdout);
});

test("a private env file selects signed source packaging without printing the identity", async t => {
  const home = await mkdtemp(join(tmpdir(), "native-signing-env-"));
  t.after(() => rm(home, { recursive: true, force: true }));
  const file = join(home, ".env.local");
  const identity = "Apple Development: Synthetic Owner (TESTTEAM01)";
  await writeFile(file, `MINICODE_CODESIGN_IDENTITY="${identity}"\n`, { mode: 0o600 });
  const result = nativeInstall(home, ["--app", "minicode", "--app", "minibot", "--dry-run"], file);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /--app minicode --app minibot --identity release/);
  assert.doesNotMatch(result.stdout, /Signed ad hoc/);
  assert.ok(!result.stdout.includes(identity));
});

test("native descriptor loading refuses unknown fields and missing assets", async t => {
  const root = await mkdtemp(join(tmpdir(), "native-descriptor-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "minicode"));
  const value = JSON.parse(await readFile(join(repository, "desktop/packaging/apps/minicode/app.json"), "utf8"));
  await writeFile(join(root, "minicode/app.json"), JSON.stringify({ ...value, typo: true }));
  assert.throws(() => readAppDescriptor("minicode", root), /unknown field typo/);
  await writeFile(join(root, "minicode/app.json"), JSON.stringify({ ...value, icons: ["missing.png"] }));
  assert.throws(() => readAppDescriptor("minicode", root), /missing descriptor asset missing.png/);
});

async function stagedNative(t, app) {
  const root = await mkdtemp(join(tmpdir(), "native-install-transaction-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const descriptor = await nativeApp(app, "release");
  const bundle = join(root, "target/package", app + "-release", "bundle/macos", descriptor.bundleName + ".app");
  const payload = join(bundle, "Contents/Resources/host-payload");
  const host = join(payload, "darwin-arm64");
  await mkdir(host, { recursive: true });
  const hash = bytes => createHash("sha256").update(bytes).digest("hex");
  const manifest = { version: 1, files: {} };
  for (const [name, mode] of [["minicode-host", 0o700], ["Info.plist", 0o600], ["CodeResources", 0o600]]) {
    const bytes = Buffer.from("synthetic " + name);
    await writeFile(join(host, name), bytes, { mode });
    manifest.files["darwin-arm64/" + name] = { sha256: hash(bytes), size: bytes.length, mode };
  }
  const bytes = JSON.stringify(manifest);
  await writeFile(join(payload, "manifest.json"), bytes);
  await writeFile(join(payload, "version.json"), JSON.stringify({ buildId: hash(bytes), version: "0.1.0", stamp: { commit: "a".repeat(40), dirty: false } }));
  const installed = join(root, "Applications", descriptor.bundleName + ".app");
  await mkdir(installed, { recursive: true });
  await writeFile(join(installed, "previous"), "previous app");
  const commands = [];
  const run = async (program, args) => {
    commands.push([program, args]);
    if (program === "/usr/bin/osascript") return "0";
    if (program === "/usr/bin/ditto") await cp(args[0], args[1], { recursive: true });
    return "";
  };
  const codesign = args => ({ status: 0, stdout: args[0] === "--verify" ? "" :
    `designated => identifier "${args.at(-1).endsWith(descriptor.bundleName + ".app") ? descriptor.bundleIdentifier : "com.minicode.desktop"}" and anchor apple generic`, stderr: "" });
  return { root, descriptor, bundle, payload, installed, commands,
    options: { home: root, identity: "Synthetic Apple Development", run, codesign } };
}

test("both native install branches validate payload and signing before replacing the selected bundle", async t => {
  for (const release of [false, true]) {
    const f = await stagedNative(t, "minibot");
    const options = { ...f.options, download: async () => ({ app: f.bundle, cleanup: async () => {} }) };
    await installApp(f.root, f.descriptor, release ? ["--release", "v0.1.0"] : [], options);
    assert.equal(await readFile(join(f.installed, "Contents/Resources/host-payload/version.json"), "utf8"), await readFile(join(f.payload, "version.json"), "utf8"));
    assert.ok(f.commands.some(([program]) => program === "/usr/bin/open"));
  }
});

test("local ad hoc stampless installs reach replacement while release downloads still refuse them", async t => {
  for (const release of [false, true]) {
    const f = await stagedNative(t, "minicode");
    const versionPath = join(f.payload, "version.json");
    const version = JSON.parse(await readFile(versionPath, "utf8"));
    delete version.stamp;
    await writeFile(versionPath, JSON.stringify(version));
    const options = { ...f.options, identity: "-", codesign: args => ({ status: 0, stdout: args[0] === "--verify" ? "" : 'designated => cdhash H"synthetic"', stderr: "" }), download: async () => ({ app: f.bundle, cleanup: async () => {} }) };
    if (release) {
      await assert.rejects(installApp(f.root, f.descriptor, ["--release", "v0.1.0"], options), /no build stamp/);
      assert.equal(await readFile(join(f.installed, "previous"), "utf8"), "previous app");
    } else {
      await installApp(f.root, f.descriptor, [], options);
      assert.equal(JSON.parse(await readFile(join(f.installed, "Contents/Resources/host-payload/version.json"), "utf8")).buildId, version.buildId);
    }
  }
});

test("tampered payloads and mismatched signing leave the installed app untouched", async t => {
  for (const failure of ["payload", "signing", "staging"]) {
    const f = await stagedNative(t, "minicode");
    if (failure === "payload") await writeFile(join(f.payload, "darwin-arm64/Info.plist"), "tampered");
    else if (failure === "signing") f.options.codesign = args => ({ status: 0, stdout: `designated => identifier "${args.at(-1) === f.bundle ? "wrong.app" : "com.minicode.desktop"}" and anchor apple generic`, stderr: "" });
    else {
      const run = f.options.run;
      f.options.run = async (program, args) => {
        const result = await run(program, args);
        if (program === "/usr/bin/ditto") await writeFile(join(args[1], "Contents/Resources/host-payload/darwin-arm64/Info.plist"), "tampered");
        return result;
      };
    }
    await assert.rejects(installApp(f.root, f.descriptor, [], f.options), failure !== "signing" ? /size|SHA-256/ : /different apps|own identifier/);
    assert.equal(await readFile(join(f.installed, "previous"), "utf8"), "previous app");
    assert.ok(!f.commands.some(([program]) => program === "/usr/bin/open"));
  }
});

test("a failed replacement restores the previous app and removes its staging", async t => {
  const f = await stagedNative(t, "minicode");
  f.options.rename = async (from, to) => {
    if (to === f.installed && from.endsWith("Minicode.app")) throw new Error("synthetic replacement failure");
    await rename(from, to);
  };
  await assert.rejects(installApp(f.root, f.descriptor, [], f.options), /synthetic replacement failure/);
  assert.equal(await readFile(join(f.installed, "previous"), "utf8"), "previous app");
  assert.deepEqual(await readdir(join(f.root, "Applications")), ["Minicode.app"]);
});

test("native release extraction uses Mini.app rather than the MiniBot archive prefix", async t => {
  const root = await mkdtemp(join(tmpdir(), "native-release-extraction-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const bundle = join(root, "Mini.app");
  await mkdir(join(bundle, "Contents/Resources/host-payload"), { recursive: true });
  await writeFile(join(bundle, "Contents/Resources/host-payload/version.json"), JSON.stringify({ buildId: "synthetic-build" }));
  const archive = join(root, "MiniBot-darwin-arm64.zip");
  execFileSync("/usr/bin/ditto", ["-c", "-k", "--keepParent", bundle, archive], { timeout: 10_000 });
  const hash = createHash("sha256").update(await readFile(archive)).digest("hex");
  await writeFile(join(root, "SHA256SUMS"), `${hash}  MiniBot-darwin-arm64.zip\n`);
  const gh = join(root, "fake-gh");
  await writeFile(gh, `#!/usr/bin/env node\nconst fs = require("node:fs");const path = require("node:path");const args = process.argv.slice(2);fs.writeFileSync(${JSON.stringify(join(root, "gh-call.json"))},JSON.stringify(args));const out = args[args.indexOf("--dir")+1];for(const name of ["MiniBot-darwin-arm64.zip","SHA256SUMS"])fs.copyFileSync(path.join(${JSON.stringify(root)},name),path.join(out,name));\n`);
  await chmod(gh, 0o700);
  execFileSync("git", ["-C", root, "init", "-q"], { timeout: 10_000 });
  execFileSync("git", ["-C", root, "remote", "add", "origin", "git@github.com:fixture/before.git"], { timeout: 10_000 });
  for (const repository of ["fixture/before", "fixture/after"]) {
    execFileSync("git", ["-C", root, "remote", "set-url", "origin", `https://github.com/${repository}.git`], { timeout: 10_000 });
    const result = await downloadAppRelease(await nativeApp("minibot", "release"), "v0.1.0", { gh, root });
    try {
      assert.ok(result.app.endsWith("/Mini.app"), result.app);
      assert.equal(JSON.parse(await readFile(join(result.app, "Contents/Resources/host-payload/version.json"), "utf8")).buildId, "synthetic-build");
      const call = JSON.parse(await readFile(join(root, "gh-call.json")));
      assert.equal(call[call.indexOf("--repo") + 1], repository);
    } finally { await result.cleanup(); }
  }
});
