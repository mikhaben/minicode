import { isKnownBlock, type AgentStep, type KnownBlock, type ToolBlock, type ToolPreview } from "@minicode/protocol";
import type { TurnGate, TurnScript, TurnStage, TurnStep } from "../turnScript";
import type { Random } from "./random";
import type { StoryAgent, StoryQuestion } from "./story";

const STREAM_MS = 110;
const STREAM_WORDS = 3;
const PREVIEW_LINES = 6;
const PREVIEW_CHARS = 120;

type Tool = Omit<ToolBlock, "id" | "status">;
export type AgentTool = Pick<AgentStep, "text" | "toolKind">;

function blocks(stage: TurnStage): KnownBlock[] {
  return (stage.session.session.blocks ?? []).filter(isKnownBlock);
}
function put(stage: TurnStage, block: KnownBlock) {
  const list = blocks(stage), at = list.findIndex((item) => item.id === block.id);
  if (at < 0) list.push(block); else list[at] = block;
  stage.session.session.blocks = list;
}
function settleText(stage: TurnStage) {
  stage.session.session.blocks = blocks(stage).map((block) => (block.role === "assistant" || block.role === "reasoning") && block.streaming ? { ...block, streaming: false } : block);
}
function read<Role extends KnownBlock["role"]>(stage: TurnStage, role: Role, id: string): Extract<KnownBlock, { role: Role }> {
  const block = blocks(stage).find((item): item is Extract<KnownBlock, { role: Role }> => item.role === role && item.id === id);
  if (!block) throw new Error(`the script lost its ${role} block ${id}`);
  return block;
}
function fill(stage: TurnStage, tokens: number) {
  const { context } = stage.session.session;
  if (context?.window) stage.session.session.context = { ...context, used: Math.min(Math.round(context.window * 0.8), context.used + tokens) };
}

