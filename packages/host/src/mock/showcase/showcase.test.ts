import { describe, expect, it } from "vitest";
import type { HostSession, HostSessionSummary } from "@minicode/protocol";
import type { HostDataSource } from "../../types";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { createShowcase, pickCast, STORY_PROJECTS, WORKING } from "./index";

const SEEDS = Array.from({ length: 200 }, (_, seed) => seed);
const MINUTE = 60_000;

function stage(seed: number, validate = false) {
  const scheduler = createManualScheduler();
  scheduler.advance(Date.UTC(2026, 11, 1, 15));
  const showcase = createShowcase({ seed, now: scheduler.now() });
  const host = createMockHost({ scenario: "demo", scheduler, showcase, ...(validate ? { validate: createWireValidator() } : {}) });
  return { scheduler, showcase, host, rows: () => listed(host) };
}
async function listed(host: HostDataSource): Promise<HostSessionSummary[]> {
  const projects = await host.call("projects.list", {});
  return (await Promise.all(projects.map(({ id }) => host.call("sessions.list", { projectId: id })))).flat().filter((row) => !row.archived);
}
const rootsOf = (rows: readonly HostSessionSummary[]) => rows.filter((row) => !row.parentSessionId);
function workingIn(rows: readonly HostSessionSummary[]) {
  const led = new Set(rows.filter((row) => row.status === "running").map((row) => row.parentSessionId));
  return rootsOf(rows).filter((row) => !row.needsInput && (row.status === "running" || led.has(row.id))).length;
}

function watch({ host, scheduler }: ReturnType<typeof stage>, sessionId: string) {
  let latest: HostSession | undefined;
  const read = () => {
    const subscription = host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") latest = sync.value; }, event() {} });
    scheduler.advance(0);
    subscription.close();
    if (!latest) throw new Error(`no snapshot of ${sessionId}`);
    return latest;
  };
  return (until: (session: HostSession) => boolean) => {
    for (let waited = 0; waited < 5 * MINUTE; waited += 500) {
      const session = read();
      if (until(session)) return session;
      scheduler.advance(500);
    }
    throw new Error(`session ${sessionId} never got there within 5 minutes; it is ${read().status}`);
  };
}
const spoken = ({ session }: HostSession) => (session.blocks ?? []).flatMap((block) => block.role === "assistant" ? [block.text] : []).join("\n");

async function ask(world: ReturnType<typeof stage>, projectId: string, text: string, runtimeMode: "auto" | "supervised" = "auto") {
  const { sessionId } = await world.host.call("sessions.create", { projectId, harness: "claude", model: "claude-opus-5-5", runtimeMode });
  await world.host.call("sessions.send", { sessionId, text });
  return { sessionId, until: watch(world, sessionId) };
}

describe("the story pool", () => {
  it("holds about a hundred different stories", () => {
    const stories = STORY_PROJECTS.flatMap((project) => project.stories);
    expect(stories.length).toBeGreaterThanOrEqual(90);
    expect(new Set(stories.map((story) => story.title)).size).toBe(stories.length);
    expect(new Set(stories.map((story) => story.prompt)).size).toBe(stories.length);
  });

  it("deals a full cast from every seed, repeats it for the same seed and changes it for another", () => {
    const titles = (seed: number) => pickCast(seed).members.map((member) => `${member.role} ${member.model.id} ${member.story.title}`).join("|");
    expect(new Set(SEEDS.map(titles)).size).toBe(SEEDS.length);
    for (const seed of SEEDS.slice(0, 20)) expect(titles(seed)).toBe(titles(seed));
    expect(new Set(SEEDS.map((seed) => pickCast(seed).working))).toEqual(new Set([5, 6, 7, 8]));
  });
});

describe("the recorded sidebar", () => {
  it("opens with five to eight sessions working and one or two waiting on you", async () => {
    for (const seed of SEEDS.slice(0, 40)) {
      const rows = await stage(seed).rows(), waiting = rootsOf(rows).filter((row) => row.needsInput).length;
      expect(workingIn(rows), `seed ${seed}`).toBeGreaterThanOrEqual(WORKING.low);
      expect(workingIn(rows), `seed ${seed}`).toBeLessThanOrEqual(WORKING.high);
      expect(waiting, `seed ${seed}`).toBeGreaterThanOrEqual(1);
      expect(waiting, `seed ${seed}`).toBeLessThanOrEqual(2);
    }
  });

  it("stays busy, bounded and valid on the wire through half an hour", async () => {
    const world = stage(3, true), seen = new Set<string>();
    let quiet = 0;
    for (let tick = 0; tick < 180; tick++) {
      world.scheduler.advance(10_000);
      const rows = await world.rows(), roots = rootsOf(rows);
      for (const row of roots) seen.add(row.title);
      if (workingIn(rows) < WORKING.low) quiet++;
      expect(workingIn(rows)).toBeLessThanOrEqual(WORKING.high);
      expect(roots.length).toBeLessThanOrEqual(24);
    }
    expect(quiet).toBeLessThan(18);
    expect(seen.size).toBeGreaterThan(40);
  });
});

