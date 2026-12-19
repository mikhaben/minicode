import type { TurnScript, TurnStage } from "../turnScript";
import type { Random } from "./random";
import { editPreview, Score, type AgentTool } from "./score";
import type { Story, StoryAgent, StoryProject } from "./story";

export interface Scene { readonly dice: Random; readonly pace: number; readonly project: StoryProject }
export interface Gates { readonly ask: boolean; readonly approve: boolean }

const SUBAGENT_MODEL = "claude-sonnet-5-5";
const cwd = ({ session: { session } }: TurnStage) => session.worktreeCwd ?? session.cwd;
const file = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const program = (command: string) => command.split(" ").slice(0, 3).join(" ");
const isDocument = (path: string) => /\.(md|mdx)$/.test(path);

function thoughts(scene: Scene, story: Story): string {
  return scene.dice.pick([
    `I'll start in ${story.read}, since that's where ${story.search} is used. Then I'll check what ${file(story.path)} does with it before changing anything.`,
    `Two files matter here: ${story.read} and ${story.path}. I want to see how they fit together first, then make one focused change and prove it with ${program(story.check.command)}.`,
    `Before editing, I need to know who depends on ${story.search}. If it's only ${file(story.read)}, the change can stay inside ${file(story.path)}.`,
    `The request is clear. I'll read ${file(story.read)}, look for other uses of ${story.search}, and keep the change small enough to review in one sitting.`,
  ]);
}

function agentTools(scene: Scene, story: Story): AgentTool[] {
  const { dice, project } = scene;
  const others = dice.shuffle(project.stories.filter((other) => other !== story));
  const pool: AgentTool[] = [
    { text: `Read ${story.path}`, toolKind: "read" }, { text: `Search for ${story.search}`, toolKind: "search" },
    ...others.slice(0, 5).map((other) => ({ text: `Read ${other.read}`, toolKind: "read" })),
    ...others.slice(5, 7).map((other) => ({ text: `Search for ${other.search}`, toolKind: "search" })),
    { text: story.check.command, toolKind: "execute" },
  ];
  return [{ text: `Read ${story.read}`, toolKind: "read" }, ...dice.shuffle(pool).slice(0, dice.whole(3, 6))];
}

function look(score: Score, story: Story) {
  return score
    .tool((stage) => ({ title: `Read ${story.read}`, kind: "read", preview: { kind: "read", path: `${cwd(stage)}/${story.read}` } }), { low: 500, high: 1200 })
    .tool({ title: `Search for ${story.search}`, kind: "search", preview: { kind: "search", query: story.search, output: `${story.read}: ${story.search}\n${story.path}: ${story.search}` } }, { low: 400, high: 900 })
    .tool((stage) => ({ title: `Read ${story.path}`, kind: "read", preview: { kind: "read", path: `${cwd(stage)}/${story.path}` } }), { low: 500, high: 1200 });
}

function change(score: Score, story: Story, approve: boolean) {
  score.tool(
    (stage) => ({ title: `Edit ${story.path}`, kind: "edit", preview: editPreview(`${cwd(stage)}/${story.path}`, story.before, story.after) }),
    { low: 900, high: 1800 },
    (stage) => { stage.write(story.path, story.after); return {}; },
  ).advance(2);
  if (approve && story.approve) score.tool({ title: story.approve, kind: "execute", preview: { kind: "shell", command: story.approve, output: "done" } }, { low: 1500, high: 2600 }, undefined, "approval");
  const { command, output } = story.check;
  return score
    .tool({ title: command, kind: "execute", preview: { kind: "shell", ...(approve && !story.approve ? { command } : {}), output } }, { low: 3200, high: 7000 }, undefined, approve && !story.approve ? "approval" : undefined)
    .advance(3);
}

function conclude(score: Score, story: Story): TurnScript {
  const { visual } = story;
  if (visual) score.step(700, (stage) => { stage.session.session.blocks = [...stage.session.session.blocks ?? [], { id: `${stage.runId}-visual`, role: "visual", title: visual.title, revision: 1, blocks: visual.blocks }]; });
  return score.advance(4).text("assistant", story.answer).script;
}

