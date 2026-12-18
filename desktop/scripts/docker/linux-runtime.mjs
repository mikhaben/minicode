import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { COMMAND_MS, DEADLINE_MS, STILL_RUNNING_MS, appAgainstMock, captureDeviation, deviation, kill, launchCheck, namedWindow, ready, requireDrawn, sandbox, start, stopAll, untilDrawn, xvfb } from "./launch-check.mjs";

export const INTEGRATIONS = ["x11", "wayland", "ime", "keyring", "notify"];
const WAYLAND_DISPLAY = ":98";
const IME_DISPLAY = ":97";
const NOTIFY_DISPLAY = ":96";
const WAYLAND_SOCKET = "wayland-minicode";
const APP = "/usr/bin/minicode-native";
const LOGIN = "/org/freedesktop/secrets/collection/login";
const FCITX_PROFILE = `[Groups/0]
Name=Default
Default Layout=us
DefaultIM=pinyin

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=pinyin
Layout=

[GroupOrder]
0=Default
`;
const WESTON_INI = `[core]
idle-time=0

[shell]
background-color=0xff000000
panel-position=none
locking=false
`;
const BARE_BUS = `<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
`;

export function summary(results) {
  const failed = INTEGRATIONS.filter(name => results.get(name)?.ok !== true);
  if (!failed.length) return { ok: true, line: `linux-runtime: ok (${INTEGRATIONS.join(", ")})` };
  const why = failed.map(name => `${name}: ${results.get(name)?.detail ?? "did not run"}`);
  return { ok: false, line: `linux-runtime: failed (${why.join("; ")})` };
}

export function ranOne(log) {
  return /^test result: ok\. 1 passed; 0 failed; 0 ignored;/m.test(log);
}

async function within(child, what) {
  let timer;
  const late = new Promise(resolveLate => { timer = setTimeout(() => resolveLate("late"), DEADLINE_MS); });
  const reason = await Promise.race([child.exited, late]);
  clearTimeout(timer);
  if (reason === "late") {
    kill(child);
    await child.exited;
    throw new Error(`${child.label}: ${what} did not finish within ${DEADLINE_MS / 1000} s`);
  }
  return reason;
}

function hasOwner(env, name) {
  try {
    const reply = execFileSync("dbus-send", ["--session", "--print-reply", "--dest=org.freedesktop.DBus", "/", "org.freedesktop.DBus.NameHasOwner", `string:${name}`], { env, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: COMMAND_MS });
    return reply.includes("boolean true");
  } catch {
    return false;
  }
}

async function bus(name, { env, home, out, children }) {
  const config = join(home, "bus.conf");
  writeFileSync(config, BARE_BUS);
  const daemon = start(`${name} session bus`, "dbus-daemon", ["--config-file", config, "--nofork", "--nosyslog", "--print-address=1"], { env, log: join(out, `${name}-bus.log`) });
  children.push(daemon);
  let printed = "";
  daemon.stdout.on("data", chunk => { printed += chunk; });
  const address = await ready(daemon, () => printed.split("\n").find(line => line.startsWith("unix:")), "bus address");
  Object.assign(env, { DBUS_SESSION_BUS_ADDRESS: address, MINICODE_RUNTIME_CHECK_BUS: address });
}

async function service(label, program, args, owner, { env, out, children, input, file }) {
  const child = start(label, program, args, { env, input, log: join(out, `${file}.log`) });
  children.push(child);
  await ready(child, () => hasOwner(env, owner), `${owner} on the session bus`);
  return child;
}

async function driver(binary, test, { env, out, file }) {
  const log = join(out, `${file}.log`);
  const child = start(test, binary, ["--ignored", "--exact", test, "--test-threads", "1", "--nocapture"], { env, log });
  const reason = await within(child, "the driver test");
  const text = readFileSync(log, "utf8");
  if (reason !== "exit 0") throw new Error(`${test} ended with ${reason}; see ${log}`);
  if (!ranOne(text)) throw new Error(`${test} did not run as the one passing test; see ${log}`);
}

