import { copyFile, mkdir, readFile, rm } from "node:fs/promises";
import { realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { BACKEND } from "./build-payload.mjs";
import { backendRevision, git, nativeApp, requirePayloadFrom } from "./package-macos.mjs";
import { releaseRepository, sha256, validatePackagedPayload } from "./payload.mjs";
import { runGroup } from "./process-group.mjs";

const native = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repo = resolve(native, "..");
const docker = join(native, "scripts/docker");
export const ARCHES = {
  arm64: { platform: "linux/arm64", target: "linux-arm64" },
  x64: { platform: "linux/amd64", target: "linux-x64" },
};
export const INSTALLS = [
  { name: "ubuntu-22.04", base: "ubuntu:22.04", format: "deb" },
  { name: "fedora-44", base: "fedora:44", format: "rpm" },
];
export const PACKAGE_DEADLINE_MS = 3 * 60 * 60_000;
export const LAUNCH_DEADLINE_MS = 5 * 60_000;
const BUILD_MEMORY = "7g";
const BUILD_JOBS = "2";

export function linuxBase(target, arch) {
  return target.archiveName.replace(/-darwin-arm64\.zip$/, `-linux-${arch}`);
}

export function plan({ arch, identity, target, revision, out, payload: input, metadata = {}, run = process.pid }) {
  const { platform, target: payload } = ARCHES[arch];
  const tag = platform.split("/")[1];
  const image = `minicode-native-linux:${tag}`;
  const base = linuxBase(target, arch);
  const steps = [
    ...(!input ? [{ say: `Fetch backend/ at ${revision} into ${join(out, "backend-source")}`, source: { dir: join(out, "backend-source"), revision } }] : []),
    { say: `Build ${image} and fetch locked dependencies; network only in image preparation`, program: "docker", args: ["build", "--platform", platform, "--build-context", `source=${repo}`, "-t", image, "-f", join(docker, "linux-native.Dockerfile"), docker] },
    { say: `Bundle the mock server into ${join(out, "mock")}`, bundleMock: join(out, "mock/mock-server.mjs") },
    {
      say: `${input ? `Use read-only payload ${input}` : `Build the ${payload} payload of ${revision}`}, ${target.productName}'s deb, rpm and AppImage, repack and validate them`,
      program: "docker",
      deadline: PACKAGE_DEADLINE_MS,
      container: `minicode-native-package-${tag}-${run}`,
      args: [
        "run", "--rm", "--name", `minicode-native-package-${tag}-${run}`, "--network", "none", "--platform", platform, "--memory", BUILD_MEMORY,
        "-v", `${repo}:/work:ro`,
        ...(input ? ["-v", `${input}:/input-payload:ro`] : []),
        "-v", `minicode-native-linux-target-${tag}:/target`, "-v", `${out}:/out`,
        "-e", "CARGO_TARGET_DIR=/target/native", "-e", "CARGO_NET_OFFLINE=true", "-e", `CARGO_BUILD_JOBS=${BUILD_JOBS}`,
        "-e", `PAYLOAD_MANIFEST_SHA256=${metadata["manifest.json"] ?? ""}`, "-e", `PAYLOAD_VERSION_SHA256=${metadata["version.json"] ?? ""}`,
        image, "bash", "/work/desktop/scripts/docker/package-linux.sh", payload, identity, revision, target.productName, target.executable, base, input ? "/input-payload" : "",
      ],
    },
  ];
  for (const install of INSTALLS) {
    const context = join(out, `install-${install.name}`);
    const installImage = `minicode-native-install-${install.name}:${tag}`;
    steps.push(
      { say: `Stage ${base}.${install.format} for a clean ${install.base}`, stage: { context, package: join(out, `${base}.${install.format}`) } },
      { say: `Install ${base}.${install.format} in a clean ${install.base} and resolve every audited library; network for its packages`, program: "docker", args: ["build", "--platform", platform, "--build-arg", `BASE=${install.base}`, "-t", installImage, "-f", join(docker, "linux-install.Dockerfile"), context] },
    );
    const launches = [{ name: `${install.name}-${install.format}`, program: `/usr/bin/${target.executable}`, flags: [] }];
    if (install.format === "deb") launches.push({ name: `${install.name}-appimage`, program: `/out/${base}.AppImage`, flags: ["--runnable-copy"] });
    for (const launch of launches) {
      steps.push({
        say: `As a non-root user, start ${launch.program} under Xvfb against the mock server`,
        program: "docker",
        deadline: LAUNCH_DEADLINE_MS,
        container: `minicode-native-${launch.name}-${tag}-${run}`,
        args: [
          "run", "--rm", "--name", `minicode-native-${launch.name}-${tag}-${run}`, "--network", "none", "--platform", platform, "--user", "tester",
          "-v", `${docker}:/scripts:ro`, "-v", `${out}:/out`,
          installImage, "node", "/scripts/launch-check.mjs", "--name", launch.name, "--mock", "/out/mock/mock-server.mjs", "--out", "/out/launch", ...launch.flags, "--", launch.program,
        ],
      });
    }
  }
  return { base, steps };
}

async function run({ program, args, deadline = PACKAGE_DEADLINE_MS, container }) {
  const result = await runGroup(program, args, { timeoutMs: deadline, output: "inherit" });
  if (result.code === 0 && !result.timedOut) return;
  if (container) {
    const cleanup = await runGroup("docker", ["rm", "--force", container], { timeoutMs: 10_000 });
    if (cleanup.timedOut || (cleanup.code !== 0 && !cleanup.stderr.includes("No such container"))) throw new Error(`Cannot reconcile owned container ${container}: ${cleanup.stderr}`);
  }
  throw new Error(`${program} ${args.slice(0, 2).join(" ")} ${result.timedOut ? `passed its ${deadline / 60_000} min deadline` : `ended with exit ${result.code}`}`);
}

async function fetchSource({ dir, revision }) {
  await rm(dir, { recursive: true, force: true });
  await mkdir(dir, { recursive: true });
  git(dir, ["init", "-q"]);
  git(dir, ["remote", "add", "origin", `https://github.com/${releaseRepository(repo)}.git`]);
  git(dir, ["fetch", "-q", `file://${git(repo, ["rev-parse", "--path-format=absolute", "--git-common-dir"])}`, revision]);
  git(dir, ["checkout", "-q", "FETCH_HEAD"]);
}

async function bundleMock(outfile) {
  const mockServer = join(native, "mock-server");
  const tsx = createRequire(join(mockServer, "package.json")).resolve("tsx/package.json");
  const esbuild = createRequire(tsx)("esbuild");
  await esbuild.build({
    entryPoints: [join(mockServer, "src/server.ts")],
    bundle: true,
    platform: "node",
    format: "esm",
    target: "node26",
    outfile,
    external: ["bufferutil", "utf-8-validate"],
    banner: { js: "import { createRequire as createRequireForBundle } from 'node:module'; const require = createRequireForBundle(import.meta.url);" },
    logLevel: "warning",
  });
}

async function stage({ context, package: file }) {
  await rm(context, { recursive: true, force: true });
  await mkdir(join(context, "package"), { recursive: true });
  await copyFile(file, join(context, "package", file.split("/").pop()));
  await copyFile(join(native, "packaging/linux.json"), join(context, "linux.json"));
  await copyFile(join(docker, "sonames.sh"), join(context, "sonames.sh"));
}

export async function packageLinux({ arch, identity, backend, out, payload, dry, execute = run, runGit = git }) {
  if (!ARCHES[arch]) throw new Error(`--arch is arm64 or x64, not ${arch}`);
  const target = await nativeApp("minicode", identity);
  const revision = backendRevision(backend, runGit);
  const metadata = {};
  if (payload && !dry) {
    await requirePayloadFrom(payload, revision);
    await validatePackagedPayload(payload, { target: ARCHES[arch].target, platform: "linux" });
    for (const name of ["manifest.json", "version.json"]) metadata[name] = await sha256(join(payload, name));
    const version = JSON.parse(await readFile(join(payload, "version.json"), "utf8")).version;
    if (identity === "release" && target.version !== version) throw new Error(`minicode descriptor version: expected payload ${version}, actual ${target.version}`);
  }
  if (!dry) await mkdir(out, { recursive: true });
  const { base, steps } = plan({ arch, identity, target, revision, out, payload, metadata });
  for (const step of steps) {
    console.log(`package-linux: ${step.say}`);
    if (dry) continue;
    if (step.source) await fetchSource(step.source);
    else if (step.bundleMock) await bundleMock(step.bundleMock);
    else if (step.stage) await stage(step.stage);
    else await execute(step);
  }
  if (!dry) console.log(`package-linux: ok (${base}: deb, rpm and AppImage built offline and validated; installed in ${INSTALLS.map(install => install.base).join(" and ")}; each started under Xvfb against the mock server)`);
  return steps;
}

async function main(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      arch: { type: "string" },
      identity: { type: "string", default: "preview" },
      out: { type: "string" },
      payload: { type: "string" },
      "dry-run": { type: "boolean", default: false },
    },
  });
  if (!values.arch) throw new Error("usage: package-linux.mjs --arch arm64|x64 [--identity preview|release] [--payload <dir>] [--out <dir>] [--dry-run]");
  await packageLinux({
    arch: values.arch,
    identity: values.identity,
    backend: BACKEND,
    out: resolve(values.out ?? join("/tmp/minicode-native-linux", values.arch)),
    payload: values.payload && resolve(values.payload),
    dry: values["dry-run"],
  });
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch(error => {
    console.error(`package-linux: ${error.message}`);
    process.exitCode = 1;
  });
}
