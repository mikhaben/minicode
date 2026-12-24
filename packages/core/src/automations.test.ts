import { describe, expect, it, vi } from "vitest";
import { configureHost } from "@minicode/host";
import type { TurnFallback } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "@minicode/host/mock";
import { createWireValidator } from "@minicode/host/testing";
import {
  AUTOMATION_EVENTS,
  applyTriggers,
  automationFilterLabels,
  automationDestinationLabel,
  automationRunFallbackLine,
  automationScheduleLabel,
  automationScopeLabels,
  withAgentRequest,
  automationTriggerLabel,
  createAutomationTrigger,
  draftFromAutomation,
  formatAutomationRunAt,
  formatAutomationRunDuration,
  newAutomationDraft,
  listAutomationRuns,
  readAutomationDestination,
  viewAutomation,
  watchAutomations,
  withoutTarget,
  type Automation,
  type AutomationDestination,
} from "./automations";

const at = (value: string) => new Date(value).getTime();

describe("automation schedules", () => {
  // Defect: the schedule's time shown in a fixed format instead of the user's clock.
  it("describes weekly schedules on the user's clock", () => {
    const weekly = { scheduleKind: "weekly", minute: 0, time: "21:00", dayOfWeek: 1 } as Automation;
    expect(automationScheduleLabel(weekly, "24h")).toBe("Monday at 21:00");
    expect(automationScheduleLabel(weekly, "12h")).toMatch(/^Monday at .*9:00/);
  });

  it("starts a new draft in the project folder with full access, as the Rust rule does", () => {
    const draft = newAutomationDraft("/repo", "codex", "model");
    expect([draft.workspaceMode, draft.runtimeMode]).toEqual(["current", "full-access"]);
  });

  it("restores explicit trigger identities and filters when editing", () => {
    const initial = newAutomationDraft("/repo", "codex", "model");
    const triggers = [
      createAutomationTrigger("gitlab", "merge_request_opened", { id: "forge", repos: ["team/app"], actor: "me" }),
      createAutomationTrigger("time", "weekly", { id: "weekly", dayOfWeek: 4 }),
    ];
    const restored = draftFromAutomation({
      ...initial,
      id: "automation-id",
      triggerKind: "gitlab",
      triggerEvent: "merge_request_opened",
      triggers,
      nextRunAt: at("2026-09-21T09:00:00"),
      createdAt: at("2026-09-19T09:00:00"),
      updatedAt: at("2026-09-19T10:00:00"),
    });
    expect(restored.triggerKind).toBe("gitlab");
    expect(restored.triggerEvent).toBe("merge_request_opened");
    expect(restored.triggers).toEqual(triggers);
  });

  it("defaults missing model settings to an empty map", () => {
    const initial = newAutomationDraft("/repo", "codex", "model");
    const restored = draftFromAutomation({
      ...initial,
      id: "automation-id",
      modelSettings: undefined,
      nextRunAt: at("2026-09-21T09:00:00"),
      createdAt: at("2026-09-19T09:00:00"),
      updatedAt: at("2026-09-19T10:00:00"),
    });
    expect(restored.modelSettings).toEqual({});
  });

  it("keeps an explicit empty trigger list empty", () => {
    const initial = newAutomationDraft("/repo", "codex", "model");
    const restored = draftFromAutomation({
      ...initial,
      id: "automation-id",
      triggers: [],
      nextRunAt: at("2026-09-21T09:00:00"),
      createdAt: at("2026-09-19T09:00:00"),
      updatedAt: at("2026-09-19T10:00:00"),
    });
    expect(restored.triggers).toEqual([]);
  });

  it("syncs top-level fields from the earliest time trigger", () => {
    const draft = newAutomationDraft("/repo", "codex", "model");
    const github = createAutomationTrigger("github", "draft_opened");
    const weekly = createAutomationTrigger("time", "weekly", {
      time: "09:00",
      dayOfWeek: 1,
    });
    const next = applyTriggers(draft, [github, weekly]);
    expect(next.triggerKind).toBe("time");
    expect(next.triggerEvent).toBe("weekly");
    expect(next.scheduleKind).toBe("weekly");
    expect(next.triggers).toHaveLength(2);
  });

});

