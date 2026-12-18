import type { Command, Skill as HostSkill } from "@minicode/protocol";
import { fuzzyMatch } from "./fuzzy";
import { HARNESSES, type HarnessId } from "./labels";

export type SkillCommon = {
  name: string;
  description: string;
  invocation: string;
};

/** A command the app itself handles (`/compact`, `/draft`, …); it has no file and no scope. */
export type AppCommand = SkillCommon & {
  kind: "app";
  source: "monocode";
};

export type SkillScope = "project" | "user";

export type FileSkill = SkillCommon & {
  kind: "file";
  path: string;
  scope: SkillScope;
  /** The CLIs that load the skill, in `HARNESSES` order. */
  harnesses: HarnessId[];
};

/** Provider-owned commands share a picker, but execute inside their harness. */
export type NativeCommand = {
  name: string;
  description: string;
  invocation: string;
  source: HarnessId;
  aliases?: string[];
  inputHint?: string;
  subcommands?: Array<{ name: string; description?: string; usage?: string }>;
};

export type NativeSkill = NativeCommand & {
  kind: "native";
};

export type Skill = FileSkill | AppCommand | NativeSkill;
/** `maxSkills` is the limit a truncated list hit, when the daemon names it. */
export type SkillCatalog = Skill[] & { truncated?: boolean; maxSkills?: number };

/** A session's `commands.list` as picker rows. */
export function commandsAsSkills(commands: Command[]): Skill[] {
  return commands.flatMap((command): Skill[] => {
    if (command.kind === "file" && command.path && (command.scope === "user" || command.scope === "project")) return [{
      kind: "file", name: command.name, description: command.description, invocation: command.invocation,
      path: command.path, scope: command.scope, harnesses: knownHarnesses([command.source]),
    }];
    if (command.kind === "native" && HARNESSES.includes(command.source as HarnessId)) return [{
      kind: "native", name: command.name, description: command.description, invocation: command.invocation,
      source: command.source as HarnessId, ...(command.inputHint ? { inputHint: command.inputHint } : {}),
    }];
    return [];
  });
}

/** The ids of `ids` this app knows, once each, in `HARNESSES` order. */
function knownHarnesses(ids: readonly string[]): HarnessId[] {
  return HARNESSES.filter((harness) => ids.includes(harness));
}

/** A `skills` topic list as picker rows, one per name: the first row of a name wins, with every CLI that loads any row of that name. */
export function mergeCatalog(discovered: HostSkill[], truncated = false, maxSkills?: number | null): SkillCatalog {
  const out = new Map<string, FileSkill>();
  for (const skill of discovered) {
    if (!skill.name) continue;
    const first = out.get(skill.name);
    if (first) first.harnesses = knownHarnesses([...first.harnesses, ...skill.harnesses]);
    else out.set(skill.name, asSkill(skill));
  }
  if (!truncated) return [...out.values()];
  return Object.assign([...out.values()], { truncated, ...(maxSkills != null ? { maxSkills } : {}) });
}

/** A scope a newer daemon names (`unknown` to this app) lists as global, so the skill never drops out of a global list. */
function asSkill(skill: HostSkill): FileSkill {
  return {
    kind: "file",
    name: skill.name,
    description: skill.description,
    invocation: skill.name,
    path: skill.path,
    scope: skill.scope === "project" ? "project" : "user",
    harnesses: knownHarnesses(skill.harnesses),
  };
}

/** Whether `position` sits inside a Markdown blockquote line. */
export function isMarkdownBlockquotePosition(
  text: string,
  position: number,
): boolean {
  const index = Math.max(0, Math.min(position, text.length));
  const lineStart = text.lastIndexOf("\n", Math.max(0, index - 1)) + 1;
  return /^ {0,3}>/.test(text.slice(lineStart, index));
}

export type SlashKind = "command" | "skill";
export type SlashKinds = ReadonlyMap<string, SlashKind>;

export function slashKind(skill: Skill): SlashKind {
  return skill.kind === "app" ? "command" : "skill";
}

export function slashKinds(skills: readonly Skill[]): SlashKinds {
  const kinds = new Map<string, SlashKind>();
  for (const skill of skills) {
    if (!kinds.has(skill.invocation)) kinds.set(skill.invocation, slashKind(skill));
  }
  return kinds;
}

export type SlashTextPart = { text: string; kind?: SlashKind };