const choiceLine = (stage: TurnStage) => stage.choice ? `"${stage.choice}" it is. I'll build it that way.` : "I'll go with the first option and keep it easy to change later.";

export function storyScript(scene: Scene, story: Story, gates: Gates): TurnScript {
  const score = new Score(scene.dice, scene.pace).text("reasoning", thoughts(scene, story)).text("assistant", story.lead)
    .tasks(story.title, [`Read ${file(story.read)} and what uses it`, `Change ${file(story.path)}`, "Run the checks", "Summarize the result"]);
  look(score, story);
  if (story.agents) {
    score.text("assistant", story.agents.length > 2 ? `I'll split the groundwork between ${story.agents.length} subagents.` : "Two subagents can look into this side by side.")
      .agents(story.agents, SUBAGENT_MODEL, () => agentTools(scene, story));
  }
  if (gates.ask && story.ask) score.ask(story.ask).text("assistant", choiceLine);
  score.advance(1);
  return conclude(change(score, story, gates.approve), story);
}

export function leadScript(scene: Scene, story: Story, agents: readonly StoryAgent[], start: (agent: StoryAgent) => void): TurnScript {
  const names = agents.map((agent) => agent.name);
  const score = new Score(scene.dice, scene.pace).text("reasoning", thoughts(scene, story))
    .text("assistant", `This splits well. I'll give each part to its own agent and combine what they find.`);
  look(score, story);
  for (const agent of agents) score.tool({ title: `Start ${agent.name}`, kind: "other", detail: agent.task }, { low: 300, high: 600 }, () => { start(agent); return {}; });
  return score.text("assistant", `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]} are on it. I'll pick this up as they report back.`).script;
}

export function memberScript(scene: Scene, story: Story, agent: StoryAgent): TurnScript {
  const score = new Score(scene.dice, scene.pace).text("reasoning", `My part is clear: ${agent.task} I'll work from the code, not from guesses.`);
  for (const tool of agentTools(scene, story)) score.tool({ title: tool.text, kind: tool.toolKind }, { low: 900, high: 2600 });
  return score.text("assistant", agent.report).script;
}

export function reportScript(scene: Scene, agent: StoryAgent, left: number): TurnScript {
  return new Score(scene.dice, scene.pace).text("assistant", `${agent.name} is done. ${agent.report}\n\n${left === 1 ? "One more report to go." : `${left} more reports to go.`}`).script;
}

export function combineScript(scene: Scene, story: Story, last: StoryAgent): TurnScript {
  const score = new Score(scene.dice, scene.pace).text("assistant", `${last.name} is done. ${last.report}\n\nThat was the last report, so I have what I need to make the change.`)
    .tasks(story.title, ["Combine the reports", `Change ${file(story.path)}`, "Run the checks", "Summarize the result"]).advance(1);
  return conclude(change(score, story, false), story);
}

export interface FollowUp { readonly prompt: string; readonly words: RegExp; script(scene: Scene, story: Story): TurnScript }

