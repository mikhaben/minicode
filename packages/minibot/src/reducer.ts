import type { Action } from "./source";
import type { MinibotState } from "./state";
import { nextId } from "./state";
import { FIXTURE, RELEASE_RULE } from "./fixtures";
import type { ArchivedMain, SideTaskState, ThreadItem } from "./types";
declare class URL {
  constructor(value: string);
  protocol: string;
  hostname: string;
}

function archiveOrder(s: MinibotState): number {
  return (
    Math.max(
      0,
      ...s.archives.map((a) => a.archivedOrder ?? 0),
      ...s.tasks.map((t) => t.archivedOrder ?? 0),
    ) + 1
  );
}
function archiveMain(s: MinibotState): ArchivedMain {
  const firstDay = s.thread.find((i) => i.kind === "day");
  return {
    id: s.threadId,
    kind: "main",
    title: "Main thread, " + (firstDay?.text ?? "Today") + " – Today",
    when: "Archived just now",
    items: s.thread,
    archivedOrder: archiveOrder(s),
  };
}
function taskPatch(
  s: MinibotState,
  id: string,
  update: (t: SideTaskState) => SideTaskState,
): MinibotState {
  const target = s.tasks.find((t) => t.id === id && !t.deleted);
  if (!target) return s;
  const updated = update(target);
  return updated === target
    ? s
    : { ...s, tasks: s.tasks.map((t) => (t === target ? updated : t)) };
}
function addMemory(
  s: MinibotState,
  text: string,
  source: string,
): MinibotState {
  if (!text.trim()) return s;
  const groups = s.memory.groups.length
    ? s.memory.groups
    : [{ name: "You", items: [] }];
  return {
    ...s,
    memory: {
      ...s.memory,
      groups: groups.map((g, i) =>
        i === 0
          ? {
              ...g,
              items: [
                { id: nextId(s, "memory"), text: text.trim(), source },
                ...g.items,
              ],
            }
          : g,
      ),
    },
  };
}
function restoreMain(s: MinibotState, id: string): MinibotState {
  const archive = s.archives.find((a) => a.id === id && !a.deleted);
  if (!archive) return s;
  return {
    ...s,
    threadId: archive.id,
    thread: archive.items,
    firstRun: false,
    archives: [
      ...(s.thread.length ? [archiveMain(s)] : []),
      ...s.archives.filter((a) => a !== archive),
    ],
  };
}
export function reduce(s: MinibotState, a: Action): MinibotState {
  switch (a.type) {
    case "allow":
      if (s.release !== "pending" || s.connection.kind !== "online") return s;
      return {
        ...s,
        release: "running",
        releaseAlways: a.always,
        alwaysAllowed: a.always
          ? [
              RELEASE_RULE,
              ...s.alwaysAllowed.filter((r) => r.id !== RELEASE_RULE.id),
            ]
          : s.alwaysAllowed,
      };
    case "deny":
      if (s.release !== "pending" || s.connection.kind !== "online") return s;
      return {
        ...s,
        release: "denied",
        thread: [
          ...s.thread,
          {
            kind: "bot",
            id: nextId(s, "message"),
            text: [
              {
                text: FIXTURE.copy.release.denyReply,
              },
            ],
          },
        ],
      };
    case "stop":
      return s.release === "running" ? { ...s, release: "stopped" } : s;
    case "send": {
      const text = a.text.trim();
      if ((!text && !a.attachments?.length) || s.connection.kind !== "online") return s;
      const item: ThreadItem = { kind: "user", id: nextId(s, "message"), text,
        ...(a.attachments?.length ? { attachments: a.attachments.map(file => ({ ...file })) } : {}),
      };
      return a.taskId
        ? taskPatch(s, a.taskId, (t) =>
            t.archived ? t : { ...t, thread: [...t.thread, item] },
          )
        : { ...s, firstRun: false, thread: [...s.thread, item] };
    }
    case "retry":
      return s.connection.kind === "offline"
        ? { ...s, connection: { kind: "connecting", step: "reach" } }
        : s;
    case "toggle-file-undo":
      return { ...s, fileUndone: !s.fileUndone };
    case "answer":
      if (s.connection.kind !== "online") return s;
      return taskPatch(s, a.taskId, (t) =>
        !t.question || t.archived || !t.question.choices.includes(a.choice)
          ? t
          : {
              ...t,
              question: null,
              status: { kind: "run", text: "Renaming photos" },
              thread: [
                ...t.thread,
                { kind: "user", id: nextId(s, "answer"), text: a.choice },
                {
                  kind: "bot",
                  id: nextId(s, "answer-reply"),
                  text: [{ text: FIXTURE.copy.task.portoReply }],
                },
              ],
            },
      );
    case "new-task": {
      const text = a.text.trim();
      if (!text) return s;
      return {
        ...s,
        tasks: [
          {
            id: nextId(s, "task"),
            tone: "t4",
            short: text.slice(0, 48),
            title: text.slice(0, 48),
            brief: text,
            withContext: a.withContext,
            status: { kind: "run", text: "Starting" },
            when: "Just now",
            archived: false,
            thread: a.withContext
              ? [
                  {
                    kind: "bot",
                    id: nextId(s, "context"),
                    text: [
                      {
                        text: FIXTURE.copy.task.contextReply,
                      },
                    ],
                  },
                ]
              : [],
          },
          ...s.tasks,
        ],
      };
    }
    case "archive-task":
      return taskPatch(s, a.taskId, (t) =>
        t.status.kind !== "done" || t.archived
          ? t
          : {
              ...t,
              archived: true,
              archivedAt: "Archived just now",
              archivedOrder: archiveOrder(s),
            },
      );
    case "restore":
      return s.archives.some((r) => r.id === a.chatId)
        ? restoreMain(s, a.chatId)
        : taskPatch(s, a.chatId, (t) =>
            t.archived ? { ...t, archived: false } : t,
          );
    case "restore-main":
      return restoreMain(s, a.archiveId);
    case "fresh-thread":
      if (s.thread.length === 0) return s;
      return {
        ...s,
        threadId: nextId(s, "main-thread"),
        thread: [],
        firstRun: false,
        archives: [archiveMain(s), ...s.archives],
      };
    case "delete-archived":
      return {
        ...s,
        archives: s.archives.map((r) =>
          r.id === a.chatId ? { ...r, deleted: true } : r,
        ),
        tasks: s.tasks.map((t) =>
          t.id === a.chatId && t.archived ? { ...t, deleted: true } : t,
        ),
      };
    case "delete-all-archived":
      return {
        ...s,
        archives: s.archives.map((r) => ({ ...r, deleted: true })),
        tasks: s.tasks.map((t) => (t.archived ? { ...t, deleted: true } : t)),
      };
    case "mini": {
      const name =
        a.patch.name === undefined
          ? s.mini.name
          : a.patch.name.trim().slice(0, 24) || s.mini.name;
      return { ...s, mini: { ...s.mini, ...a.patch, name } };
    }
    case "memory-learn":
      return { ...s, memory: { ...s.memory, learn: a.on } };
    case "memory-add":
      return addMemory(s, a.text, "You added · Just now");
    case "memory-edit":
      return !a.text.trim()
        ? s
        : {
            ...s,
            memory: {
              ...s.memory,
              groups: s.memory.groups.map((g) => ({
                ...g,
                items: g.items.map((i) =>
                  i.id === a.id ? { ...i, text: a.text.trim() } : i,
                ),
              })),
            },
          };
    case "memory-forget":
      return {
        ...s,
        memory: {
          ...s.memory,
          groups: s.memory.groups
            .map((g) => ({ ...g, items: g.items.filter((i) => i.id !== a.id) }))
            .filter((g) => g.items.length),
        },
      };
    case "memory-forget-all":
      return { ...s, memory: { ...s.memory, groups: [], suggestion: null } };
    case "suggestion": {
      const added =
        a.keep && s.memory.suggestion
          ? addMemory(
              s,
              s.memory.suggestion.text,
              "From a side chat · Just now",
            )
          : s;
      return { ...added, memory: { ...added.memory, suggestion: null } };
    }
    case "routine":
      return {
        ...s,
        routines: s.routines.map((r) =>
          r.id === a.id ? { ...r, ...a.patch, id: r.id } : r,
        ),
      };
    case "routine-delete":
      return { ...s, routines: s.routines.filter((r) => r.id !== a.id) };
    case "routine-run":
      return {
        ...s,
        routines: s.routines.map((r) =>
          r.id === a.id && r.running !== "running"
            ? { ...r, running: "running" }
            : r,
        ),
      };
    case "connector":
      return {
        ...s,
        connectors: s.connectors.map((c) =>
          c.id === a.id ? { ...c, allowed: a.allowed } : c,
        ),
      };
    case "plugin":
      return {
        ...s,
        plugins: s.plugins.map((p) => (p.id === a.id ? { ...p, on: a.on } : p)),
      };
    case "approval":
      return {
        ...s,
        approvals: s.approvals.map((r) =>
          r.id === a.id ? { ...r, value: a.value } : r,
        ),
      };
    case "revoke":
      return {
        ...s,
        alwaysAllowed: s.alwaysAllowed.filter((r) => r.id !== a.id),
      };
    case "chats":
      return { ...s, chats: { ...s.chats, ...a.patch } };
    case "notifications":
      return { ...s, notifications: { ...s.notifications, ...a.patch } };
    case "engine":
      return { ...s, engine: { ...s.engine, ...a.patch } };
    case "machines":
      return { ...s, machines: { ...s.machines, ...a.patch } };
    case "devices":
      return { ...s, devices: { ...s.devices, ...a.patch } };
    case "machine-remove":
      return {
        ...s,
        machines: {
          ...s.machines,
          others: s.machines.others.filter((m) => m.id !== a.id),
        },
      };
    case "machine-reconnect":
      return {
        ...s,
        machines: {
          ...s.machines,
          others: s.machines.others.map((m) =>
            m.id === a.id && m.status !== "connecting"
              ? { ...m, status: "connecting", via: "Connecting…" }
              : m,
          ),
        },
      };
    case "device-revoke":
      return {
        ...s,
        devices: {
          ...s.devices,
          paired: s.devices.paired.filter((d) => d.id !== a.id),
        },
      };
    case "clear-form-error": {
      const key = {
        connector: "connectorError",
        pair: "pairError",
        ssh: "sshError",
      } as const;
      return { ...s, forms: { ...s.forms, [key[a.form]]: null } };
    }
    case "connector-add": {
      let hostname: string;
      try {
        const url = new URL(a.url);
        if (url.protocol !== "https:") throw new Error();
        hostname = url.hostname;
      } catch {
        return {
          ...s,
          forms: {
            ...s.forms,
            connectorError: "Enter a full https:// address",
          },
        };
      }
      return {
        ...s,
        forms: { ...s.forms, connectorError: null },
        connectors: [
          ...s.connectors,
          {
            id: nextId(s, "connector"),
            name: hostname,
            desc: "Added by URL",
            icon: "link",
            color: "#3A3A40",
            allowed: false,
          },
        ],
      };
    }
    case "device-pair":
      if (a.code.replace(/\s/g, "") !== "418207")
        return {
          ...s,
          forms: {
            ...s.forms,
            pairError:
              "That code didn't work. Check it on the Mac and try again.",
          },
        };
      return {
        ...s,
        forms: { ...s.forms, pairError: null },
        machines: {
          ...s.machines,
          others: [
            ...s.machines.others,
            {
              id: nextId(s, "machine"),
              name: "Studio Mac",
              via: "Paired just now · online",
              status: "online",
            },
          ],
        },
      };
    case "machine-add":
      if (!/^[^@\s]+@[^@\s]+$/.test(a.address))
        return {
          ...s,
          forms: { ...s.forms, sshError: "Use the form name@host" },
        };
      return {
        ...s,
        forms: { ...s.forms, sshError: null },
        machines: {
          ...s.machines,
          others: [
            ...s.machines.others,
            {
              id: nextId(s, "machine"),
              name: a.address.split("@")[1],
              via: "Over SSH · connecting",
              status: "connecting",
            },
          ],
        },
      };
    default: {
      const exhaustive: never = a;
      return exhaustive;
    }
  }
}
