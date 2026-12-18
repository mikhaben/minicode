import { expect, it } from "vitest";
import type { HostProject } from "@minicode/protocol";
import { HostError } from "../errors";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";

function host(scenario: "demo" | "empty" = "demo") {
  const scheduler = createManualScheduler();
  return Object.assign(createMockHost({ scenario, scheduler, validate: createWireValidator() }), { scheduler });
}

async function refusal(call: Promise<unknown>) {
  const error = await call.then(() => undefined, (caught: unknown) => caught);
  expect(error).toBeInstanceOf(HostError);
  return (error as HostError).wire!;
}

// Catches a mock that accepts any project edit, so the apps' error paths never run against it.
it("projects.update refuses what the backend refuses, with its reasons and limits", async () => {
  const mock = host();
  const projectId = (await mock.call("projects.list", {}))[0]!.id;
  expect((await refusal(mock.call("projects.update", { projectId: "nope" }))).reason).toBe("project_not_found");
  expect((await refusal(mock.call("projects.update", { projectId, colorIndex: 2, customColor: "#aabbcc" }))).reason).toBe("invalid_color");
  expect((await refusal(mock.call("projects.update", { projectId, customColor: "red" }))).reason).toBe("invalid_color");
  expect((await refusal(mock.call("projects.update", { projectId, label: " ", }))).reason).toBe("invalid_label");
  expect((await refusal(mock.call("projects.update", { projectId, mascot: "Fox" }))).reason).toBe("invalid_mascot");
  const long = await refusal(mock.call("projects.update", { projectId, label: "x".repeat(101) }));
  expect(long.code).toBe("limit_exceeded");
  expect(long.message).toMatch(/label_chars=100, asked for 101$/);
  expect((await refusal(mock.call("projects.update", { projectId, colorIndex: 64 }))).message).toMatch(/color_index=63, asked for 64$/);
});

// Catches an update the projects topic never pushes, or a color that keeps its other form.
it("projects.update saves fields, swaps colors and publishes on the projects topic", async () => {
  const mock = host();
  const seen: HostProject[][] = [];
  const subscription = mock.subscribe("projects", {}, { snapshot: (list) => seen.push(list), event: (list) => seen.push(list) });
  mock.scheduler.advance(0);
  const projectId = seen[0]![0]!.id;
  await mock.call("projects.update", { projectId, label: " Atlas ", customColor: "#aabbcc", archived: true });
  const saved = await mock.call("projects.update", { projectId, colorIndex: 4 });
  expect(saved).toMatchObject({ label: "Atlas", colorIndex: 4, archived: true });
  expect(saved.customColor).toBeUndefined();
  mock.scheduler.advance(0);
  expect(seen.at(-1)!.find((project) => project.id === projectId)).toMatchObject({ colorIndex: 4 });
  const cleared = await mock.call("projects.update", { projectId, clearLabel: true, clearColor: true, archived: false });
  expect(cleared.label ?? cleared.colorIndex ?? cleared.archived).toBeUndefined();
  subscription.close();
});

// Catches a mock whose lookups list folders the user never added, or whose Add forks a second project.
it("projects.open registers a new folder unlisted and projects.add lists it under the same id", async () => {
  const mock = host("empty");
  const seen: HostProject[][] = [];
  const subscription = mock.subscribe("projects", {}, { snapshot: (list) => seen.push(list), event: (list) => seen.push(list) });
  mock.scheduler.advance(0);
  const work = await mock.call("projects.open", { cwd: "/tmp/agent-work" });
  expect(work.unlisted).toBe(true);
  mock.scheduler.advance(0);
  expect(seen.at(-1)!.map((project) => [project.cwd, project.unlisted])).toEqual([["/tmp/agent-work", true]]);
  const added = await mock.call("projects.add", { cwd: "/tmp/agent-work" });
  expect(added).toEqual({ id: work.id, cwd: "/tmp/agent-work", name: "agent-work" });
  expect(await mock.call("projects.open", { cwd: "/tmp/agent-work" })).toEqual(added);
  expect(await mock.call("projects.add", { cwd: "/tmp/new" })).not.toHaveProperty("unlisted");
  mock.scheduler.advance(0);
  expect(seen.at(-1)!.map((project) => [project.cwd, project.unlisted])).toEqual([["/tmp/agent-work", undefined], ["/tmp/new", undefined]]);
  expect((await refusal(mock.call("projects.add", { cwd: "relative" }))).reason).toBe("path_not_absolute");
  subscription.close();
});

