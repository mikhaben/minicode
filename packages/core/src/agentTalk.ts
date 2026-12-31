import type { AgentMessage } from "@minicode/protocol";

export type TalkTone = "message" | "done" | "stopped" | "failed";

const EFFORTS = new Set(["minimal", "low", "medium", "high", "xhigh", "max", "ultra"]);
const DONE_STATUS = /^[#*`\s]*status[*`\s]*:[*`\s]*done[*` \t]*(?:\.[*` \t]*|(?=[\r\n])|$)/i;
const MARKER = /^(?:[#>]+\s*|[-*+] |\[[ xX]\] )/;
const RULE = /^[-*_=\s|:]*$/;
const FENCE = /^(?:```|~~~)/;
const LINK = /\[([^[\]]*)\]\([^)]*\)/g;
const MODEL_SUFFIX = /^(.*\S)\s+\(([^()]*\S)\s+(\S+)\)$/;

export function talkTone(message: Partial<Pick<AgentMessage, "kind" | "status">>): TalkTone {
  if (message.kind !== "outcome") return "message";
  switch (message.status) {
    case "settled": return "done";
    case "failed": return "failed";
    case "stopped":
    case "interrupted": return "stopped";
    default: return "message";
  }
}

export function withoutDoneStatus(body: string): string {
  return body.trim().replace(DONE_STATUS, "").trimStart();
}

function plainLine(line: string): string {
  let text = line.trim();
  for (let next = text.replace(MARKER, "").trimStart(); next !== text; next = text.replace(MARKER, "").trimStart()) text = next;
  return text.replace(LINK, "$1").replace(/\*\*|`/g, "").trim();
}

export function talkPreview(body: string): string {
  const lines = body.split(/\r?\n/).map((line) => line.trim());
  let fenced = false;
  for (const line of lines) {
    if (FENCE.test(line)) {
      fenced = !fenced;
      continue;
    }
    if (fenced || RULE.test(line) || line.startsWith("|")) continue;
    const plain = plainLine(line);
    if (plain) return plain;
  }
  return lines.find((line) => line && !FENCE.test(line)) ?? "";
}

export function hasMoreLines(body: string): boolean {
  return body.split("\n").filter((line) => line.trim()).length > 1;
}

export function withoutModelSuffix(title: string): string {
  const [, name, , effort] = MODEL_SUFFIX.exec(title) ?? [];
  return name && effort && EFFORTS.has(effort.toLowerCase()) ? name : title;
}
