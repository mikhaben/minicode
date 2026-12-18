import type { MinibotState } from "./state";
import type { RoutineState, Tone } from "./types";
export function routineName(r: Pick<RoutineState, "name">): string {
  return r.name.trim() || "New routine";
}
export function routineWhen(
  r: Pick<RoutineState, "sched" | "day" | "time">,
): string {
  switch (r.sched) {
    case "Hourly":
      return "Every hour";
    case "Daily":
      return "Every day at " + r.time;
    case "Weekdays":
      return "Weekdays at " + r.time;
    case "Weekly":
      return r.day + "s at " + r.time;
  }
}
export type ArchivedChat = {
  id: string;
  kind: "main" | "task";
  title: string;
  when: string;
  tone?: Tone;
};
export function archivedChats(state: MinibotState): ArchivedChat[] {
  const rows = [
    ...state.archives
      .filter((a) => !a.deleted)
      .map((a) => ({
        row: { id: a.id, kind: "main" as const, title: a.title, when: a.when },
        order: a.archivedOrder ?? 0,
      })),
    ...state.tasks
      .filter((t) => t.archived && !t.deleted)
      .map((t) => ({
        row: {
          id: t.id,
          kind: "task" as const,
          title: t.title,
          when: t.archivedAt ?? t.when,
          tone: t.tone,
        },
        order: t.archivedOrder ?? 0,
      })),
  ];
  return rows.sort((a, b) => b.order - a.order).map((r) => r.row);
}
export function settingsSummary(
  state: MinibotState,
): Record<
  | "memory"
  | "routines"
  | "connectors"
  | "plugins"
  | "chats"
  | "engine"
  | "machines",
  string
> {
  return {
    memory: String(state.memory.groups.reduce((n, g) => n + g.items.length, 0)),
    routines: state.routines.filter((r) => r.on).length + " on",
    connectors: state.connectors.filter((c) => c.allowed).length + " allowed",
    plugins: state.plugins.filter((p) => p.on).length + " on",
    chats: archivedChats(state).length + " archived",
    engine:
      state.engine.model.replace(/^Claude /, "") + " · " + state.engine.effort,
    machines: String(1 + state.machines.others.length),
  };
}
