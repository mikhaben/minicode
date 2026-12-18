import { execFileSync, spawn } from "node:child_process";
import { chmodSync, copyFileSync, createWriteStream, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

export const DEADLINE_MS = 60_000;
const DISPLAY = ":99";
const SCREEN = "1600x1000x24";
export const MOCK_LINE = /^mock-server url=(\S+) ticket=(\S+)$/;
const POLL_MS = 250;
const CLEAR_APPIMAGE_MAGIC = join(dirname(fileURLToPath(import.meta.url)), "clear-appimage-magic.sh");
export const STILL_RUNNING_MS = 2_000;
export const COMMAND_MS = 10_000;
export const MIN_DRAWN_DEVIATION = 0.01;

export function clientFrames(stream) {
  const frames = [];
  let at = stream.indexOf("\r\n\r\n");
  if (at < 0) return { frames, rest: stream };
  let buffer = stream.subarray(at + 4);
  for (;;) {
    if (buffer.length < 2) break;
    const opcode = buffer[0] & 0x0f;
    const masked = (buffer[1] & 0x80) !== 0;
    let length = buffer[1] & 0x7f;
    let offset = 2;
    if (length === 126) {
      if (buffer.length < 4) break;
      length = buffer.readUInt16BE(2);
      offset = 4;
    } else if (length === 127) {
      if (buffer.length < 10) break;
      length = Number(buffer.readBigUInt64BE(2));
      offset = 10;
    }
    const mask = masked ? buffer.subarray(offset, offset + 4) : undefined;
    offset += masked ? 4 : 0;
    if (buffer.length < offset + length) break;
    const payload = Buffer.from(buffer.subarray(offset, offset + length));
    if (mask) for (let index = 0; index < payload.length; index++) payload[index] ^= mask[index % 4];
    frames.push({ opcode, payload });
    buffer = buffer.subarray(offset + length);
  }
  return { frames, rest: Buffer.concat([stream.subarray(0, at + 4), buffer]) };
}

function observe(seen, frames) {
  for (const { opcode, payload } of frames) {
    if (opcode !== 1) continue;
    let frame;
    try { frame = JSON.parse(payload.toString("utf8")); } catch { continue; }
    if (frame.t === "hello") seen.hello = true;
    if (frame.t === "req" && typeof frame.method === "string") seen.requests.push(frame.method);
    if (frame.t === "sub" && typeof frame.topic === "string") seen.subscriptions.push(frame.topic);
  }
}

export function proxy(target, seen) {
  const server = createServer(client => {
    const upstream = connect(target.port, target.hostname);
    let stream = Buffer.alloc(0);
    client.on("data", chunk => {
      upstream.write(chunk);
      const parsed = clientFrames(Buffer.concat([stream, chunk]));
      observe(seen, parsed.frames);
      stream = parsed.rest;
    });
    upstream.on("data", chunk => client.write(chunk));
    const close = () => { client.destroy(); upstream.destroy(); };
    client.on("close", close).on("error", close);
    upstream.on("close", close).on("error", close);
  });
  return new Promise(resolveListen => server.listen(0, "127.0.0.1", () => resolveListen(server)));
}

export function start(label, program, args, { env, log, input, cwd }) {
  const child = spawn(program, args, { env, cwd, detached: true, stdio: [input === undefined ? "ignore" : "pipe", "pipe", "pipe"] });
  if (input !== undefined) child.stdin.end(input);
  const file = createWriteStream(log);
  child.stdout.pipe(file);
  child.stderr.pipe(file);
  child.label = label;
  child.exited = new Promise(resolveExit => child.once("exit", (code, signal) => resolveExit(signal ?? `exit ${code}`)));
  return child;
}

export async function ready(child, probe, what) {
  const until = Date.now() + DEADLINE_MS;
  let ended;
  child.exited.then(reason => { ended = reason; });
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (ended) throw new Error(`${child.label} ended with ${ended} before ${what}`);
    if (Date.now() > until) throw new Error(`${child.label}: no ${what} within ${DEADLINE_MS / 1000} s`);
    await new Promise(resolveWait => setTimeout(resolveWait, POLL_MS));
  }
}

export function kill(child) {
  try { process.kill(-child.pid, "SIGKILL"); } catch {}
}

export function requireDrawn(name, png, deviation) {
  if (deviation <= MIN_DRAWN_DEVIATION) throw new Error(`${name}: the window mapped but drew nothing within ${DEADLINE_MS / 1000} s: ${png} has deviation ${deviation}, at or below ${MIN_DRAWN_DEVIATION}`);
}

export function namedWindow(tree) {
  for (const line of tree.split("\n")) {
    const match = /^\s+0x[0-9a-f]+ "([^"]+)": \([^)]*\)\s+(\d+)x(\d+)\+/.exec(line);
    if (match && Number(match[2]) > 1 && Number(match[3]) > 1) return { title: match[1], width: Number(match[2]), height: Number(match[3]) };
  }
  return undefined;
}

function mappedWindow() {
  return namedWindow(execFileSync("xwininfo", ["-root", "-children", "-display", DISPLAY], { encoding: "utf8", timeout: COMMAND_MS }));
}

export function deviation(png) {
  return Number(execFileSync("convert", [png, "-format", "%[fx:standard_deviation]", "info:"], { encoding: "utf8", timeout: COMMAND_MS }));
}