describe("event trigger filters", () => {
  it("names the events each forge offers", () => {
    expect(AUTOMATION_EVENTS.github.map((item) => item.event)).toEqual(["pull_request_opened", "draft_opened", "issue_opened", "review_requested", "assigned_to_me"]);
    expect(AUTOMATION_EVENTS.gitlab.map((item) => item.event)).toEqual(["merge_request_opened", "issue_opened", "assigned_to_me"]);
    expect(AUTOMATION_EVENTS.github.find((item) => item.event === "review_requested")?.label).toBe("Review requested from me");
  });

  // Defect: a set filter missing from the page, or a default one shown as if it narrowed the trigger.
  it("lists only the filters an event trigger narrows by", () => {
    const set = createAutomationTrigger("github", "review_requested", { actor: "alice", labels: ["bug", "ui"], ignoreBots: true, ignoreDrafts: true });
    expect(automationFilterLabels(set)).toEqual(["Author alice", "Labels bug, ui", "Ignores bots", "Ignores drafts"]);
    expect(automationFilterLabels(createAutomationTrigger("gitlab", "assigned_to_me", { ignoreBots: true }))).toEqual(["Ignores bots"]);
    expect(automationFilterLabels(createAutomationTrigger("github", "issue_opened"))).toEqual([]);
    expect(automationFilterLabels(createAutomationTrigger("github", "issue_opened", { actor: "" }))).toEqual([]);
    expect(automationFilterLabels(createAutomationTrigger("time", "daily", { actor: "alice", labels: ["bug"], ignoreBots: true }))).toEqual([]);
  });

  it("names each trigger's condition, a cron expression, an unlisted forge event and an unsupported kind included", () => {
    expect(automationTriggerLabel(createAutomationTrigger("time", "cron", { scheduleKind: "cron", cron: "0 9 * * 1-5" }), "24h")).toBe("Cron 0 9 * * 1-5");
    expect(automationTriggerLabel(createAutomationTrigger("time", "weekly", { scheduleKind: "weekly", dayOfWeek: 3, time: "14:30" }), "12h")).toBe("Wednesday at 2:30 PM");
    expect(automationTriggerLabel(createAutomationTrigger("github", "review_requested"), "24h")).toBe("Review requested from me");
    expect(automationTriggerLabel(createAutomationTrigger("gitlab", "pipeline_failed"), "24h")).toBe("GitLab pipeline_failed");
    expect(automationTriggerLabel(createAutomationTrigger("unknown", "", { scheduleKind: "daily" }), "24h")).toBe("Unsupported trigger");
    expect(automationTriggerLabel(createAutomationTrigger("jira", "issue_created"), "24h")).toBe("Unsupported trigger: jira");
  });

  it("names the repositories and branch an event trigger is limited to", () => {
    expect(automationScopeLabels(createAutomationTrigger("github", "pull_request_opened", { repos: ["acme/app", "acme/api"], branch: "main" }))).toEqual(["Repositories acme/app, acme/api", "Branch main"]);
    expect(automationScopeLabels(createAutomationTrigger("gitlab", "issue_opened", { repo: "group/tool" }))).toEqual(["Repository group/tool"]);
    expect(automationScopeLabels(createAutomationTrigger("github", "issue_opened", { repos: ["acme/app"], repo: "acme/app" }))).toEqual(["Repository acme/app"]);
    expect(automationScopeLabels(createAutomationTrigger("github", "issue_opened"))).toEqual([]);
    expect(automationScopeLabels(createAutomationTrigger("time", "daily", { repos: ["acme/app"], branch: "main" }))).toEqual([]);
  });

  it("starts a trigger with no filters", () => {
    expect(createAutomationTrigger("github", "pull_request_opened")).toMatchObject({ actor: "anyone", labels: [], ignoreBots: false, ignoreDrafts: false });
  });
});

describe("cron triggers", () => {
  // Defect: a cron trigger shows as a weekly one, or a save drops its expression, so the daemon
  // refuses the next pause.
  it("labels the expression and keeps it through a draft", () => {
    expect(automationScheduleLabel({ scheduleKind: "cron", minute: 0, time: "09:00", dayOfWeek: 1, cron: "*/15 * * * *" }, "24h")).toBe("Cron */15 * * * *");
    const trigger = createAutomationTrigger("time", "cron", { cron: "0 8 1 * *" });
    expect(trigger).toMatchObject({ scheduleKind: "cron", cron: "0 8 1 * *" });
    const draft = applyTriggers(newAutomationDraft("/tmp/project"), [trigger]);
    expect(draft).toMatchObject({ scheduleKind: "cron", cron: "0 8 1 * *" });
  });
});