const SLASH_WORD =
  /(^|\s)\/([a-z0-9]+(?:-[a-z0-9]+)*(?::[a-z0-9]+(?:-[a-z0-9]+)*)?)(?=\s|$)/g;

export function slashTextParts(text: string, kinds: SlashKinds): SlashTextPart[] {
  if (!text) return [];
  const parts: SlashTextPart[] = [];
  const push = (value: string, kind?: SlashKind) => {
    if (!value) return;
    const last = parts[parts.length - 1];
    if (last && last.kind === kind) last.text += value;
    else parts.push(kind ? { text: value, kind } : { text: value });
  };
  let cursor = 0;
  for (const match of kinds.size ? text.matchAll(SLASH_WORD) : []) {
    const name = match[2]!;
    const start = match.index + match[1]!.length;
    const kind = kinds.get(name);
    if (!kind || isMarkdownBlockquotePosition(text, start)) continue;
    const end = start + 1 + name.length;
    push(text.slice(cursor, start));
    push(text.slice(start, end), kind);
    cursor = end;
  }
  push(text.slice(cursor));
  return parts;
}

export type SlashToken = {
  start: number;
  end: number;
  query: string;
};

const MAX_PICKER = 50;

/** Picker order: name and invocation hits before description hits; with no query, the built-in commands (the app's, then the harness's) before the skills, which are many: project skills, then global ones. */
export function rankSkills(
  skills: Skill[],
  query: string,
  limit = MAX_PICKER,
): Skill[] {
  const needle = query.trim().toLowerCase();
  if (!needle) {
    return [...skills]
      .sort((a, b) => {
        const rank = scopeRank(a) - scopeRank(b);
        if (rank !== 0) return rank;
        return a.name.localeCompare(b.name);
      })
      .slice(0, limit);
  }

  const scored: { skill: Skill; score: number }[] = [];
  for (const skill of skills) {
    const nameHit = fuzzyMatch(needle, skill.name);
    const invocationHit = nameHit
      ? null
      : fuzzyMatch(
          needle,
          [
            skill.invocation,
            ...(skill.kind === "native" ? (skill.aliases ?? []) : []),
          ].join(" "),
        );
    const descHit =
      nameHit || invocationHit ? null : fuzzyMatch(needle, skill.description);
    const hit = nameHit ?? invocationHit ?? descHit;
    if (!hit) continue;
    const score = nameHit || invocationHit ? hit.score + 400 : hit.score;
    scored.push({ skill, score });
  }
  scored.sort((a, b) => {
    if (b.score !== a.score) return b.score - a.score;
    return a.skill.name.localeCompare(b.skill.name);
  });
  return scored.slice(0, limit).map((row) => row.skill);
}

function scopeRank(skill: Skill): number {
  if (skill.kind === "app") return 0;
  if (skill.kind === "native") return 1;
  return skill.scope === "project" ? 2 : 3;
}

/** Slash token that contains `cursor`, if the user is typing `/skill`. */
export function slashTokenAt(
  text: string,
  cursor: number,
  native = false,
): SlashToken | null {
  const i = clamp(cursor, 0, text.length);
  let start = i;
  while (start > 0 && !isSpace(text[start - 1]!)) start -= 1;
  if (text[start] !== "/") return null;
  if (start > 0 && text[start - 1] === ":") return null;
  if (isMarkdownBlockquotePosition(text, start)) return null;

  let end = start + 1;
  while (end < text.length && !isSpace(text[end]!)) end += 1;

  const typed = text.slice(start + 1, i);
  if (typed.includes("/") || typed.includes("\\")) return null;
  if (native) {
    if (!/^[a-zA-Z0-9_.:-]*$/.test(typed)) return null;
  } else {
    if (/[A-Z]/.test(typed)) return null;
    if (!/^(?:[a-z0-9-]+(?::[a-z0-9-]*)?)?$/.test(typed)) return null;
  }

  return { start, end, query: typed };
}

export function replaceSlashToken(
  text: string,
  token: SlashToken,
  name: string,
): string {
  const rest = text.slice(token.end);
  const spacer = rest.startsWith(" ") ? "" : " ";
  return `${text.slice(0, token.start)}/${name}${spacer}${rest}`;
}

function isSpace(ch: string): boolean {
  return ch === " " || ch === "\n" || ch === "\t" || ch === "\r";
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}
