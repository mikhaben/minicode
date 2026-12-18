import { act, renderHook } from "@testing-library/react-native";
import type { MachineAccess } from "@minicode/client";
import type { HostStatus, SubscriptionHandlers } from "@minicode/host";
import type { McpServers, SettingsState } from "@minicode/protocol";
import { useArchiveAfter, useConnectors, usePermissionsReport, useSkills } from "./react";

type Feed = { topic: string; params: unknown; env: string; handlers: SubscriptionHandlers<"mcp">; closed: boolean };
function access() {
  const feeds: Feed[] = [], status = new Map<string, HostStatus>(), watchers = new Set<() => void>();
  const machines: MachineAccess = {
    status: env => status.get(env) ?? ({ kind: "open" } as HostStatus),
    subscribeStatus: (_env, fn) => { const watch = () => fn({ kind: "connecting" }); watchers.add(watch); return () => { watchers.delete(watch); }; },
    subscribe: ((topic, params, handlers, env) => {
      const feed: Feed = { topic, params, env, handlers: handlers as SubscriptionHandlers<"mcp">, closed: false };
      feeds.push(feed);
      return { close() { feed.closed = true; }, restart() {}, input() {} };
    }) as MachineAccess["subscribe"],
  };
  return { machines, feeds, setStatus(env: string, next: HostStatus) { status.set(env, next); for (const watch of [...watchers]) watch(); } };
}
const listing = (configPath: string): McpServers => ({ servers: [{ provider: "claude", name: "calendar", scope: "user", configPath, transport: "http", enabled: true }] });
const paths = (read: { kind: string; value?: McpServers; previous?: McpServers }) => (read.value ?? read.previous)?.servers.map(server => server.configPath);

// R2. Defect: after switching machines, the page shows the previous machine's servers as the new one's, or a late event
// from the closed read replaces them, when both list a server of the same name.
test("a switched machine starts loading, closes the old read and ignores its late events", async () => {
  const { machines, feeds } = access();
  const view = await renderHook(({ env }) => useConnectors(machines, undefined, env, "/home/minibot"), { initialProps: { env: "a" } });
  await act(async () => feeds[0]!.handlers.snapshot(listing("/a/.claude.json"), "1"));
  expect(paths(view.result.current.read)).toEqual(["/a/.claude.json"]);
  await view.rerender({ env: "b" });
  expect(view.result.current.read.kind).toBe("loading");
  expect(feeds.map(feed => [feed.env, feed.params, feed.closed])).toEqual([["a", { cwd: "/home/minibot" }, true], ["b", { cwd: "/home/minibot" }, false]]);
  await act(async () => feeds[0]!.handlers.event(listing("/a/late.json"), "2"));
  expect(view.result.current.read.kind).toBe("loading");
  await act(async () => feeds[1]!.handlers.snapshot(listing("/b/.claude.json"), "1"));
  expect(paths(view.result.current.read)).toEqual(["/b/.claude.json"]);
  await view.unmount();
  expect(feeds[1]!.closed).toBe(true);
});

// R2. Defect: a refused read empties the list as if the machine had none, or a machine going offline reads as a failure.
test("an ended read is an error that keeps the last list, and offline is not an error", async () => {
  const { machines, feeds } = access();
  const view = await renderHook(() => useSkills(machines, "a"));
  await act(async () => feeds[0]!.handlers.snapshot({ skills: [{ name: "review", description: "", path: "/a/review/SKILL.md", scope: "user", harnesses: ["pi"] }], truncated: false } as never, "1"));
  await act(async () => feeds[0]!.handlers.end?.("environment_offline"));
  expect(view.result.current.read.kind).toBe("live");
  await act(async () => feeds[0]!.handlers.end?.("failed"));
  expect(view.result.current.read).toEqual({ kind: "error", message: "Skills unavailable (failed)", previous: { skills: [expect.objectContaining({ name: "review" })], truncated: false } });
  await act(async () => view.result.current.retry());
  expect(feeds.map(feed => feed.closed)).toEqual([true, false]);
  expect(view.result.current.read.kind).toBe("error");
});

// R2. Defect: Refresh targets another machine or folder, runs while the machine is offline, or a late failure from the
// previous machine is shown on the new one.
test("refresh asks the captured machine and folder, only while it is online, and keeps each machine's failure its own", async () => {
  const { machines, setStatus } = access();
  let reject: (error: Error) => void = () => {};
  const call = jest.fn(() => new Promise((_resolve, fail) => { reject = fail; }));
  const view = await renderHook(({ env }) => useConnectors(machines, call as never, env, "/home/minibot"), { initialProps: { env: "a" } });
  await act(async () => view.result.current.refresh());
  expect(call.mock.calls).toEqual([["mcp.refresh", { cwd: "/home/minibot" }, { env: "a" }]]);
  expect(view.result.current.refreshing).toBe(true);
  await view.rerender({ env: "b" });
  await act(async () => reject(new Error("Claude is busy")));
  expect(view.result.current.refreshError).toBeUndefined();
  await act(async () => setStatus("b", { kind: "connecting" }));
  expect(view.result.current.online).toBe(false);
  await act(async () => view.result.current.refresh());
  expect(call).toHaveBeenCalledTimes(1);
  await act(async () => setStatus("b", { kind: "open" } as HostStatus));
  await act(async () => view.result.current.refresh());
  await act(async () => reject(new Error("Claude is busy")));
  expect(call.mock.calls[1]).toEqual(["mcp.refresh", { cwd: "/home/minibot" }, { env: "b" }]);
  expect(view.result.current.refreshError).toBe("Claude is busy");
});