export const FOLLOW_UPS: readonly FollowUp[] = [
  {
    prompt: "Looks good. Commit it.", words: /\bcommit\b/i,
    script: (scene, story) => new Score(scene.dice, scene.pace)
      .tool({ title: "git diff --stat", kind: "execute", preview: { kind: "shell", output: ` ${story.path} | ${editPreview(story.path, story.before, story.after).additions} +\n 1 file changed` } }, { low: 500, high: 900 })
      .tool({ title: story.check.command, kind: "execute", preview: { kind: "shell", output: story.check.output } }, { low: 2500, high: 5000 })
      .tool({ title: `git commit -m "${story.title}"`, kind: "execute", preview: { kind: "shell", output: `[${scene.project.worktree}] ${story.title}` } }, { low: 600, high: 1100 })
      .text("assistant", `Committed as **${story.title}**. The checks ran once more right before, and they pass.`).script,
  },
  {
    prompt: "Open a pull request for this.", words: /\b(pull request|pr)\b/i,
    script: (scene, story) => new Score(scene.dice, scene.pace)
      .text("reasoning", "I'll describe what changes for people first, then how it works.")
      .tool({ title: "git push -u origin HEAD", kind: "execute", preview: { kind: "shell", output: "branch set up to track origin" } }, { low: 900, high: 1600 })
      .tool({ title: `gh pr create --title "${story.title}"`, kind: "execute", preview: { kind: "shell", output: "Pull request created" } }, { low: 1200, high: 2200 })
      .text("assistant", `The pull request is open: **${story.title}**.\n\nThe description covers what changes, how I checked it, and the one file worth reading closely: \`${story.path}\`.`).script,
  },
  {
    prompt: "Review your own change before I merge it.", words: /\breview\b/i,
    script: (scene, story) => new Score(scene.dice, scene.pace)
      .text("assistant", "I'll have a fresh pair of eyes read the diff, since I wrote it.")
      .agents([
        { name: "Reviewer", task: `Review the change to ${story.path} for mistakes.`, report: "The change does what it says. No correctness issues found." },
        { name: "Edge case hunter", task: `Try to break the change to ${story.path}.`, report: "Empty, huge and repeated inputs all behave." },
      ], SUBAGENT_MODEL, () => agentTools(scene, story))
      .text("assistant", `Both came back clean.\n\n- The diff in \`${story.path}\` does what it claims.\n- Empty, very large and repeated inputs all behave.\n\nIt's ready to merge.`).script,
  },
  {
    prompt: "Explain the change like I'm new to this project.", words: /\b(explain|summari[sz]e|why)\b/i,
    script: (scene, story) => new Score(scene.dice, scene.pace)
      .tool((stage) => ({ title: `Read ${story.path}`, kind: "read", preview: { kind: "read", path: `${cwd(stage)}/${story.path}` } }), { low: 500, high: 900 })
      .text("assistant", `Sure. ${story.lead}\n\nThe change is in \`${story.path}\`:\n\n\`\`\`\n${story.after.trimEnd()}\n\`\`\`\n\nTo check it yourself, run \`${story.check.command}\`.`).script,
  },
];

export function planScript(scene: Scene, prompt: string, approve: boolean): TurnScript {
  const { dice, project } = scene;
  const [first, second, third] = dice.shuffle(project.stories.filter((story) => !isDocument(story.path)));
  if (!first || !second || !third) throw new Error(`${project.name} needs at least three stories to plan from`);
  const subject = prompt.trim().split("\n")[0]!.slice(0, 80);
  const path = "docs/plan.md";
  const content = `# ${subject}\n\n1. Start in ${first.read}.\n2. Extend ${second.path}.\n3. Cover it with a test next to ${file(third.path)}.\n`;
  const score = new Score(dice, scene.pace)
    .text("reasoning", `I'll look at how ${project.name} handles this today, then write down the smallest set of steps that gets there.`)
    .text("assistant", "I'll read the parts this touches and come back with a plan.")
    .tool((stage) => ({ title: `Read ${first.read}`, kind: "read", preview: { kind: "read", path: `${cwd(stage)}/${first.read}` } }), { low: 500, high: 1000 })
    .tool((stage) => ({ title: `Read ${second.path}`, kind: "read", preview: { kind: "read", path: `${cwd(stage)}/${second.path}` } }), { low: 500, high: 1000 })
    .agents([
      { name: "Code reader", task: `Map the code this touches: ${subject}`, report: `It starts in ${first.read}, and ${second.path} does most of the work.` },
      { name: "Test reader", task: `Find the tests that cover this: ${subject}`, report: `${file(third.path)} has the closest tests to copy from.` },
    ], SUBAGENT_MODEL, () => agentTools(scene, first))
    .tool((stage) => ({ title: `Write ${path}`, kind: "edit", preview: editPreview(`${cwd(stage)}/${path}`, "", content) }), { low: 900, high: 1500 }, (stage) => { stage.write(path, content); return {}; }, approve ? "approval" : undefined);
  return score.text("assistant", `I wrote a short plan in \`${path}\`:\n\n1. Start in \`${first.read}\`, where this begins today.\n2. Extend \`${second.path}\`, so nothing is duplicated.\n3. Cover it with a test next to \`${file(third.path)}\`.\n\nSay the word and I'll build it.`).script;
}
