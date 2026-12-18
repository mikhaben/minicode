import { displayPath } from "./paths";
import { formatShellIntent, inferShellIntent, rewriteReadableTitle, unwrapShellCommand } from "./shellCommandPresentation";

/** The part of a tool preview the classifiers read: the desktop's `ToolPreview` and the wire's both fit. */
export type ToolPreviewKindLike = { kind?: string | null };

export function isEditTool(
  kind?: string,
  title?: string,
  preview?: ToolPreviewKindLike,
): boolean {
  if (preview?.kind === "write") return true;
  const key = kind?.trim().toLowerCase() ?? "";
  if (["edit", "write", "delete", "move"].includes(key)) return true;
  if (key && key !== "other") return false;
  return /^(edit|write|delete|update)\b/i.test(title?.trim() ?? "");
}

export function isReadTool(
  kind?: string,
  title?: string,
  preview?: ToolPreviewKindLike,
): boolean {
  if (preview?.kind === "read") return true;
  const key = kind?.trim().toLowerCase() ?? "";
  if (key === "read") return true;
  if (key && key !== "other") return false;
  return /^read\b/i.test(title?.trim() ?? "");
}

export function isSearchTool(
  kind?: string,
  title?: string,
  preview?: ToolPreviewKindLike,
): boolean {
  if (preview?.kind === "search") return true;
  const key = kind?.trim().toLowerCase() ?? "";
  if (key === "search") return true;
  if (key && key !== "other") return false;
  return /^(find|search|grep|glob)\b/i.test(title?.trim() ?? "");
}

export function isExecuteTool(kind?: string, title?: string): boolean {
  const key = kind?.trim().toLowerCase() ?? "";
  if (key === "execute" || key === "shell" || key === "bash") return true;
  if (key && key !== "other") return false;
  return /^(bash|shell|run(?:ning)?(?:\s+command)?)\b/i.test(
    title?.trim() ?? "",
  );
}

export function isSkillTool(kind?: string, title?: string): boolean {
  const key = kind?.trim().toLowerCase() ?? "";
  if (key === "skill" || key === "skills") return true;
  if (key && key !== "other") return false;
  return /^skill\b/i.test(title?.trim() ?? "");
}

export function isAgentTool(kind?: string, title?: string): boolean {
  const key = kind?.trim().toLowerCase() ?? "";
  if (key === "agent" || key === "task" || key === "subagent") return true;
  if (key && key !== "other") return false;
  return /^(agent|task|subagent)\b/i.test(title?.trim() ?? "");
}

export function composeToolTitle(opts: {
  kind?: string;
  title?: string;
  path?: string;
  query?: string;
  command?: string;
  skill?: string;
  previewKind?: string;
  cwd?: string;
}): string {
  const kind = opts.kind?.trim().toLowerCase() ?? "";
  const title = opts.title?.trim() ?? "";
  const path = opts.path?.trim();
  const query = opts.query?.trim();
  const previewKind = opts.previewKind;
  const command = opts.command?.trim();
  const skill = formatSkillName(opts.skill);

  if (isAgentTool(kind, title)) {
    const rest = title.replace(/^(agent|task|subagent)\b\s*/i, "").trim();
    if (rest && !isWeakToolTitle(rest)) return rest;
    return "Subagent";
  }

  if (
    isSkillTool(kind, title) ||
    (skill &&
      !isExecuteTool(kind, title) &&
      !isReadTool(kind, title) &&
      !isSearchTool(kind, title) &&
      !isEditTool(kind, title, undefined))
  ) {
    if (skill) return `Skill ${skill}`;
    const rest = title.replace(/^skill\b\s*/i, "").trim();
    if (rest && !isWeakToolTitle(rest)) {
      return `Skill ${formatSkillName(rest) || rest}`;
    }
    return "Skill";
  }

  // Shell rows are one line; the command belongs in the title, not hidden detail.
  if (previewKind === "shell" || isExecuteTool(kind, title)) {
    const rewritten = rewriteReadableTitle(title, path, query);
    if (rewritten) return rewritten;
    const script = unwrapShellCommand(command || stripExecutePrefix(title));
    const inferred = inferShellIntent(script);
    if (inferred) {
      const inferredPath =
        path ||
        (inferred.path
          ? displayPath(inferred.path, opts.cwd)
          : undefined);
      const readable = formatShellIntent(inferred, inferredPath, query);
      if (readable) return readable;
    }
    if (command) return firstLine(script);
    const rest = firstLine(script);
    if (rest && !isWeakToolTitle(rest)) return rest;
    if (title && !isWeakToolTitle(title)) return title;
    return "Shell";
  }

  // A title that already names a different action is finished; re-prefixing it
  // with "Read" produces nonsense like "Read List ." when only a stale
  // read-shaped preview is pulling us into the branch below.
  if (!path && /^(list|write|edit|run|delete|move|fetch)\s+\S/i.test(title)) {
    return title;
  }

  if (previewKind === "read" || isReadTool(kind, title)) {
    if (path) return `Read ${path}`;
    // \b keeps "Reading" from being sliced into "Read ing".
    const rest = title.replace(/^read(?:ing)?(?:\s+file)?\b\s*/i, "").trim();
    if (rest && !isWeakToolTitle(rest)) return `Read ${rest}`;
    return "Read";
  }

  if (previewKind === "search" || isSearchTool(kind, title)) {
    const q =
      query ||
      title.replace(/^(?:find|search|grep|glob)(?:ing)?\b\s*/i, "").trim();
    if (q && !isWeakToolTitle(q)) return `Find ${q}`;
    return "Find";
  }

  return title;
}

export function isWeakToolTitle(value: string): boolean {
  return /^(tool|shell|bash|execute|command|skill|read|edit|search|find|grep|glob|fetch|other|write|delete|move|think|run|list|working|reading|editing|searching|writing|running|listing|fetching|thinking|deleting|moving|mcp:\s*tool|read file|edit file|write file|run command|ran command|unnamed)$/i.test(
    value.trim(),
  );
}

/** Statuses a provider uses for a call that did not work. */
export function isFailedStatus(status?: string): boolean {
  const value = status?.toLowerCase() ?? "";
  return (
    value === "failed" ||
    value === "error" ||
    value === "cancelled" ||
    value === "canceled"
  );
}

/**
 * Canonical verb for a write-preview row, so edits read as "Edit src/app.ts"
 * alongside "Read" and "Find". Harnesses phrase these in past tense, hence the
 * doubled-up forms.
 */
export function editVerb(label: string): string {
  const word = label.trim().split(/\s+/)[0]?.toLowerCase() ?? "";
  if (/^(delete|deleted|remove|removed)$/.test(word)) return "Delete";
  if (/^(move|moved|rename|renamed)$/.test(word)) return "Move";
  if (/^(create|created|add|added|new)$/.test(word)) return "Create";
  if (/^(write|wrote|writing)$/.test(word)) return "Write";
  return "Edit";
}

function firstLine(value: string | undefined): string {
  const text = value?.trim() ?? "";
  if (!text) return "";
  return text.split(/\r?\n/)[0]?.trim() ?? "";
}

function stripExecutePrefix(title: string): string {
  return title.replace(/^(?:bash|shell|execute)\s*[:\-]\s+/i, "").trim();
}

function formatSkillName(value: string | undefined): string {
  const text = value?.trim().replace(/^\/+/, "") ?? "";
  return text ? `/${text}` : "";
}