// R1. Defect: after System Settings the report stays the one read before, or the earlier read keeps writing.
test("returning reads permissions again and closes the earlier read", async () => {
  const { machines, feeds } = access();
  let returned = () => {};
  const onReturn = (read: () => void) => { returned = read; return () => { returned = () => {}; }; };
  const view = await renderHook(() => usePermissionsReport(machines, "a", onReturn));
  const report = (fullDiskAccess: "on" | "off") => ({ platform: "darwin" as const, executable: "/x", fullDiskAccess });
  const handlers = (index: number) => feeds[index]!.handlers as unknown as SubscriptionHandlers<"backend.permissions">;
  await act(async () => handlers(0).snapshot(report("off"), "1"));
  await act(async () => returned());
  expect(feeds.map(feed => [feed.topic, feed.closed])).toEqual([["backend.permissions", true], ["backend.permissions", false]]);
  expect(view.result.current).toEqual({ kind: "live", value: report("off") });
  await act(async () => handlers(1).snapshot(report("on"), "2"));
  await act(async () => handlers(0).event(report("off"), "3"));
  expect(view.result.current).toEqual({ kind: "live", value: report("on") });
});

const KEY = "sessions.autoArchiveDays.minibot";
const settings = (value: number | null | undefined): SettingsState => ({ revision: 1, settings: value === undefined ? {} : { [KEY]: value } } as SettingsState);
const settingsFeed = (feeds: Feed[], env: string) => feeds.filter(feed => feed.topic === "settings" && feed.env === env && !feed.closed).at(-1)!.handlers as unknown as SubscriptionHandlers<"settings">;

// R5. Defects: a delayed save lands on, or is shown on, the machine chosen when it answers; a pending save reads as saved.
test("archive saves go to the machine they were made on, and a switch shows the new machine's own value", async () => {
  const { machines, feeds } = access();
  let answer: () => void = () => {};
  const call = jest.fn(() => new Promise<void>(resolve => { answer = resolve; })) as never;
  const view = await renderHook(({ env }) => useArchiveAfter(machines, call, env, "Atlas"), { initialProps: { env: "a" } });
  expect(view.result.current.kind).toBe("loading");
  await act(async () => settingsFeed(feeds, "a").snapshot(settings(7), "1"));
  expect(view.result.current.value).toBe(7);
  await act(async () => view.result.current.save(null));
  expect((call as jest.Mock).mock.calls).toEqual([["settings.set", { key: KEY, value: null }, { env: "a" }]]);
  expect(view.result.current).toMatchObject({ value: null, saving: true });
  await view.rerender({ env: "b" });
  expect(view.result.current).toMatchObject({ kind: "loading", value: undefined, saving: false });
  await act(async () => settingsFeed(feeds, "b").snapshot(settings(30), "1"));
  await act(async () => answer());
  expect(view.result.current).toMatchObject({ value: 30, saving: false });
  expect(view.result.current.error).toBeUndefined();
  await view.rerender({ env: "a" });
  await act(async () => settingsFeed(feeds, "a").snapshot(settings(null), "2"));
  expect(view.result.current).toMatchObject({ value: null, saving: false });
  expect(call).toHaveBeenCalledTimes(1);
});

test.each(["before", "after"] as const)("a finished save never hides a later value from the machine, its readback %s the receipt", async order => {
  const { machines, feeds } = access();
  let answer: () => void = () => {};
  const call = jest.fn(() => new Promise<void>(resolve => { answer = resolve; })) as never;
  const view = await renderHook(() => useArchiveAfter(machines, call, "a", "Atlas"));
  await act(async () => settingsFeed(feeds, "a").snapshot(settings(7), "1"));
  await act(async () => view.result.current.save(null));
  expect(view.result.current).toMatchObject({ value: null, saving: true });
  if (order === "before") await act(async () => settingsFeed(feeds, "a").event(settings(null), "2"));
  await act(async () => answer());
  expect(view.result.current).toMatchObject({ value: null, saving: false });
  if (order === "after") await act(async () => settingsFeed(feeds, "a").event(settings(null), "2"));
  expect(view.result.current).toMatchObject({ value: null, saving: false });
  await act(async () => settingsFeed(feeds, "a").event(settings(7), "3"));
  expect(view.result.current).toMatchObject({ value: 7, saving: false, note: undefined });
  await act(async () => view.result.current.save(null));
  expect(call).toHaveBeenCalledTimes(2);
});

// R5. Defects: offline or a missing setting read as Off, a save sent while offline, or a refused save shown as saved.
test("archive reads keep offline and missing apart from Off, and a refused save returns to the machine's value", async () => {
  const { machines, feeds, setStatus } = access();
  const call = jest.fn(async () => { throw new Error("auto_archive_days must be at most 3650"); }) as never;
  const view = await renderHook(() => useArchiveAfter(machines, call, "a", "Atlas"));
  await act(async () => settingsFeed(feeds, "a").snapshot(settings(undefined), "1"));
  expect(view.result.current).toMatchObject({ kind: "missing", value: undefined, note: "Atlas doesn’t report this setting" });
  await act(async () => settingsFeed(feeds, "a").event(settings(14), "2"));
  await act(async () => view.result.current.save(1));
  expect(view.result.current).toMatchObject({ value: 14, saving: false, error: "auto_archive_days must be at most 3650" });
  await act(async () => { setStatus("a", { kind: "connecting" }); settingsFeed(feeds, "a").end?.("environment_offline"); });
  expect(view.result.current).toMatchObject({ kind: "live", value: 14, online: false, note: "Atlas is offline" });
  await act(async () => view.result.current.save(30));
  expect(call).toHaveBeenCalledTimes(1);
});
