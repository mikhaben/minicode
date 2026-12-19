import type { AgentMessage, HostSession } from "@minicode/protocol";
import { createManualScheduler } from "../scheduler";
import type { MockContext, MockSlices } from "../state";
import { getSession, onTurnEvent, queueAgentMessage, resumeScriptedTurns, saveSession, turnMethods, type TurnEvent } from "../turns";
import type { TurnScript } from "../turnScript";
import { localWorld, type FixtureWorld } from "../worldDescriptor";
import { dealMember, pickCast, WORKING, type Casting, type CastMember } from "./cast";
import { furnish, showcaseProject } from "./furnish";
import { random } from "./random";
import { combineScript, FOLLOW_UPS, type FollowUp, leadScript, memberScript, planScript, reportScript, storyScript, type Scene } from "./scripts";
import type { Story, StoryAgent, StoryProject } from "./story";

interface Crew { readonly story: Story; readonly project: StoryProject; readonly agents: readonly StoryAgent[]; readonly members: Map<string, StoryAgent>; heard: number }

export interface Showcase {
  readonly seed: number;
  readonly suggestions: readonly string[];
  readonly world: FixtureWorld;
  furnish(slices: MockSlices): void;
  open(ctx: MockContext): void;
}

const LIVE_PACE = 1, BACKGROUND_PACE = 3.5;
const SESSIONS_SHOWN = 22;
const UNSEEN_SHOWN = 3;
const WAITING_SHOWN = 2;
const SUGGESTIONS = 5;
const MASCOTS = ["frog", "robot", "cat", "rocket", "ghost", "octopus"] as const;
const COMMON = new Set("a an and are as at be but by can do for from get give have how i in is it its let make me my of on one or our out so that the them then they this to up us want we what when where with you your".split(" "));

const words = (text: string) => new Set((text.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? []).filter((word) => !COMMON.has(word)));
function closest(stories: readonly Story[], prompt: string): Story | undefined {
  const asked = words(prompt);
  const scored = stories.map((story) => {
    const known = words(`${story.title} ${story.prompt}`), shared = [...asked].filter((word) => known.has(word)).length;
    return { story, shared, share: shared / Math.max(1, Math.min(asked.size, known.size)) };
  }).sort((a, b) => b.share - a.share || b.shared - a.shared);
  const [best] = scored;
  return best && best.shared >= 2 && best.share >= 0.4 ? best.story : undefined;
}