describe("live agents", () => {
  it("starts agent sessions, then combines their reports in the session that started them", async () => {
    const world = stage(1);
    const lead = pickCast(1).members.find((member) => member.role === "lead")!, agents = lead.story.agents!;
    const row = (await world.rows()).find((item) => item.title === lead.story.title)!, names = new Set<string>();
    const until = watch(world, row.id);
    for (let second = 0; second < 60; second++) {
      for (const item of await world.rows()) if (item.parentSessionId === row.id) names.add(item.title);
      world.scheduler.advance(1_000);
    }
    expect(names).toEqual(new Set(agents.map((agent) => agent.name)));
    const done = spoken(until((session) => spoken(session).includes(lead.story.answer)));
    for (const agent of agents) expect(done).toContain(agent.report);
  });

  it("runs subagents inside a turn and finishes each with its report", async () => {
    const world = stage(2), project = pickCast(2).projects[0]!, story = project.stories.find((item) => item.agents && !item.ask)!;
    const { until } = await ask(world, project.id, story.prompt);
    const runs = (session: HostSession) => (session.session.blocks ?? []).flatMap((block) => block.role === "tool" && block.agentRun ? [block] : []);
    until((session) => runs(session).filter((run) => run.status === "running").length >= 2);
    const finished = until((session) => session.status === "idle");
    expect(runs(finished).map((run) => [run.status, run.detail])).toEqual(story.agents!.map((agent) => ["completed", agent.report]));
  });
});

describe("a session created on camera", () => {
  it("plays the story its prompt asks for, even when worded differently, and takes its title", async () => {
    const world = stage(4), project = pickCast(4).projects[0]!, story = project.stories.find((item) => !item.ask && !item.agents)!;
    const { until } = await ask(world, project.id, `${story.title.toLowerCase()}, please`);
    const done = until((session) => session.status === "idle");
    expect(done.session.title).toBe(story.title);
    expect(spoken(done)).toContain(story.answer);
  });

  it("answers a prompt outside the pool with a plan about that prompt", async () => {
    const world = stage(4), { until } = await ask(world, pickCast(4).projects[0]!.id, "Zebra quokka marmalade");
    const done = until((session) => session.status === "idle");
    expect(done.session.title).toBe("Zebra quokka marmalade");
    expect(JSON.stringify(done.session.blocks)).toContain("# Zebra quokka marmalade");
  });

  it("waits on its question and builds what you picked", async () => {
    const world = stage(5), project = pickCast(5).projects.find((item) => item.stories.some((story) => story.ask))!, story = project.stories.find((item) => item.ask)!;
    const { sessionId, until } = await ask(world, project.id, story.prompt);
    const open = until((session) => !!session.session.pendingQuestion), question = open.session.pendingQuestion!;
    await world.host.call("sessions.answer", { sessionId, runId: open.runId!, requestId: question.requestId, reply: { kind: "answered", answers: { choice: ["option-1"] } } });
    expect(spoken(until((session) => session.status === "idle"))).toContain(story.ask!.options[1]![0]);
  });

  it("holds a supervised change until you allow it, and stops when you stop it", async () => {
    const world = stage(6), project = pickCast(6).projects[0]!;
    const { sessionId, until } = await ask(world, project.id, "Zebra quokka marmalade", "supervised");
    const approval = (session: HostSession) => (session.session.blocks ?? []).flatMap((block) => block.role === "tool" && block.approval ? [block.approval] : [])[0];
    const held = until((session) => !!approval(session));
    expect(held.checkpoint?.files ?? []).toEqual([]);
    await world.host.call("sessions.approve", { sessionId, runId: held.runId!, requestId: approval(held)!.requestId, decision: "allow" });
    expect(until((session) => session.status === "idle").checkpoint?.files.map((file) => file.relative)).toEqual(["docs/plan.md"]);

    const second = await ask(world, project.id, project.stories[0]!.prompt);
    world.scheduler.advance(3_000);
    await world.host.call("sessions.cancel", { sessionId: second.sessionId });
    expect(second.until((session) => session.status === "idle").status).toBe("idle");
  });
});