// Catches model settings maps the backend refuses being saved anyway.
it("settings.set caps each harness's model settings as the backend does", async () => {
  const mock = host("empty");
  const many = Object.fromEntries(Array.from({ length: 21 }, (_, index) => [`k${index}`, "v"]));
  const tooMany = await refusal(mock.call("settings.set", { key: "models.lastUsed", value: { settingsByHarness: { claude: many } } }));
  expect(tooMany.message).toMatch(/model_settings=20, asked for 21$/);
  const tooLong = await refusal(mock.call("settings.set", { key: "models.defaults", value: { defaultModels: {}, defaultModelSettings: { codex: { effort: "x".repeat(129) } } } }));
  expect(tooLong.message).toMatch(/model_setting_chars=128, asked for 129$/);
  expect((await refusal(mock.call("settings.set", { key: "models.defaults", value: { defaultModels: {}, defaultModelSettings: { codex: { "1bad": "v" } } } }))).code).toBe("bad_request");
  expect((await mock.call("settings.set", { key: "models.pickerHidden", value: ["opencode"] })).saved).toEqual({ key: "models.pickerHidden", value: ["opencode"] });
});

// Catches usage answers without the time the backend read them (B2.4).
it("usage.get answers with the served usage and when it was read", async () => {
  const mock = host();
  const result = await mock.call("usage.get", { source: { kind: "place", provider: "claude", placeId: "default" } });
  expect(result.kind === "fetch" && typeof result.usage.fetchedAt).toBe("number");
  expect(result.kind === "fetch" && result.usage.windows.map(window => window.label)).toEqual(["Weekly"]);
});

// Anthropic removed Ultra's 5-hour limit. Defect: the mock stops showing a weekly-only login, or takes the parked Max login's 5-hour away with it.
it("the demo's Ultra login has only its week, and the parked Max login keeps its 5-hour", async () => {
  const mock = host();
  const labels = async (source: Parameters<typeof mock.call<"usage.get">>[1]["source"]) => {
    const result = await mock.call("usage.get", { source });
    return result.kind === "fetch" ? result.usage.windows.map(window => window.label) : [];
  };
  expect(await labels({ kind: "place", provider: "claude", placeId: "default" })).toEqual(["Weekly"]);
  expect(await labels({ kind: "pool", provider: "claude", accountId: "parked" })).toEqual(["5-hour", "Weekly"]);
});


// Daemon parity (`served-usage-v1`, backend 541159f3). Defects: a watched source is never read
// unless a client asks, is read again sooner than five minutes after a read, or keeps being read
// once nobody watches.
it("a watched usage source is read at once, every five minutes, and not after the last watcher leaves", async () => {
  const mock = host();
  const source = { kind: "place", provider: "claude", placeId: "default" } as const;
  const items: unknown[] = [];
  const first = mock.subscribe("usage", { source }, { snapshot: item => items.push(item), event: item => items.push(item) });
  const second = mock.subscribe("usage", { source }, { snapshot: () => {}, event: () => {} });
  mock.scheduler.advance(0);
  expect(items).toHaveLength(2);
  expect(items[0]).toBeNull();
  expect(items[1]).toMatchObject({ kind: "fetch", usage: { windows: [{ label: "Weekly" }] } });
  mock.scheduler.advance(5 * 60_000 - 1);
  expect(items).toHaveLength(2);
  mock.scheduler.advance(1);
  expect(items).toHaveLength(3);
  first.close();
  second.close();
  mock.scheduler.advance(60 * 60_000);
  expect(items).toHaveLength(3);
  const late: unknown[] = [];
  mock.subscribe("usage", { source }, { snapshot: item => late.push(item), event: item => late.push(item) });
  mock.scheduler.advance(0);
  expect(late).toHaveLength(2);
});
