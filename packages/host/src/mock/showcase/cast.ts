import type { AgentModel, RuntimeMode } from "@minicode/protocol";
import { SESSION_MODELS } from "./models";
import { random, type Random } from "./random";
import type { Story, StoryProject } from "./story";
import { STORY_PROJECTS } from "./stories";

export type Role = "front" | "working" | "lead" | "question" | "approval" | "finished" | "idle";
export interface Casting { readonly story: Story; readonly project: StoryProject }
export interface CastMember extends Casting {
  readonly role: Role;
  readonly model: AgentModel;
  readonly runtimeMode: RuntimeMode;
  readonly ageMs: number;
  readonly worktree: boolean;
  readonly pinned: boolean;
}
export interface Cast {
  readonly projects: readonly StoryProject[];
  readonly members: readonly CastMember[];
  readonly reserve: readonly Casting[];
  readonly working: number;
}

const PROJECTS = 5;
const SESSIONS = 18;
const PINNED = 2;
export const WORKING = { low: 5, high: 8 } as const;
const MINUTE = 60_000, HOUR = 60 * MINUTE;

const AGE: Record<Role, (dice: Random) => number> = {
  front: (dice) => dice.between(11_000, 14_000),
  working: (dice) => dice.between(8_000, 32_000),
  lead: (dice) => dice.between(17_000, 24_000),
  question: (dice) => dice.between(2 * MINUTE, 9 * MINUTE),
  approval: (dice) => dice.between(2 * MINUTE, 6 * MINUTE),
  finished: (dice) => dice.between(6 * MINUTE, 40 * MINUTE),
  idle: (dice) => dice.between(HOUR, 60 * HOUR),
};

export function dealMember(dice: Random, { story, project }: Casting, role: Role, pinned = false): CastMember {
  return {
    story, project, role, pinned, model: dice.pick(SESSION_MODELS), ageMs: Math.round(AGE[role](dice)), worktree: dice.chance(0.35),
    runtimeMode: role === "approval" ? "supervised" : dice.pick(["auto-accept-edits", "auto", "full-access"] as const),
  };
}

export function pickCast(seed: number): Cast {
  const dice = random(seed);
  const projects = dice.shuffle(STORY_PROJECTS).slice(0, PROJECTS);
  const deck = dice.shuffle(projects.flatMap((project) => project.stories.map((story) => ({ story, project }))));
  const draw = (suits: (story: Story) => boolean): Casting => {
    const at = deck.findIndex(({ story }) => suits(story));
    if (at < 0) throw new Error("the story pool ran out of a kind the cast needs");
    return deck.splice(at, 1)[0]!;
  };
  const any = () => true;
  const working = dice.whole(WORKING.low, WORKING.high);
  const parts: [Role, Casting][] = [["front", draw((story) => !!story.agents)], ["lead", draw((story) => !!story.agents)], ["question", draw((story) => !!story.ask)]];
  for (let index = 2; index < working; index++) parts.push(["working", draw(index === 2 ? (story) => !!story.agents : any)]);
  if (dice.chance(0.5)) parts.push(["approval", draw((story) => !!story.approve)]);
  for (let count = dice.whole(2, 3); count > 0; count--) parts.push(["finished", draw(any)]);
  while (parts.length < SESSIONS) parts.push(["idle", draw(any)]);
  const pinned = new Set(dice.shuffle(parts.filter(([role]) => role === "idle")).slice(0, PINNED));
  return { projects, working, reserve: deck, members: parts.map((part) => dealMember(dice, part[1], part[0], pinned.has(part))) };
}
