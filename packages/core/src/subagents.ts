/**
 * How both apps name a harness's own subagent run (desktop `transcriptActivity.ts`
 * `subagentBrief`, `subagentName`, `subagentModelName`), from the run's label: its `agentRun.name`,
 * else its tool call's title.
 */

/** Past this a name stops being a name and starts being the brief again. */
const MAX_SUBAGENT_NAME = 56;

/** The whole brief a run was spawned with: its label without the tool's "Task:" or "Agent:" prefix. */
export function subagentBrief(label: string): string {
  return label.trim().replace(/^(?:agent|task|subagent)\b[\s:·-]*/i, "").trim() || "Subagent";
}

/** What to call a run on its row: the brief's first sentence, capped on a word. */
export function subagentName(label: string): string {
  const brief = subagentBrief(label);
  const name = (brief.match(/^[^.!?]*[.!?]?/)?.[0] ?? brief).trim() || brief;
  if (name.length <= MAX_SUBAGENT_NAME) return name;
  const cut = name.slice(0, MAX_SUBAGENT_NAME);
  const space = cut.lastIndexOf(" ");
  const trimmed = space > MAX_SUBAGENT_NAME / 2 ? cut.slice(0, space) : cut;
  return `${trimmed.replace(/[\s,;:]+$/, "")}…`;
}

/**
 * The run's model as `models` name it, matched by id or native id; a versioned Claude id the
 * catalog lacks reads as its family and version, any other id as itself, and a model the harness
 * left unspecified has no name.
 */
export function subagentModelName(model: string | null | undefined, models: readonly { id: string; nativeId?: string | null; name: string }[]): string | undefined {
  const id = model?.trim();
  if (!id || /^(?:auto|default|inherit|unspecified)$/i.test(id)) return undefined;
  return models.find((item) => item.id === id || item.nativeId === id)?.name ?? claudeModelName(id) ?? id;
}

/**
 * "Opus 5.5" for `claude-opus-5-5`, as the backend names a resolved Claude model
 * (`integrations/src/claude/catalog.rs` `resolved_name`): the catalog lists Claude's aliases
 * (`opus`), while a subagent run reports the resolved id. An 8-digit date part is not a version.
 */
function claudeModelName(id: string): string | undefined {
  const parts = id.replace(/\[1m\]$/i, "").match(/^claude-(.+)$/i)?.[1].split("-");
  if (!parts) return undefined;
  const isVersion = (part: string) => /^\d+(?:\.\d+)*$/.test(part) && !/^\d{8}$/.test(part);
  const start = parts.findIndex(isVersion);
  if (start <= 0) return undefined;
  const version: string[] = [];
  for (const part of parts.slice(start)) {
    if (!isVersion(part)) break;
    version.push(...part.split("."));
  }
  const family = parts.slice(0, start).map((part) => part.charAt(0).toUpperCase() + part.slice(1).toLowerCase());
  return `${family.join(" ")} ${version.join(".")}`;
}
