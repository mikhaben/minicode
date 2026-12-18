import type { HarnessId } from "./labels";

export type SearchScope = "all" | "conversations" | "files" | "projects" | "automations";

export type ConversationHit = {
  id: string;
  kind: "conversation";
  sessionId: string;
  cwd: string;
  harness: HarnessId;
  title: string;
  updatedAt: number;
  score: number;
  positions: number[];
};

export type MessageHit = {
  id: string;
  kind: "message";
  sessionId: string;
  cwd: string;
  harness: HarnessId;
  title: string;
  updatedAt: number;
  blockId: string;
  role: string;
  preview: string;
  score: number;
};

export type FileHit = {
  id: string;
  kind: "file";
  path: string;
  relative: string;
  name: string;
  score: number;
  positions: number[];
};

export type ContentHit = {
  id: string;
  kind: "content";
  path: string;
  relative: string;
  name: string;
  line: number;
  column: number;
  preview: string;
};

export type ProjectHit = {
  id: string;
  kind: "project";
  path: string;
  name: string;
  score: number;
  positions: number[];
};

export type AutomationHit = {
  id: string;
  kind: "automation";
  automationId: string;
  name: string;
  score: number;
  positions: number[];
};

export type AppSearchHit =
  | ConversationHit
  | MessageHit
  | FileHit
  | ContentHit
  | ProjectHit
  | AutomationHit;

export type GroupedHits = {
  conversations: ConversationHit[];
  messages: MessageHit[];
  files: FileHit[];
  content: ContentHit[];
  projects: ProjectHit[];
  automations: AutomationHit[];
};

const ALL_LIMITS: Record<keyof GroupedHits, number> = {
  conversations: 8,
  messages: 8,
  files: 10,
  content: 12,
  projects: 6,
  automations: 6,
};

const SCOPE_LIMITS: Record<SearchScope, Record<keyof GroupedHits, number>> = {
  all: ALL_LIMITS,
  conversations: {
    conversations: 24,
    messages: 24,
    files: 0,
    content: 0,
    projects: 0,
    automations: 0,
  },
  files: {
    conversations: 0,
    messages: 0,
    files: 40,
    content: 48,
    projects: 0,
    automations: 0,
  },
  projects: {
    conversations: 0,
    messages: 0,
    files: 0,
    content: 0,
    projects: 24,
    automations: 0,
  },
  automations: {
    conversations: 0,
    messages: 0,
    files: 0,
    content: 0,
    projects: 0,
    automations: 24,
  },
};

export function mergeHits(...lists: AppSearchHit[][]): AppSearchHit[] {
  const byId = new Map<string, AppSearchHit>();
  for (const list of lists) {
    for (const hit of list) {
      const existing = byId.get(hit.id);
      if (!existing) {
        byId.set(hit.id, hit);
        continue;
      }
      if (scoreOf(hit) > scoreOf(existing)) byId.set(hit.id, hit);
    }
  }
  return [...byId.values()];
}

export function groupHits(
  hits: AppSearchHit[],
  scope: SearchScope,
): GroupedHits {
  const grouped: GroupedHits = {
    conversations: [],
    messages: [],
    files: [],
    content: [],
    projects: [],
    automations: [],
  };
  for (const hit of hits) {
    if (hit.kind === "conversation") grouped.conversations.push(hit);
    else if (hit.kind === "message") grouped.messages.push(hit);
    else if (hit.kind === "file") grouped.files.push(hit);
    else if (hit.kind === "content") grouped.content.push(hit);
    else if (hit.kind === "project") grouped.projects.push(hit);
    else grouped.automations.push(hit);
  }
  grouped.conversations.sort(byScoreThenRecency);
  grouped.messages.sort(byScoreThenRecency);
  grouped.files.sort((a, b) => b.score - a.score || a.relative.localeCompare(b.relative));
  grouped.projects.sort((a, b) => b.score - a.score || a.name.localeCompare(b.name));
  grouped.automations.sort((a, b) => b.score - a.score || a.name.localeCompare(b.name));

  const limits = SCOPE_LIMITS[scope];
  return {
    conversations: grouped.conversations.slice(0, limits.conversations),
    messages: grouped.messages.slice(0, limits.messages),
    files: grouped.files.slice(0, limits.files),
    content: grouped.content.slice(0, limits.content),
    projects: grouped.projects.slice(0, limits.projects),
    automations: grouped.automations.slice(0, limits.automations),
  };
}

export function flattenGrouped(grouped: GroupedHits): AppSearchHit[] {
  return [
    ...grouped.conversations,
    ...grouped.messages,
    ...grouped.files,
    ...grouped.content,
    ...grouped.projects,
    ...grouped.automations,
  ];
}

function scoreOf(hit: AppSearchHit): number {
  if (hit.kind === "content") return 0;
  return hit.score;
}

export function byScoreThenRecency<T extends { score: number; updatedAt: number }>(
  a: T,
  b: T,
): number {
  if (b.score !== a.score) return b.score - a.score;
  return b.updatedAt - a.updatedAt;
}
