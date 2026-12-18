import type { Action, MinibotSource, Scheduler, Scenario } from "./source";
import type { MinibotState } from "./state";
import { initialState, nextId } from "./state";
import { reduce } from "./reducer";
import { timerScheduler } from "./scheduler";
import { FIXTURE, NOTARY_DONE } from "./fixtures";
import type { ThreadItem } from "./types";
export function createMockMinibot(
  options: { scenario?: Scenario; scheduler?: Scheduler } = {},
): MinibotSource {
  let state = initialState(options.scenario ?? "connecting"),
    disposed = false;
  const scheduler = options.scheduler ?? timerScheduler;
  const listeners = new Set<() => void>(),
    cancellations = new Set<() => void>();
  const machines = new Map<string, () => void>(),
    routines = new Map<string, () => void>();
  let releaseCancel: (() => void) | undefined;
  function update(next: MinibotState) {
    if (disposed || next === state) return;
    state = next;
    [...listeners].forEach((l) => l());
  }
  function after(ms: number, run: () => void): () => void {
    const cancel = scheduler.after(ms, () => {
      cancellations.delete(stop);
      if (!disposed) run();
    });
    const stop = () => {
      cancel();
      cancellations.delete(stop);
    };
    cancellations.add(stop);
    return stop;
  }
  function connect() {
    after(1400, () =>
      update({ ...state, connection: { kind: "connecting", step: "load" } }),
    );
    after(3400, () => update({ ...state, connection: { kind: "online" } }));
  }
  function release() {
    releaseCancel = after(3400, () => {
      if (state.release !== "running") return;
      update({
        ...state,
        release: "done",
        tasks: state.tasks.map((t) =>
          t.id === "notary"
            ? {
                ...t,
                status: {
                  kind: "done",
                  text: "Four of five poll every 20–30 s",
                },
                thread: [
                  structuredClone(NOTARY_DONE),
                  ...t.thread.filter((i) => i.kind !== "steps"),
                ],
              }
            : t,
        ),
      });
    });
  }
  function reply(threadId: string, taskId?: string) {
    after(1200, () => {
      const item: ThreadItem = {
        kind: "bot",
        id: nextId(state, "message"),
        text: [
          { text: taskId ? FIXTURE.copy.reply.task : FIXTURE.copy.reply.main },
        ],
      };
      if (taskId)
        update({
          ...state,
          tasks: state.tasks.map((t) =>
            t.id === taskId ? { ...t, thread: [...t.thread, item] } : t,
          ),
        });
      else if (state.threadId === threadId)
        update({ ...state, thread: [...state.thread, item] });
      else
        update({
          ...state,
          archives: state.archives.map((a) =>
            a.id === threadId ? { ...a, items: [...a.items, item] } : a,
          ),
        });
    });
  }
  function reconnect(id: string) {
    machines.get(id)?.();
    machines.set(
      id,
      after(1400, () => {
        machines.delete(id);
        update({
          ...state,
          machines: {
            ...state.machines,
            others: state.machines.others.map((m) =>
              m.id === id
                ? { ...m, status: "online", via: "Over SSH · online" }
                : m,
            ),
          },
        });
      }),
    );
  }
  if (state.connection.kind === "connecting" && options.scenario !== "loading") connect();
  if (state.release === "running") release();
  return {
    getState: () => state,
    subscribe(listener) {
      if (disposed) return () => {};
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    dispatch(action: Action) {
      if (disposed) return;
      const before = state;
      update(reduce(state, action));
      if (before === state) return;
      if (action.type === "retry" && before.connection.kind === "offline")
        connect();
      if (
        action.type === "allow" &&
        before.release === "pending" &&
        state.release === "running"
      )
        release();
      if (action.type === "stop" && state.release === "stopped") {
        releaseCancel?.();
        releaseCancel = undefined;
      }
      if (action.type === "send") {
        const old = action.taskId
          ? before.tasks.find((t) => t.id === action.taskId)?.thread
          : before.thread;
        const current = action.taskId
          ? state.tasks.find((t) => t.id === action.taskId)?.thread
          : state.thread;
        if (current && old && current.length > old.length)
          reply(before.threadId, action.taskId);
      }
      if (action.type === "routine-run") {
        const old = before.routines.find((r) => r.id === action.id),
          current = state.routines.find((r) => r.id === action.id);
        if (current?.running === "running" && old?.running !== "running") {
          routines.set(
            action.id,
            after(1600, () => {
              routines.delete(action.id);
              update({
                ...state,
                routines: state.routines.map((r) =>
                  r.id === action.id ? { ...r, running: "ran" } : r,
                ),
              });
            }),
          );
        }
      }
      if (action.type === "routine-delete") {
        routines.get(action.id)?.();
        routines.delete(action.id);
      }
      if (action.type === "machine-remove") {
        machines.get(action.id)?.();
        machines.delete(action.id);
      }
      if (action.type === "machine-reconnect") {
        const old = before.machines.others.find((m) => m.id === action.id),
          current = state.machines.others.find((m) => m.id === action.id);
        if (old?.status !== "connecting" && current?.status === "connecting")
          reconnect(action.id);
      }
      if (action.type === "machine-add") {
        const added = state.machines.others.find(
          (m) => !before.machines.others.some((old) => old.id === m.id),
        );
        if (added) reconnect(added.id);
      }
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      [...cancellations].forEach((cancel) => cancel());
      listeners.clear();
      machines.clear();
      routines.clear();
    },
  };
}