async function integration(name, run, results) {
  const { home, env } = sandbox(name);
  const children = [];
  const held = { listener: undefined };
  try {
    const detail = await run({ home, env, children, held });
    results.set(name, { ok: true, detail });
    console.log(`linux-runtime: ${name} ok (${detail})`);
  } catch (error) {
    results.set(name, { ok: false, detail: error.message });
    console.log(`linux-runtime: ${name} failed: ${error.message}`);
  } finally {
    await stopAll(children, held.listener);
    rmSync(home, { recursive: true, force: true });
  }
}

function screenshooter(env, shots, png) {
  rmSync(shots, { recursive: true, force: true });
  mkdirSync(shots);
  execFileSync("weston-screenshooter", [], { env, cwd: shots, stdio: "ignore", timeout: COMMAND_MS });
  const [shot] = readdirSync(shots).filter(file => file.startsWith("wayland-screenshot"));
  if (!shot) throw new Error("weston-screenshooter wrote no screenshot");
  copyFileSync(join(shots, shot), png);
  return deviation(png);
}

async function wayland({ mock, out, home, env, children, held }) {
  await xvfb(WAYLAND_DISPLAY, { env, log: join(out, "wayland-xvfb.log"), children });
  const ini = join(home, "weston.ini");
  writeFileSync(ini, WESTON_INI);
  const weston = start("weston", "weston", ["--backend=x11-backend.so", "--shell=desktop-shell.so", `--config=${ini}`, `--socket=${WAYLAND_SOCKET}`, "--width=1440", "--height=900", "--debug", "--idle-time=0"], { env: { ...env, DISPLAY: WAYLAND_DISPLAY }, log: join(out, "wayland-weston.log") });
  children.push(weston);
  await ready(weston, () => existsSync(join(env.XDG_RUNTIME_DIR, WAYLAND_SOCKET)), "Wayland socket");
  const client = { ...env, WAYLAND_DISPLAY: WAYLAND_SOCKET };
  const shots = join(home, "shots");
  const png = join(out, "wayland.png");
  const empty = screenshooter(client, shots, png);
  const running = await appAgainstMock({ name: "wayland", mock, out, program: APP, env: client, home, children });
  held.listener = running.listener;
  await untilDrawn(() => screenshooter(client, shots, png), running.ended);
  await new Promise(resolveWait => setTimeout(resolveWait, STILL_RUNNING_MS));
  if (running.ended()) throw new Error(`the app ended with ${running.ended()} on Wayland`);
  const drawn = screenshooter(client, shots, png);
  const tree = execFileSync("xwininfo", ["-root", "-children", "-display", WAYLAND_DISPLAY], { encoding: "utf8", timeout: COMMAND_MS });
  const xWindow = namedWindow(tree);
  if (xWindow?.title === "Minicode") throw new Error("the app opened an X11 window on weston's display instead of a Wayland surface");
  requireDrawn("wayland", png, drawn);
  return `weston drew the demo screen: ${png} deviation ${drawn}, empty shell ${empty}; ${running.seen.requests.length} requests`;
}

async function ime({ bin, out, home, env, children }) {
  await bus("ime", { env, home, out, children });
  Object.assign(env, { DISPLAY: IME_DISPLAY, XMODIFIERS: "@im=fcitx", MINICODE_RUNTIME_CHECK_DISPLAY: IME_DISPLAY });
  await xvfb(IME_DISPLAY, { env, log: join(out, "ime-xvfb.log"), children });
  mkdirSync(join(env.XDG_CONFIG_HOME, "fcitx5"), { recursive: true });
  writeFileSync(join(env.XDG_CONFIG_HOME, "fcitx5", "profile"), FCITX_PROFILE);
  const fcitx = await service("fcitx5", "fcitx5", [], "org.fcitx.Fcitx5", { env, out, children, file: "ime-fcitx5" });
  await ready(fcitx, () => execFileSync("xprop", ["-root", "-display", IME_DISPLAY, "XIM_SERVERS"], { encoding: "utf8", timeout: COMMAND_MS }).includes("@server=fcitx"), "fcitx5's XIM server on the display");
  await driver(join(bin, "linux_ime"), "fcitx5_pinyin_preedits_ni_and_commits_you_into_the_composer", { env, out, file: "ime-driver" });
  return "fcitx5 pinyin preedit ni, committed 你, in the composer over XIM";
}