export function createShowcase({ seed, now }: { seed: number; now: number }): Showcase {
  const cast = pickCast(seed), dice = random(seed ^ 0x9e3779b9), reserve = [...cast.reserve];
  const casting = new Map<string, Casting>(), crews = new Map<string, Crew>(), guests = new Set<string>(), opened = new Set<string>();
  const asked = new Map<string, Set<FollowUp>>();
  let ctx: MockContext | undefined, cue: TurnScript | undefined, live = false, refilling = false;

  const stage = () => {
    if (!ctx) throw new Error("the showcase is not open yet");
    return ctx;
  };
  const scene = (project: StoryProject, pace = BACKGROUND_PACE): Scene => ({ dice, pace, project });
  const command = () => ({ commandId: crypto.randomUUID() });
  const projectOf = (session: HostSession) => {
    const project = cast.projects.find((item) => item.id === session.projectId);
    if (!project) throw new Error(`the showcase has no project ${session.projectId}`);
    return project;
  };
  const perform = (script: TurnScript, act: () => void) => {
    cue = script;
    try { act(); } finally { cue = undefined; }
  };
  const send = (sessionId: string, text: string, script: TurnScript) => perform(script, () => { turnMethods["sessions.send"](stage(), { sessionId, text }, command()); });

  function dress(session: HostSession, window: number | null | undefined) {
    if (window) session.session.context = { used: dice.whole(14_000, 60_000), window };
  }

  function join(leadId: string, crew: Crew, agent: StoryAgent) {
    const ctx = stage(), lead = getSession(ctx, leadId);
    const { sessionId } = turnMethods["sessions.create"](ctx, {
      projectId: lead.projectId, harness: lead.session.harness, model: lead.session.model, modelSettings: lead.session.modelSettings ?? {}, runtimeMode: "full-access", presentation: { title: agent.name },
    }, command());
    const member = getSession(ctx, sessionId);
    member.attributes = { "module:agents": { mascot: MASCOTS[crew.members.size % MASCOTS.length]! } };
    member.session.parentSessionId = leadId;
    member.session.worktreeCwd = lead.session.worktreeCwd;
    dress(member, lead.session.context?.window);
    saveSession(ctx, member);
    crew.members.set(sessionId, agent);
    const task: AgentMessage = { version: 1, kind: "task", from: leadId, to: sessionId, body: agent.task, generation: 1, requestId: `task-${sessionId}` };
    perform(memberScript(scene(crew.project), crew.story, agent), () => queueAgentMessage(ctx, task, crypto.randomUUID()));
  }

  function report(memberId: string, agent: StoryAgent, event: TurnEvent) {
    const ctx = stage(), leadId = getSession(ctx, memberId).session.parentSessionId;
    if (!leadId || !ctx.slice("sessions").has(leadId)) return;
    const outcome: AgentMessage = { version: 1, kind: "outcome", status: event.kind === "stopped" ? "stopped" : "settled", from: memberId, to: leadId, body: event.kind === "stopped" ? "Stopped before finishing." : agent.report, generation: 1, requestId: `task-${memberId}`, deliveryId: `report-${event.runId}` };
    queueAgentMessage(ctx, outcome, crypto.randomUUID());
  }

  function enter(member: CastMember): string {
    const ctx = stage(), { project, story, role, model } = member, [, worktree] = showcaseProject(project).worktrees!;
    const { sessionId } = turnMethods["sessions.create"](ctx, {
      projectId: project.id, harness: model.harness, model: model.id, modelSettings: Object.fromEntries((model.settings ?? []).map((setting) => [setting.id, setting.value])),
      runtimeMode: member.runtimeMode, presentation: { title: story.title }, ...(member.worktree ? { worktreeCwd: worktree!.path } : {}),
    }, command());
    const session = getSession(ctx, sessionId);
    dress(session, model.contextWindow);
    saveSession(ctx, session);
    casting.set(sessionId, { story, project });
    if (member.pinned) ctx.slice("pins").add(sessionId);
    if (role === "lead") {
      const crew: Crew = { story, project, agents: story.agents ?? [], members: new Map(), heard: 0 };
      crews.set(sessionId, crew);
      send(sessionId, story.prompt, leadScript(scene(project, LIVE_PACE), story, crew.agents, (agent) => join(sessionId, crew, agent)));
    } else send(sessionId, story.prompt, storyScript(scene(project, role === "front" ? LIVE_PACE : BACKGROUND_PACE), story, { ask: role === "question", approve: role === "approval" }));
    return sessionId;
  }

  function titled(title: string, script: TurnScript): TurnScript {
    return script.map((step, index) => index === 1 ? { ...step, play: (at) => { at.session.session.title = title; return step.play(at); } } : step);
  }

  function improvise(session: HostSession, text: string): TurnScript {
    const { id } = session.session, project = projectOf(session), here = scene(project, LIVE_PACE), known = casting.get(id);
    const approve = session.session.runtimeMode === "supervised";
    guests.add(id);
    const story = closest(project.stories, text) ?? closest(cast.projects.flatMap((item) => item.stories), text);
    if (story && story !== known?.story) {
      casting.set(id, { story, project });
      const script = storyScript(here, story, { ask: !!story.ask, approve });
      return known ? script : titled(story.title, script);
    }
    const followUp = known && FOLLOW_UPS.find((item) => item.words.test(text));
    if (followUp) return followUp.script(here, known.story);
    const plan = planScript(here, text, approve);
    return known ? plan : titled(text.trim().split("\n")[0]!.slice(0, 60), plan);
  }

  function script(session: HostSession, text: string): TurnScript {
    if (cue) { const given = cue; cue = undefined; return given; }
    const crew = crews.get(session.session.id), [message] = session.session.blocks?.length ? [...crew?.members.entries() ?? []].filter(([id]) => text.includes(`from="${id}"`)) : [];
    if (!crew || !message) return improvise(session, text);
    crew.heard++;
    const left = crew.agents.length - crew.heard;
    if (left > 0) return reportScript(scene(crew.project), message[1], left);
    crews.delete(session.session.id);
    return combineScript(scene(crew.project), crew.story, message[1]);
  }

  const watched = (id: string) => !!stage().slice("sessionSinks").get(id)?.size;
  const roots = () => [...stage().slice("sessions").values()].filter((item) => !item.archived && !item.session.parentSessionId);
  const ours = (item: HostSession) => opened.has(item.session.id) && !guests.has(item.session.id) && !watched(item.session.id);
  const resting = (item: HostSession) => item.status === "idle" && !crews.has(item.session.id);

  function tidy() {
    const ctx = stage(), shown = roots(), pins = ctx.slice("pins");
    const oldest = shown.filter((item) => ours(item) && resting(item)).sort((a, b) => a.updatedAt - b.updatedAt);
    const unseen = oldest.filter((item) => (item.seenAt ?? 0) < item.updatedAt);
    for (const item of unseen.slice(0, Math.max(0, unseen.length - UNSEEN_SHOWN))) turnMethods["sessions.markSeen"](ctx, { projectId: item.projectId, sessionId: item.session.id });
    for (const item of oldest.filter((item) => !pins.has(item.session.id)).slice(0, Math.max(0, shown.length - SESSIONS_SHOWN)))
      turnMethods["sessions.update"](ctx, { projectId: item.projectId, sessionId: item.session.id, archived: true });
  }

  function refill() {
    const ctx = stage();
    const shown = roots(), waits = (item: HostSession) => !!ctx.slice("turns").get(item.session.id)?.gate;
    const led = new Set([...ctx.slice("sessions").values()].filter((item) => item.status === "running").map((item) => item.session.parentSessionId));
    const waiting = shown.filter(waits).length, working = shown.filter((item) => !waits(item) && (item.status === "running" || led.has(item.session.id))).length;
    if (working >= dice.whole(WORKING.low, WORKING.high)) return;
    const unasked = (id: string) => FOLLOW_UPS.filter((followUp) => !asked.get(id)?.has(followUp));
    const rested = shown.filter((item) => ours(item) && resting(item) && unasked(item.session.id).length);
    if (!reserve.length) {
      const onStage = new Set(shown.map((item) => casting.get(item.session.id)?.story));
      reserve.push(...dice.shuffle(cast.projects.flatMap((project) => project.stories.filter((story) => !onStage.has(story)).map((story) => ({ story, project })))));
    }
    if (rested.length && (!reserve.length || dice.chance(0.45))) {
      const id = dice.pick(rested).session.id, { story, project } = casting.get(id)!, followUp = dice.pick(unasked(id));
      asked.set(id, (asked.get(id) ?? new Set()).add(followUp));
      send(id, followUp.prompt, followUp.script(scene(project), story));
    } else if (reserve.length) {
      const next = reserve.shift()!;
      const role = !crews.size && next.story.agents ? "lead" : waiting < WAITING_SHOWN && next.story.ask && dice.chance(0.5) ? "question" : "working";
      opened.add(enter(dealMember(dice, next, role)));
    }
    tidy();
    refillSoon();
  }
  function refillSoon() {
    if (refilling || !live) return;
    refilling = true;
    stage().scheduler.setTimeout(() => { refilling = false; refill(); }, dice.whole(1_500, 5_000));
  }

  function rehearse(main: MockContext): string {
    const clock = createManualScheduler(), order = [...cast.members].sort((a, b) => b.ageMs - a.ageMs), origin = now - order[0]!.ageMs;
    ctx = { ...main, scheduler: { now: () => origin + clock.now(), setTimeout: clock.setTimeout } };
    const parts = order.map((member) => {
      clock.advance(now - member.ageMs - origin - clock.now());
      return { member, id: enter(member) };
    });
    clock.advance(now - origin - clock.now());
    for (const { member, id } of parts) {
      opened.add(id);
      const session = getSession(main, id);
      if (member.role === "idle") session.seenAt = session.updatedAt;
      main.slice("sessions").set(id, session);
    }
    const history = main.slice("sessionHistory");
    for (const [id, session] of main.slice("sessions")) history.set(id, new Map([[session.revision, structuredClone(session)]]));
    main.slice("notifications").rows.clear();
    ctx = main;
    return parts.find(({ member }) => member.role === "front")!.id;
  }

  return {
    seed,
    suggestions: dice.shuffle(reserve).slice(0, SUGGESTIONS).map(({ story, project }) => `${project.name}: ${story.prompt}`),
    world: { ...localWorld("demo"), projects: cast.projects.map(showcaseProject), script },
    furnish: (slices) => furnish(slices, cast.projects, now),
    open(main) {
      onTurnEvent(main, (event) => {
        if (event.kind === "waiting_approval" || event.kind === "waiting_answer") { refillSoon(); return; }
        for (const crew of crews.values()) {
          const agent = crew.members.get(event.sessionId);
          if (agent) report(event.sessionId, agent, event);
        }
        refillSoon();
      });
      const front = getSession(main, rehearse(main)), { session } = front;
      const { id, cwd, harness, model, modelSettings, runtimeMode, title } = session;
      main.slice("documents").set("workspace.snapshot.v1", { key: "workspace.snapshot.v1", updatedAt: now, value: {
        tabs: [{ kind: "session", id: "deck-showcase", layout: { type: "leaf", id }, focusedId: id, editorPanes: [] }], activeTabId: "deck-showcase", projectCwd: cwd, projectTerminals: [],
        sessions: [{ id, cwd, harness, model, modelSettings, runtimeMode, title, backend: { sessionId: id, projectId: front.projectId } }],
      } });
      live = true;
      resumeScriptedTurns(main);
      refillSoon();
    },
  };
}
