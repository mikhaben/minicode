import { access, mkdir, readdir, rm } from "node:fs/promises";
import { constants } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { startMockServer } from "../parity/compare.mjs";
import { nativeApp } from "./package-macos.mjs";
import { launchGroup } from "./process-group.mjs";

const USAGE = "usage: pnpm demo [--seed <n>] [--app <Minicode.app or its executable>]";

const LOOK = ["preferences", "backgrounds", "project-chat-backgrounds"];

const demoFolder = () => process.platform === "darwin" ? join(homedir(), "Library/Application Support/Minicode Demo") : join(homedir(), ".config/minicode-demo");

async function clearSessions(folder) {
  await mkdir(folder, { recursive: true });
  for (const name of await readdir(folder)) if (!LOOK.includes(name)) await rm(join(folder, name), { recursive: true, force: true });
}

async function programOf(app) {
  const target = await nativeApp("minicode", "release");
  const path = app ? resolve(app) : join(homedir(), "Applications", `${target.bundleName}.app`);
  const program = path.endsWith(".app") ? join(path, "Contents/MacOS", target.executable) : path;
  await access(program, constants.X_OK).catch(() => {
    throw new Error(`no Minicode to open at ${program}. Install it once with \`pnpm --filter @minicode/desktop install:app --app minicode\`, or point --app at a build.`);
  });
  return program;
}

export async function runDemo({ app, seed, signal, folder = demoFolder(), say = console.log, startMock = startMockServer }) {
  const program = await programOf(app);
  await clearSessions(folder);
  let mock, shown;
  const stop = () => void shown?.stop().catch(() => {});
  try {
    mock = await startMock(["--scenario", "demo", "--fixture", "showcase", ...(seed === undefined ? [] : ["--seed", seed]), "--lifetime", "stdin"], { signal });
    const { showcase } = mock;
    say(`Demo ${showcase.seed}. The sessions are made up. Settings you change here are kept for the next demo, apart from your own Minicode.`);
    say(`Open the same one again with: pnpm demo --seed ${showcase.seed}`);
    say(`\nPrompts to type in a new session:\n${showcase.suggestions.map((prompt) => `  ${prompt}`).join("\n")}`);
    say("\nQuit the app or press Ctrl+C here to end the demo.");
    shown = launchGroup(program, ["--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", folder], { output: "inherit" });
    signal?.addEventListener("abort", stop, { once: true });
    if (signal?.aborted) stop();
    const { code, signal: ended } = await shown.exited;
    if (!signal?.aborted && code !== 0) throw new Error(`Minicode ended with ${ended ?? `exit ${code}`}`);
  } finally {
    signal?.removeEventListener("abort", stop);
    await shown?.stop();
    await mock?.stop();
    await clearSessions(folder);
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  const interrupted = new AbortController();
  for (const name of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(name, () => interrupted.abort(new Error(`demo stopped by ${name}`)));
  try {
    const { values } = parseArgs({ options: { seed: { type: "string" }, app: { type: "string" }, help: { type: "boolean", short: "h" } } });
    if (values.help) console.log(USAGE);
    else await runDemo({ ...values, signal: interrupted.signal });
  } catch (error) {
    if (!interrupted.signal.aborted) {
      console.error(`demo: ${error.message}`);
      process.exitCode = 1;
    }
  }
}
