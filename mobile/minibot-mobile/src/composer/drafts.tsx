import { createContext, useContext, useMemo, useReducer, type ReactNode } from "react";
import { MAX_ATTACHMENTS, MAX_ATTACHMENT_BYTES, attachmentLimitWarning, attachmentSizeError } from "@minicode/minibot/demo";
import { useMinibot } from "@minicode/minibot/demoReact";
import type { Picked } from "./pickers";

type Draft = { text: string; attachments: Picked[]; error?: string };
type Edit = { key: string } & ({ kind: "text"; text: string } | { kind: "add"; files: Picked[] } | { kind: "remove"; uri: string } | { kind: "clear" } | { kind: "error"; error?: string });
const empty: Draft = { text: "", attachments: [] };
function reduce(drafts: Record<string, Draft>, edit: Edit) {
  const old = drafts[edit.key] ?? empty;
  let draft: Draft = old;
  switch (edit.kind) {
    case "text": draft = { ...old, text: edit.text, error: undefined }; break;
    case "clear": draft = empty; break;
    case "error": draft = { ...old, error: edit.error }; break;
    case "remove": draft = { ...old, attachments: old.attachments.filter(f => f.uri !== edit.uri) }; break;
    case "add": {
      if (!edit.files.length) return drafts;
      const big = edit.files.find(f => f.size > MAX_ATTACHMENT_BYTES);
      if (big) { draft = { ...old, error: attachmentSizeError(edit.files.length, big.size, big.name) }; break; }
      const unique = new Map(old.attachments.map(f => [f.uri, f]));
      for (const file of edit.files) if (!unique.has(file.uri)) unique.set(file.uri, file);
      const files = [...unique.values()];
      const attachments = files.slice(0, MAX_ATTACHMENTS);
      draft = { ...old, attachments, error: files.length > MAX_ATTACHMENTS ? attachmentLimitWarning(attachments.length - old.attachments.length, files.length - old.attachments.length, attachments.length, files.length) : undefined };
      break;
    }
  }
  return { ...drafts, [edit.key]: draft };
}
const Context = createContext<{ drafts: Record<string, Draft>; edit: (edit: Edit) => void } | null>(null);
export function DraftsProvider({ children }: { children: ReactNode }) {
  const [drafts, edit] = useReducer(reduce, {});
  const value = useMemo(() => ({ drafts, edit }), [drafts]);
  return <Context.Provider value={value}>{children}</Context.Provider>;
}
export function useDraft(taskId?: string) {
  const main = useMinibot(s => s.threadId);
  const context = useContext(Context);
  if (!context) throw new Error("DraftsProvider is required");
  const key = taskId ? "task:" + taskId : "main:" + main;
  return {
    ...context.drafts[key] ?? empty,
    change: (text: string) => context.edit({ key, kind: "text", text }),
    add: (files: Picked[]) => context.edit({ key, kind: "add", files }),
    remove: (uri: string) => context.edit({ key, kind: "remove", uri }),
    clear: () => context.edit({ key, kind: "clear" }),
    fail: (error?: string) => context.edit({ key, kind: "error", error }),
  };
}
