import { spawnSync } from "node:child_process";
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { checkAppIdentity, readAppDescriptor } from "./app-identity.mjs";
import { BACKEND, buildPayload } from "./build-payload.mjs";
import { requireCommittedPayload } from "./install.mjs";
import { assertPayloadMatches, sha256, validatePackagedPayload, verifyHash } from "./payload.mjs";
import { runGroup } from "./process-group.mjs";

const native = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repo = resolve(native, "..");
export const PREVIEW_RULE = join(native, "packaging/preview.json");
export const DEMO_DEADLINE_MS = 30_000;
const DEMO = {
  minicode: { state: "minicode-demo", mock: ["--scenario", "demo"] },
  minibot: { state: "minibot-onboarding-agent", mock: ["--minibot", "populated"] },
};

export async function assertNotices(resources, root = repo) {
  const folder = join(resources, "licenses");
  const entries = await readdir(folder, { recursive: true, withFileTypes: true });
  const notices = entries.filter(entry => entry.isFile()).map(entry => relative(folder, join(entry.parentPath, entry.name)));
  for (const required of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) {
    if (!notices.includes(required)) throw new Error(`${folder} lacks ${required}; every package carries the notices THIRD_PARTY_NOTICES.md lists`);
  }
  for (const notice of notices) {
    if (!(await readFile(join(folder, notice))).equals(await readFile(join(root, notice)))) throw new Error(`${join(folder, notice)} differs from ${notice} in the source`);
  }
  return notices.length;
}

export async function nativeApp(app, identity, rulePath = PREVIEW_RULE) {
  const release = readAppDescriptor(app);
  if (identity === "release") return { ...release, app, identity };
  if (identity !== "preview") throw new Error(`--identity is preview or release, not ${identity}`);
  const rule = JSON.parse(await readFile(rulePath, "utf8"));
  return {
    app,
    identity,
    productName: `${release.displayName}${rule.nameSuffix}`,
    displayName: `${release.displayName}${rule.nameSuffix}`,
    bundleName: `${release.bundleName}${rule.nameSuffix}`,
    bundleIdentifier: `${release.bundleIdentifier}${rule.identifierSuffix}`,
    executable: rule.executables[app],
    archiveName: release.archiveName.replace(/-darwin-arm64\.zip$/, `${rule.archiveSuffix}-darwin-arm64.zip`),
  };
}

export const bundlePath = (out, target) => join(out, `${target.app}-${target.identity}`, "bundle/macos", `${target.bundleName}.app`);

export function git(dir, args) {
  const result = spawnSync("git", ["-C", dir, ...args], { encoding: "utf8", timeout: 10_000 });
  if (result.status !== 0) throw new Error(`git -C ${dir} ${args.join(" ")}: ${result.stderr.trim()}`);
  return result.stdout.trim();
}

export function backendRevision(backend, run = git, { allowShallow = false } = {}) {
  const shallow = run(backend, ["rev-parse", "--is-shallow-repository"]) !== "false";
  if (shallow && !allowShallow) {
    throw new Error(`${backend} requires complete Git history; fetch with --unshallow (CI: fetch-depth: 0) before packaging`);
  }
  if (run(backend, ["status", "--porcelain", "--untracked-files=no", "--", "."]) !== "") {
    throw new Error(`${backend} has uncommitted changes, so its payload would carry no commit.`);
  }
  if (shallow) return undefined;
  return run(backend, ["log", "-1", "--format=%H", "--", "."]);
}

export async function requirePayloadFrom(payload, revision, { allowUnstamped = false } = {}) {
  const path = join(payload, "version.json");
  await requireCommittedPayload(path, "the backend", { allowUnstamped });
  const { stamp } = JSON.parse(await readFile(path, "utf8"));
  if (stamp && revision && stamp.commit !== revision) throw new Error(`${path} was built from ${stamp.commit}, not ${revision}`);
}

async function run(program, args, { env = {}, cwd = repo, deadline = 90 * 60_000, log } = {}) {
  const { code, timedOut, output } = await runGroup(program, args, { cwd, env: { ...process.env, ...env }, timeoutMs: deadline, output: log ? "pipe" : "inherit" });
  if (log) await writeFile(log, output);
  if (code !== 0) throw new Error(`${program} ${args.join(" ")} ended with ${timedOut ? `its ${deadline} ms deadline` : `exit ${code}`}`);
}

export async function demoReached(target, app, { startMock, deadline = DEMO_DEADLINE_MS, evidence }) {
  const demo = DEMO[target.app];
  const scratch = await mkdtemp(join(tmpdir(), "native-demo-"));
  let mock;
  try {
    mock = await startMock(demo.mock);
    if (evidence) {
      await mkdir(evidence, { recursive: true });
      await rm(join(evidence, `${demo.state}.png`), { force: true });
      await rm(join(evidence, "app.log"), { force: true });
    }
    const png = join(scratch, `${demo.state}.png`);
    const started = Date.now();
    await run(join(app, "Contents/MacOS", target.executable), ["--screenshot", demo.state, "--out", png, "--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", join(scratch, "data")], { deadline, log: evidence && join(evidence, "app.log") })
      .catch(error => { throw new Error(`${target.productName} did not reach ${demo.state} within ${deadline / 1000} s: ${error.message}`); });
    const { size } = await stat(png);
    if (size === 0) throw new Error(`${png}: expected a fresh nonempty capture, actual 0 bytes`);
    return { state: demo.state, ms: Date.now() - started, bytes: size };
  } finally {
    try {
      if (evidence) await copyFile(join(scratch, `${demo.state}.png`), join(evidence, `${demo.state}.png`)).catch(error => { if (error.code !== "ENOENT") throw error; });
    } finally {
      try { await mock?.stop(); }
      finally { await rm(scratch, { recursive: true, force: true }); }
    }
  }
}