describe("automation run display", () => {
  // Defects: a run's time ignoring the user's clock, or a missing timestamp rendered as a date.
  it("formats the triggered timestamp as its day and time on the user's clock", () => {
    const stamp = new Date(2026, 8, 19, 13, 36).getTime();
    expect(formatAutomationRunAt(stamp, new Date(2026, 8, 19, 18, 0).getTime(), "24h")).toBe("Today 13:36");
    expect(formatAutomationRunAt(stamp, new Date(2026, 8, 20, 9, 0).getTime(), "12h")).toMatch(/^Yesterday .*1:36/);
    expect(formatAutomationRunAt(0, stamp, "24h")).toBe("—");
  });

  it("summarizes run duration the way the history list does", () => {
    const createdAt = at("2026-09-19T13:00:00");
    expect(
      formatAutomationRunDuration({
        status: "pending",
        createdAt,
      }),
    ).toBe("—");
    expect(
      formatAutomationRunDuration({
        status: "failed",
        createdAt,
        startedAt: createdAt,
        completedAt: createdAt + 20_000,
      }),
    ).toBe("< 1m");
    expect(
      formatAutomationRunDuration({
        status: "succeeded",
        createdAt,
        startedAt: createdAt,
        completedAt: createdAt + 5 * 60_000,
      }),
    ).toBe("5m");
    expect(
      formatAutomationRunDuration(
        {
          status: "running",
          createdAt,
          startedAt: createdAt,
        },
        createdAt + 90_000,
      ),
    ).toBe("1m");
  });

  // Model-fallback plan D398. Defects: run history naming the automation's model for a run another model finished, or a line on a run that never switched.
  it("names the model that finished a run that fell back, and why", () => {
    const model = (id: string, name: string) => ({ harness: "claude", id, name });
    const fallback = (from: ReturnType<typeof model>, to: ReturnType<typeof model>, reason: TurnFallback["reason"]) =>
      ({ reason, from, to, continuedAs: "block" });
    const sonnet = model("claude:sonnet-5", "Claude Sonnet 5");
    const haiku = model("claude:haiku-5-5", "Claude Haiku 5.5");
    const gpt = model("codex:gpt-5", "GPT-5");
    expect(automationRunFallbackLine({})).toBeUndefined();
    expect(automationRunFallbackLine({ fallbacks: [fallback(sonnet, haiku, "overloaded")] }))
      .toBe("Ran on Claude Haiku 5.5 · Claude Sonnet 5 overloaded");
    expect(automationRunFallbackLine({ fallbacks: [fallback(sonnet, haiku, "overloaded"), fallback(haiku, gpt, "usageLimit")] }))
      .toBe("Ran on GPT-5 · Claude Haiku 5.5 out of usage");
    expect(automationRunFallbackLine({ fallbacks: [fallback(gpt, gpt, "unreachable")] }))
      .toBe("Retried on GPT-5 after a connection timeout");
    expect(automationRunFallbackLine({ fallbacks: [fallback({ ...gpt, harness: "pi" }, gpt, "unreachable")] }))
      .toBe("Ran on GPT-5 · GPT-5 unreachable");
  });
});