function lock(env) {
  const call = ["--session", "--print-reply", "--dest=org.freedesktop.secrets"];
  execFileSync("dbus-send", [...call, "/org/freedesktop/secrets", "org.freedesktop.Secret.Service.Lock", `array:objpath:${LOGIN}`], { env, stdio: "ignore", timeout: COMMAND_MS });
  const locked = execFileSync("dbus-send", [...call, LOGIN, "org.freedesktop.DBus.Properties.Get", "string:org.freedesktop.Secret.Collection", "string:Locked"], { env, encoding: "utf8", timeout: COMMAND_MS });
  if (!locked.includes("boolean true")) throw new Error(`the login collection did not lock: ${locked.trim()}`);
}

async function keyring({ bin, out, home, env, children }) {
  const store = join(bin, "linux_keyring");
  await bus("keyring", { env, home, out, children });
  await service("gnome-keyring", "gnome-keyring-daemon", ["--foreground", "--components=secrets", "--unlock"], "org.freedesktop.secrets", { env, out, children, input: "synthetic-keyring-password", file: "keyring-daemon" });
  await driver(store, "the_secret_service_store_saves_reloads_and_removes_a_credential", { env, out, file: "keyring-store" });
  lock(env);
  await driver(store, "a_locked_keyring_refuses_to_save_and_names_the_keyring_it_needs", { env, out, file: "keyring-locked" });
  const { home: bare, env: alone } = sandbox("keyring-absent");
  const absent = [];
  try {
    await bus("keyring-absent", { env: alone, home: bare, out, children: absent });
    await driver(store, "without_a_secret_service_the_store_refuses_and_names_the_keyring_it_needs", { env: alone, out, file: "keyring-absent" });
  } finally {
    await stopAll(absent);
    rmSync(bare, { recursive: true, force: true });
  }
  return "saved, reloaded and removed a synthetic credential in gnome-keyring; refused while locked and with no Secret Service";
}

async function notify({ bin, out, home, env, children }) {
  await bus("notify", { env, home, out, children });
  Object.assign(env, { DISPLAY: NOTIFY_DISPLAY });
  await xvfb(NOTIFY_DISPLAY, { env, log: join(out, "notify-xvfb.log"), children });
  await service("dunst", "dunst", [], "org.freedesktop.Notifications", { env, out, children, file: "notify-dunst" });
  await driver(join(bin, "linux_notify"), "a_finished_turn_reaches_the_session_bus_notification_server", { env, out, file: "notify-driver" });
  return "the production delivery's Notify call reached dunst on the private bus";
}

export async function runtimeChecks({ out, mock, bin }) {
  mkdirSync(out, { recursive: true });
  const results = new Map();
  await integration("x11", async () => {
    const result = await launchCheck({ name: "x11", mock, out, program: APP, args: [] });
    return `Xvfb drew the demo screen: ${result.png} deviation ${result.screenDeviation}; ${result.requests.length} requests`;
  }, results);
  await integration("wayland", context => wayland({ mock, out, ...context }), results);
  await integration("ime", context => ime({ bin, out, ...context }), results);
  await integration("keyring", context => keyring({ bin, out, ...context }), results);
  await integration("notify", context => notify({ bin, out, ...context }), results);
  return summary(results);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const { values } = parseArgs({ args: process.argv.slice(2), options: { out: { type: "string" }, mock: { type: "string" }, bin: { type: "string" } } });
  if (!values.out || !values.mock || !values.bin) {
    console.error("usage: linux-runtime.mjs --out <dir> --mock <mock-server.mjs> --bin <driver dir>");
    process.exit(2);
  }
  const { ok, line } = await runtimeChecks(values);
  console.log(line);
  process.exitCode = ok ? 0 : 1;
}