export function editPreview(path: string, before: string, after: string): ToolPreview {
  const split = (text: string) => text.replace(/\n$/, "").split("\n");
  const removed = split(before), added = split(after);
  while (removed.length && added.length && removed[0] === added[0]) { removed.shift(); added.shift(); }
  while (removed.length && added.length && removed[removed.length - 1] === added[added.length - 1]) { removed.pop(); added.pop(); }
  const cut = (text: string) => text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS - 1)}…` : text;
  const lines = [...removed.slice(0, 2).map((text) => ({ kind: "del" as const, text: cut(text) })), ...added.map((text) => ({ kind: "add" as const, text: cut(text) }))];
  return { kind: "write", path, additions: added.length, deletions: removed.length, lines: lines.slice(0, PREVIEW_LINES) };
}

export class Score {
  private readonly steps: TurnStep[] = [];
  private ids = 0;
  private list?: { id: (stage: TurnStage) => string; key: string; title: string; items: readonly string[] };

  constructor(private readonly dice: Random, private readonly pace: number) {}

  get script(): TurnScript { return this.steps; }

  step(waitMs: number, play: (stage: TurnStage) => TurnGate | void): this {
    this.steps.push({ wait: Math.round(waitMs), play: (stage) => play(stage) ?? undefined });
    return this;
  }
  pause(low: number, high: number): number { return this.dice.between(low, high) * this.pace; }
  private id(): (stage: TurnStage) => string {
    const suffix = ++this.ids;
    return (stage) => `${stage.runId}-${suffix}`;
  }

  text(role: "assistant" | "reasoning", content: string | ((stage: TurnStage) => string)): this {
    const id = this.id(), sample = typeof content === "string" ? content : undefined;
    const pieces = (text: string) => text.match(/\S+\s*/g) ?? [];
    const full = (stage: TurnStage) => sample ?? (content as (stage: TurnStage) => string)(stage);
    const count = Math.ceil(pieces(sample ?? "x ".repeat(12)).length / STREAM_WORDS);
    for (let index = 1; index <= count; index++) {
      this.steps.push({
        wait: index === 1 ? Math.round(this.pause(500, 1100)) : STREAM_MS, streams: true,
        play(stage) {
          if (index === 1) settleText(stage);
          const words = pieces(full(stage));
          put(stage, { id: id(stage), role, text: index === count ? words.join("") : words.slice(0, index * STREAM_WORDS).join("").trimEnd(), streaming: index < count });
          fill(stage, 40);
          return undefined;
        },
      });
    }
    return this;
  }

  tool(tool: Tool | ((stage: TurnStage) => Tool), { low, high }: { low: number; high: number }, done?: (stage: TurnStage) => Partial<Tool>, gate?: "approval"): this {
    const id = this.id(), of = (stage: TurnStage) => typeof tool === "function" ? tool(stage) : tool;
    this.step(this.pause(300, 800), (stage) => {
      settleText(stage);
      const { preview, ...started } = of(stage);
      put(stage, { id: id(stage), role: "tool", ...started, status: "running", ...(gate ? { approval: { requestId: `${id(stage)}/approval` } } : {}), ...(preview ? { preview: { ...preview, output: undefined } } : {}) });
      return gate;
    });
    return this.step(this.pause(low, high), (stage) => {
      const open = read(stage, "tool", id(stage));
      if (open.status === "cancelled") return;
      const { preview } = of(stage);
      put(stage, { ...open, ...(preview ? { preview } : {}), ...done?.(stage), status: "completed" });
      fill(stage, 1200);
    });
  }

  tasks(title: string, items: readonly string[]): this {
    this.list = { id: this.id(), key: `tasks-${this.ids}`, title, items };
    return this.advance(0);
  }
  advance(done: number): this {
    const { list } = this;
    if (!list) return this;
    return this.step(0, (stage) => put(stage, {
      id: list.id(stage), role: "tasks", key: list.key, text: list.title,
      items: list.items.map((text, index) => ({ id: `${index}`, text, status: index < done ? "completed" : index === done ? "in_progress" : "pending" })),
    }));
  }

  agents(agents: readonly StoryAgent[], model: string, tools: (agent: StoryAgent) => readonly AgentTool[]): this {
    const runs = agents.map((agent) => ({ agent, id: this.id(), steps: tools(agent), played: 0 }));
    for (const [index, { agent, id }] of runs.entries()) {
      this.step(index ? this.pause(350, 700) : this.pause(500, 900), (stage) => {
        settleText(stage);
        put(stage, { id: id(stage), role: "tool", title: agent.name, kind: "agent", callId: id(stage), status: "running", agentRun: { name: agent.name, model, prompt: agent.task, steps: [] } });
      });
    }
    const open = [...runs];
    while (open.length) {
      const run = this.dice.pick(open), at = run.played++, step = run.steps[at];
      const update = (stage: TurnStage, finish: boolean, add: AgentStep) => {
        const block = read(stage, "tool", run.id(stage));
        const steps = [...block.agentRun!.steps.map((item) => item.kind === "tool" ? { ...item, status: "completed" } : item), add];
        put(stage, { ...block, agentRun: { ...block.agentRun!, steps }, ...(finish ? { status: "completed", detail: run.agent.report } : {}) });
        fill(stage, 300);
      };
      if (step) this.step(this.pause(700, 1500), (stage) => update(stage, false, { id: `${run.id(stage)}-${at}`, kind: "tool", text: step.text, toolKind: step.toolKind, status: "running" }));
      else {
        this.step(this.pause(900, 1800), (stage) => update(stage, true, { id: `${run.id(stage)}-report`, kind: "message", text: run.agent.report }));
        open.splice(open.indexOf(run), 1);
      }
    }
    return this;
  }

  ask(question: StoryQuestion): this {
    return this.step(this.pause(700, 1400), (stage) => {
      settleText(stage);
      stage.session.session.pendingQuestion = { requestId: `${stage.runId}/question`, title: question.title, questions: [{
        id: "choice", prompt: question.prompt, multiSelect: false, allowCustom: true,
        options: question.options.map(([label, description], index) => ({ id: `option-${index}`, label, description })),
      }] };
      return "answer";
    });
  }
}