export async function packageMacos({ apps, identity, backend, payload, out, demo, dry, startMock, run: runGit = git, execute = run, build = buildPayload, codesign, signing = process.env.MINICODE_CODESIGN_IDENTITY }) {
  const steps = [];
  const say = line => { steps.push(line); console.log(line); };
  const targets = await Promise.all(apps.map(app => nativeApp(app, identity)));
  const local = !payload;
  if (!local && (!signing || signing === "-")) throw new Error("A prepared payload requires MINICODE_CODESIGN_IDENTITY; ad hoc signing is only supported for local source builds");
  const revision = backendRevision(backend, runGit, { allowShallow: local });
  say(revision ? `Require ${backend} with no uncommitted changes; its last commit ${revision} is the backend revision` : `Build ${backend} without a stamp: shallow Git history cannot order this payload`);
  if (!signing || signing === "-") say("Signed ad hoc: macOS will ask for this app's permissions again after each rebuild.");
  if (!dry) await mkdir(out, { recursive: true });
  if (!payload) {
    payload = join(out, "host-payload");
    say(`Build the backend payload of ${backend} into ${payload}`);
    if (!dry && await build({ backend, target: "darwin-arm64", allAvailable: true, output: payload, targetDir: join(repo, ".payload-target") }) !== 0) throw new Error("build:payload failed");
  }
  say(`Validate ${payload}${revision ? ` against ${revision}` : " without a build stamp"}; refuse uncommitted changes`);
  if (!dry) await requirePayloadFrom(payload, revision, { allowUnstamped: local });
  const stamped = dry ? Boolean(revision) : Boolean(JSON.parse(await readFile(join(payload, "version.json"), "utf8")).stamp);
  const provenance = stamped && revision ? ["--backend-rev", revision] : [];
  const options = { target: "darwin-arm64", platform: "darwin", run: codesign };
  const metadata = {};
  if (!dry) {
    await validatePackagedPayload(payload, options);
    for (const name of ["manifest.json", "version.json"]) metadata[name] = await sha256(join(payload, name));
    const version = JSON.parse(await readFile(join(payload, "version.json"), "utf8")).version;
    for (const target of targets) {
      if (identity === "release" && target.version !== version) throw new Error(`${target.app} descriptor version: expected payload ${version}, actual ${target.version}`);
    }
  }
  const archives = [];
  for (const target of targets) {
    const app = bundlePath(out, target);
    say(`cargo run --locked -p minicode-package -- --app ${target.app} --identity ${identity} --target darwin-arm64 ${provenance.length ? `${provenance.join(" ")} ` : ""}--payload ${payload} --out ${join(out, `${target.app}-${identity}`)}`);
    if (!dry) await execute("cargo", ["run", "--locked", "-p", "minicode-package", "--", "--app", target.app, "--identity", identity, "--target", "darwin-arm64", ...provenance, "--payload", payload, "--out", join(out, `${target.app}-${identity}`)], { cwd: native, env: { MINICODE_AD_HOC_WARNING_SHOWN: "1" } });
    say(`Validate ${app}/Contents/Resources/host-payload, its notices in Contents/Resources/licenses and the app's shared signing identity with its helper`);
    if (!dry) {
      for (const [name, hash] of Object.entries(metadata)) await verifyHash(join(payload, name), hash);
      await assertPayloadMatches(payload, join(app, "Contents/Resources/host-payload"), options);
      await assertNotices(join(app, "Contents/Resources"));
      await checkAppIdentity(app, { requireSigned: !local, clientIdentifier: target.bundleIdentifier, run: codesign });
    }
    const archive = join(out, target.archiveName);
    say(`/usr/bin/ditto -c -k --keepParent ${app} ${archive}`);
    if (!dry) {
      await rm(archive, { force: true });
      await execute("/usr/bin/ditto", ["-c", "-k", "--keepParent", app, archive]);
    }
    archives.push(archive);
    if (demo) {
      say(`Start ${app}/Contents/MacOS/${target.executable} against the mock ${DEMO[target.app].mock.join(" ")} and capture ${DEMO[target.app].state} within ${DEMO_DEADLINE_MS / 1000} s`);
      if (!dry) {
        const reached = await demoReached(target, app, { startMock, evidence: join(out, "demo", target.app) });
        console.log(`package-macos: ${target.productName} reached ${reached.state} in ${reached.ms} ms (${reached.bytes} byte capture)`);
      }
    }
  }
  return { archives, steps };
}

async function main(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      app: { type: "string", multiple: true },
      identity: { type: "string", default: "preview" },
      payload: { type: "string" },
      out: { type: "string" },
      demo: { type: "boolean", default: false },
      "dry-run": { type: "boolean", default: false },
    },
  });
  if (!values.out) throw new Error("usage: package-macos.mjs --app minicode|minibot [--app …] [--identity preview|release] [--payload <dir>] --out <dir> [--demo] [--dry-run]");
  if (process.platform !== "darwin" && !values["dry-run"]) throw new Error("package-macos requires macOS");
  const { startMockServer } = await import("../parity/compare.mjs");
  await packageMacos({
    apps: values.app ?? ["minicode", "minibot"],
    identity: values.identity,
    backend: BACKEND,
    payload: values.payload && resolve(values.payload),
    out: resolve(values.out),
    demo: values.demo,
    dry: values["dry-run"],
    startMock: startMockServer,
  });
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch(error => {
    console.error(`package-macos: ${error.message}`);
    process.exitCode = 1;
  });
}