export function captureDeviation(png, display = DISPLAY) {
  const xwd = execFileSync("xwd", ["-root", "-silent", "-display", display], { maxBuffer: 64 << 20, timeout: COMMAND_MS });
  execFileSync("convert", ["xwd:-", png], { input: xwd, timeout: COMMAND_MS });
  return deviation(png);
}

export async function untilDrawn(capture, ended) {
  const until = Date.now() + DEADLINE_MS;
  while (capture() <= MIN_DRAWN_DEVIATION && !ended() && Date.now() <= until) {
    await new Promise(resolveWait => setTimeout(resolveWait, POLL_MS));
  }
}

export function sandbox(prefix) {
  const home = mkdtempSync(join(tmpdir(), `${prefix}-home-`));
  const runtime = join(home, "runtime");
  mkdirSync(runtime, { mode: 0o700 });
  const env = {
    PATH: process.env.PATH,
    HOME: home,
    XDG_RUNTIME_DIR: runtime,
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_DATA_HOME: join(home, ".local/share"),
    TMPDIR: home,
  };
  return { home, runtime, env };
}

export async function xvfb(display, { env, log, children }) {
  const server = start("Xvfb", "Xvfb", [display, "-screen", "0", SCREEN, "-br", "-nolisten", "tcp"], { env, log });
  children.push(server);
  await ready(server, () => existsSync(`/tmp/.X11-unix/X${display.slice(1)}`), "display socket");
  return server;
}

export async function appAgainstMock({ name, mock, out, program, args = [], env, home, children }) {
  const server = start("mock server", process.execPath, [mock, "--scenario", "demo"], { env, log: join(out, `${name}-mock.log`) });
  children.push(server);
  let printed = "";
  server.stdout.on("data", chunk => { printed += chunk; });
  const [, url, ticket] = await ready(server, () => printed.split("\n").map(line => MOCK_LINE.exec(line.trim())).find(Boolean), "url line");
  const seen = { hello: false, requests: [], subscriptions: [] };
  const listener = await proxy(new URL(url), seen);
  const proxied = new URL(url);
  proxied.port = String(listener.address().port);
  const app = start(name, program, [...args, "--mock-url", proxied.href, "--ticket", ticket, "--data-root", join(home, "data")], { env, log: join(out, `${name}-app.log`) });
  children.push(app);
  let ended;
  app.exited.then(reason => { ended = reason; });
  await ready(app, () => seen.hello && seen.requests.length > 0, "hello and request at the mock server");
  return { app, seen, listener, ended: () => ended };
}

export async function stopAll(children, listener) {
  listener?.close();
  for (const child of [...children].reverse()) kill(child);
  await Promise.all(children.map(child => child.exited));
}

export async function launchCheck({ name, mock, out, program, args, runnableCopy }) {
  mkdirSync(out, { recursive: true });
  const { home, env } = sandbox("launch");
  Object.assign(env, { DISPLAY, APPIMAGE_EXTRACT_AND_RUN: "1" });
  if (runnableCopy) {
    const copy = join(home, basename(program));
    copyFileSync(program, copy);
    chmodSync(copy, 0o755);
    execFileSync("sh", [CLEAR_APPIMAGE_MAGIC, copy], { timeout: COMMAND_MS });
    program = copy;
  }
  const children = [];
  let running;
  try {
    await xvfb(DISPLAY, { env, log: join(out, `${name}-xvfb.log`), children });
    running = await appAgainstMock({ name, mock, out, program, args, env, home, children });
    const { app, seen, ended } = running;
    const window = await ready(app, mappedWindow, "mapped window with a title on the display");
    const png = join(out, `${name}.png`);
    await untilDrawn(() => captureDeviation(png), ended);
    await new Promise(resolveWait => setTimeout(resolveWait, STILL_RUNNING_MS));
    if (ended()) throw new Error(`${name} ended with ${ended()} after mapping its window`);
    const result = { name, hello: seen.hello, requests: seen.requests, subscriptions: seen.subscriptions, window, png, screenDeviation: captureDeviation(png) };
    writeFileSync(join(out, `${name}.json`), `${JSON.stringify(result, null, 2)}\n`);
    requireDrawn(name, png, result.screenDeviation);
    return result;
  } finally {
    await stopAll(children, running?.listener);
    rmSync(home, { recursive: true, force: true });
  }
}

async function main(argv) {
  const split = argv.indexOf("--");
  const { values } = parseArgs({ args: argv.slice(0, split < 0 ? argv.length : split), options: { name: { type: "string" }, mock: { type: "string" }, out: { type: "string" }, "runnable-copy": { type: "boolean", default: false } } });
  const [program, ...args] = split < 0 ? [] : argv.slice(split + 1);
  if (!values.name || !values.mock || !values.out || !program) throw new Error("usage: launch-check.mjs --name <label> --mock <mock-server.mjs> --out <dir> [--runnable-copy] -- <program> [args]");
  const result = await launchCheck({ name: values.name, mock: values.mock, out: values.out, program, args, runnableCopy: values["runnable-copy"] });
  console.log(`launch-check: ${result.name} ok (hello, ${result.requests.length} requests, ${result.subscriptions.length} subscriptions, window "${result.window.title}" ${result.window.width}x${result.window.height} mapped, still running, drawn: capture ${result.png} has deviation ${result.screenDeviation})`);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main(process.argv.slice(2)).catch(error => {
    console.error(`launch-check: ${error.message}`);
    process.exitCode = 1;
  });
}