describe("automation host helpers", () => {
  function setup() {
    const scheduler = createManualScheduler();
    const source = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
    configureHost(source);
    scheduler.advance(0);
    return { scheduler, source };
  }

  it("watches the list with absent defaults filled in until stopped", async () => {
    const { scheduler, source } = setup();
    const lists: Automation[][] = [];
    const stop = watchAutomations((rows) => lists.push(rows));
    scheduler.advance(0);
    expect(lists[0]?.[0]).toMatchObject({ id: "daily-review", triggerEvent: "", enabled: true, reuseSession: false });
    await source.call("automations.delete", { id: "daily-review" });
    scheduler.advance(0);
    expect(lists.at(-1)).toEqual([]);
    const seen = lists.length;
    stop();
    await source.call("automations.upsert", { automation: { ...draftFromAutomation(lists[0]![0]!), id: "later" } });
    scheduler.advance(0);
    expect(lists).toHaveLength(seen);
  });

  // Defect: a draft copies fields one by one and leaves the target out, so pausing a routine makes it start sessions.
  it("keeps the target session through a draft, a save and a pause", async () => {
    const { scheduler, source } = setup();
    const project = (await source.call("projects.list", {}))[0]!;
    const { sessionId } = await source.call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" }, { commandId: "home" });
    const lists: Automation[][] = [];
    const stop = watchAutomations((rows) => lists.push(rows));
    scheduler.advance(0);
    const draft = { ...draftFromAutomation(lists[0]![0]!), id: "routine", cwd: project.cwd, workspaceMode: "current" as const, reuseSession: false, targetSessionId: sessionId };
    await source.call("automations.upsert", { automation: draft });
    scheduler.advance(0);
    const saved = lists.at(-1)!.find((row) => row.id === "routine")!;
    expect(saved.targetSessionId).toBe(sessionId);
    const paused = { ...draftFromAutomation(saved), id: "routine", enabled: false };
    expect(paused.targetSessionId).toBe(sessionId);
    await source.call("automations.upsert", { automation: paused, mustExist: true });
    scheduler.advance(0);
    expect(lists.at(-1)!.find((row) => row.id === "routine")).toMatchObject({ enabled: false, targetSessionId: sessionId });
    stop();
  });

  // Defect: a normalizer or an upsert that copies trigger fields one by one drops a filter on save-and-reopen.
  it("keeps actor, labels and both switches through a save, a reopen and a pause", async () => {
    const { scheduler, source } = setup();
    const lists: Automation[][] = [];
    const stop = watchAutomations((rows) => lists.push(rows));
    scheduler.advance(0);
    const filters = { actor: "alice", labels: ["bug", "p1"], ignoreBots: true, ignoreDrafts: true };
    const trigger = createAutomationTrigger("github", "review_requested", { id: "forge", repos: ["team/app"], ...filters });
    const draft = applyTriggers({ ...draftFromAutomation(lists[0]![0]!), id: "filtered" }, [trigger]);
    await source.call("automations.upsert", { automation: draft });
    scheduler.advance(0);
    const saved = lists.at(-1)!.find((row) => row.id === "filtered")!;
    expect(saved.triggers[0]).toMatchObject({ event: "review_requested", ...filters });
    const paused = { ...draftFromAutomation(saved), enabled: false };
    expect(paused.triggers[0]).toMatchObject(filters);
    await source.call("automations.upsert", { automation: paused, mustExist: true });
    scheduler.advance(0);
    expect(lists.at(-1)!.find((row) => row.id === "filtered")!.triggers[0]).toMatchObject(filters);
    stop();
  });

  it("fills the filters of a trigger an older daemon saved without them", () => {
    const row = { ...newAutomationDraft("/repo", "codex", "model"), id: "old", createdAt: 1, updatedAt: 1, triggers: [{ kind: "github", event: "issue_opened" }] };
    expect(viewAutomation(row as never).triggers[0]).toMatchObject({ actor: "anyone", labels: [], ignoreBots: false, ignoreDrafts: false });
  });

  it("keeps the saved fallback list through a draft", () => {
    const row = { ...newAutomationDraft("/repo", "codex", "model"), id: "old", createdAt: 1, updatedAt: 1 };
    expect(draftFromAutomation(viewAutomation({ ...row, fallbackModels: [] } as never)).fallbackModels).toEqual([]);
    expect(draftFromAutomation(viewAutomation(row as never)).fallbackModels).toBeUndefined();
  });

  it("refuses what the daemon refuses on a trigger", async () => {
    const { scheduler, source } = setup();
    const lists: Automation[][] = [];
    const stop = watchAutomations((rows) => lists.push(rows));
    scheduler.advance(0);
    const save = (event: string, kind: "github" | "time", extras: object) =>
      source.call("automations.upsert", { automation: applyTriggers({ ...draftFromAutomation(lists[0]![0]!), id: "refused" }, [createAutomationTrigger(kind, event, extras)]) });
    await expect(save("draft_opened", "github", { ignoreDrafts: true })).rejects.toMatchObject({ wire: { reason: "invalid_trigger" } });
    await expect(save("issue_opened", "github", { ignoreDrafts: true })).rejects.toMatchObject({ wire: { reason: "invalid_trigger" } });
    await expect(save("daily", "time", { labels: ["bug"] })).rejects.toMatchObject({ wire: { reason: "invalid_trigger" } });
    await expect(save("pull_request_opened", "github", { labels: Array.from({ length: 21 }, (_, index) => `l${index}`) })).rejects.toMatchObject({ wire: { limit: { name: "max_trigger_labels", max: 20, actual: 21 } } });
    await expect(save("daily", "time", { labels: [], ignoreBots: false, ignoreDrafts: false })).resolves.toBeDefined();
    stop();
  });

  // Plan task 3.2. Defect: an edit from an app drops what an agent set, which the app has no control for.
  it("an edit sends back every option only an agent sets, and clearing the target saves none", async () => {
    const { scheduler, source } = setup();
    const lists: Automation[][] = [];
    const stop = watchAutomations((rows) => lists.push(rows));
    scheduler.advance(0);
    const agentSet = { worktreeBase: "main", title: "Daily review", agentMode: "off" as const, mascot: "frog", creatorSessionId: "agent-1" };
    await source.call("automations.upsert", { automation: { ...lists[0]![0]!, id: "kept", ...agentSet } });
    scheduler.advance(0);
    const saved = lists.at(-1)!.find((row) => row.id === "kept")!;
    const renamed = { ...draftFromAutomation(saved), id: "kept", name: "Renamed" };
    expect(await source.call("automations.upsert", { automation: renamed, mustExist: true })).toMatchObject({ name: "Renamed", ...agentSet });
    const { targetSessionId } = withoutTarget({ ...renamed, targetSessionId: "gone" });
    expect(targetSessionId).toBeUndefined();
    stop();
  });

  // Plan task 3.2. Defects: a deleted session reads as a live one, or a session the machine can't answer for reads as deleted.
  it("names where runs go: a new session, the session's title, or a deleted session", async () => {
    const { scheduler, source } = setup();
    const project = (await source.call("projects.list", {}))[0]!;
    const { sessionId } = await source.call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised", presentation: { title: "Release chat" } }, { commandId: "target" });
    const read = async (id: string | undefined) => {
      let value: AutomationDestination | undefined;
      const close = readAutomationDestination(id, (next) => { value = next; });
      scheduler.advance(0); await Promise.resolve(); scheduler.advance(0);
      close();
      return automationDestinationLabel(value!);
    };
    expect(await read(undefined)).toBe("New session");
    expect(await read(sessionId)).toBe("Release chat");
    await source.call("sessions.update", { projectId: project.id, sessionId, archived: true }, { commandId: "archive" });
    expect(await read(sessionId)).toBe("Release chat");
    expect(await read("no-such-session")).toBe("Deleted session");
    expect(automationDestinationLabel({ kind: "unavailable" })).toBe("A session");
  });

  // Defect: an ended list reports only its message, so a client can't put the reason in plain words.
  it("reports an ended list with its end reason", () => {
    const errors: [string, string | undefined][] = [];
    watchAutomations(() => {}, (message, reason) => errors.push([message, reason]), "atlas", (_topic, _params, handlers) => {
      handlers.end?.("forbidden");
      return { close() {}, restart() {}, input() {} };
    });
    expect(errors).toEqual([["Automations unavailable: forbidden", "forbidden"]]);
  });

  it("drops only the automation that cannot be shown and keeps the rest", () => {
    const { scheduler, source } = setup();
    const corrupting = Object.create(source);
    corrupting.subscribe = (topic: string, params: unknown, sink: { snapshot: (rows: any[], cursor?: string) => void }) =>
      source.subscribe(topic as never, params as never, { ...sink, snapshot: (rows: any[], cursor?: string) => sink.snapshot([...rows, { ...rows[0], id: "broken", harness: "nope" }], cursor) } as never);
    configureHost(corrupting);
    const lists: Automation[][] = [];
    const errors: string[] = [];
    const stop = watchAutomations((rows) => lists.push(rows), (message) => errors.push(message));
    scheduler.advance(0);
    stop();
    expect(lists[0]?.map((row) => row.id)).toEqual(["daily-review"]);
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("broken");
  });

  it("lists the runs of one automation", async () => {
    const { scheduler, source } = setup();
    const pending = source.call("automations.runNow", { id: "daily-review" }, { commandId: "run" });
    scheduler.advance(0);
    const run = await pending;
    const runs = await listAutomationRuns("daily-review", {});
    expect(runs.map((row) => row.id)).toContain(run.id);
    expect(await listAutomationRuns("unknown-id")).toEqual([]);
  });

  // Defect: a phone with several machines reads one machine's automations through a call without `env`, which no machine answers.
  it("reads the automations and runs of the machine it names", async () => {
    const { source } = setup();
    const subscribe = vi.spyOn(source, "subscribe"), call = vi.spyOn(source, "call");
    watchAutomations(() => {}, () => {}, "atlas")();
    await listAutomationRuns("daily-review", { env: "atlas" }).catch(() => []);
    expect(subscribe.mock.calls[0]?.[3]).toEqual({ env: "atlas" });
    expect(call.mock.calls.find((args) => args[0] === "automations.runs.list")?.[2]).toMatchObject({ env: "atlas" });
  });
});

it("adds an agent request after what the user had typed, never replacing it, and a second tap adds nothing", () => {
  const request = "Create an automation that ";
  expect(withAgentRequest("", request)).toBe(request);
  expect(withAgentRequest("  \n", request)).toBe(request);
  expect(withAgentRequest("Buy milk\n", request)).toBe(`Buy milk\n\n${request}`);
  expect(withAgentRequest(withAgentRequest("Buy milk", request), request)).toBe(`Buy milk\n\n${request}`);
  expect(withAgentRequest(`${request}runs lint`, request)).toBe(`${request}runs lint`);
});
