import { host } from '@minicode/host';
import { effortLevelLabel, isEffortSettingId, menuVisibleSettings, projectModelSettings, temporaryWorktreeBranchName } from '@minicode/core';
import type { AgentModel, Attachment, GitBranches, HostModelCatalog, HostProject, ModelSetting, NoteComposerCard, RuntimeMode, SessionCreateParams } from '@minicode/protocol';
import type { SessionConfig } from '../chat/ComposerMeta';
import type { ClientCommands } from '../data/commands';
import type { MachineKey } from '../data/machines';
import { readProjectCatalog } from '../data/modelCatalog';
import { getSessionIndex } from '../data/sessionIndex';

export function modelKey(model: Pick<AgentModel, 'harness' | 'id'>): string {
  return JSON.stringify([model.harness, model.id]);
}
/** A harness logo already identifies the provider beside a model name. */
export function modelNameWithoutHarness(name: string, harness: string): string {
  const prefix = `${harness} `;
  return name.toLowerCase().startsWith(prefix.toLowerCase()) ? name.slice(prefix.length) : name;
}

/**
 * A catalog display name without the harness already drawn by the logo; for a model the catalog
 * lacks, the name it was recorded under, else its id.
 */
export function modelLabel(model: string, harness?: string, catalog?: HostModelCatalog, recorded?: string): string {
  const name = (harness === undefined ? undefined : catalog?.models[harness]?.find(item => item.id === model)?.name) ?? recorded;
  if (name) return harness === undefined ? name : modelNameWithoutHarness(name, harness);
  return model.slice(model.indexOf(':') + 1) || model;
}

export function visibleSettings(model: AgentModel | undefined): ModelSetting[] {
  return (model?.settings ?? []).filter(setting => setting.kind !== 'unknown' && setting.options.length > 0);
}
/**
 * The model's selects as the desktop's model menu offers them (core `menuVisibleSettings`, no
 * OpenCode agent), the effort first.
 */
export function selectSettings(model: AgentModel | undefined): ModelSetting[] {
  const selects = model ? menuVisibleSettings({ harness: model.harness, settings: visibleSettings(model) }).filter(setting => setting.kind === 'select') : [];
  const effort = selects.find(setting => isEffortSettingId(setting.id));
  return effort ? [effort, ...selects.filter(setting => setting !== effort)] : selects;
}
/**
 * The model's effort: its select with an effort id (core `isEffortSettingId`, as the desktop's
 * `modelEffortSetting`), named by its CLI (Effort, Reasoning, Thinking); none hides the control (root D29).
 */
export function effortSetting(model: AgentModel | undefined): ModelSetting | undefined {
  return selectSettings(model).find(setting => isEffortSettingId(setting.id));
}
/** The model's switches, shown above its selects. */
export function toggleSettings(model: AgentModel | undefined): ModelSetting[] {
  return visibleSettings(model).filter(setting => setting.kind === 'toggle');
}

/** The effort's selected level as the composer shows it. */
export function effortLabel(setting: ModelSetting, values: Record<string, string>): string {
  const value = values[setting.id] ?? setting.value;
  const label = effortLevelLabel(setting.id, value, setting.options.find(option => option.value === value)?.label);
  return label === 'Extra High' ? 'XHigh' : label;
}
const FAST_IDS = ['fast', 'serviceTier'];
const FAST_LABELS = ['fast', 'fast mode'];
const FAST_ON = { values: ['true', 'fast', 'priority'], labels: ['on', 'fast'] };
const FAST_OFF = { values: ['false', 'default', 'standard', 'normal'], labels: ['off', 'standard', 'normal'] };
const named = (text: string, names: readonly string[]) => names.includes(text.toLowerCase());

export function fastModeOn(model: AgentModel | undefined, values: Record<string, string>): boolean {
  const setting = model?.settings?.find(item => FAST_IDS.includes(item.id) || named(item.label, FAST_LABELS));
  if (!setting) return false;
  const pick = (names: typeof FAST_ON) => setting.options.find(option => named(option.value, names.values) || named(option.label, names.labels))?.value;
  const on = pick(FAST_ON);
  return on !== undefined && pick(FAST_OFF) !== undefined && (values[setting.id] ?? setting.value) === on;
}
/** The model's settings with `values` kept where the model offers them, else its defaults. */
export function settingsFor(model: AgentModel, values: Record<string, string> = {}): Record<string, string> {
  return projectModelSettings(visibleSettings(model), values);
}

/**
 * Whether `git.branches` answered from inside a repository. Outside one the daemon lists nothing
 * and names no current branch (BE git.rs `branches`), and `worktrees.list` fails with Git's own
 * message and no reason; inside one HEAD always names a branch, unborn or not, or a commit.
 */
export function isRepository(branches: GitBranches): boolean {
  return branches.current != null || branches.branches.length > 0;
}

type Reads = { models: Promise<HostModelCatalog>; branches: Promise<GitBranches> };
const prefetched = new Map<string, Reads>();
const readKey = (machineKey: MachineKey, projectId: string) => `${machineKey}\n${projectId}`;
function read(project: Pick<HostProject, 'id' | 'cwd'>, env: MachineKey): Reads {
  const options = { env };
  const reads = {
    models: readProjectCatalog(env, project.id),
    branches: host.call('git.branches', { cwd: project.cwd }, options),
  };
  for (const pending of Object.values(reads)) pending.catch(() => {});
  return reads;
}
/** Asks for the page's catalogs when New session is tapped, before the page is pushed (perf test 20). */
export function prefetchNewSession(machineKey: MachineKey, projectId: string) {
  const project = getSessionIndex(machineKey).getProjects().find(item => item.id === projectId);
  if (project) prefetched.set(readKey(machineKey, projectId), read(project, machineKey));
}
/** The tapped project's prefetched catalogs, once; a fresh read for any other project or a repeat. */
export function newSessionReads(machineKey: MachineKey, project: Pick<HostProject, 'id' | 'cwd'>): Reads {
  const key = readKey(machineKey, project.id);
  const reads = prefetched.get(key);
  prefetched.delete(key);
  return reads ?? read(project, machineKey);
}

/**
 * The new worktree a session starts in, the desktop's flow (backendSession.ts `prepareWorkspace`,
 * D60): an `mc/…` branch kept on the draft before `worktrees.create` runs, and the created path
 * after. A retry uses the kept path, or, when the create's answer was lost, the listed worktree
 * on the kept branch (D75), so it never creates a second one.
 */
export async function newWorktree(client: ClientCommands, draft: string, target: { projectId: string; base?: string; env: MachineKey; signal?: AbortSignal }): Promise<{ path: string; branch: string }> {
  const kept = client.getSnapshot().drafts.get(draft)?.worktree;
  if (kept?.path) return { path: kept.path, branch: kept.branch };
  const options = { env: target.env, signal: target.signal };
  const branch = kept?.branch ?? temporaryWorktreeBranchName();
  const base = kept?.base ?? target.base ?? 'HEAD';
  if (!kept) client.setWorktree(draft, { branch, base });
  const listed = kept ? (await host.call('worktrees.list', { projectId: target.projectId }, options)).worktrees.find(tree => tree.branch === branch && !tree.missing) : undefined;
  const path = listed?.path ?? (await host.call('worktrees.create', {
    projectId: target.projectId, branch, existing: false, base,
  }, options)).path;
  if (!target.signal?.aborted) client.setWorktree(draft, { branch, base, path });
  return { path, branch };
}

/**
 * `sessions.create` with its first message (D24): the checkout's folder, a new worktree's temporary
 * branch, and Operator when it was turned on, so that message's turn already runs in it (D249).
 */
export function createParams({ projectId, config, worktreeCwd, autoWorktreeBranch, operator, text, attachments, noteCard, objectives }: {
  projectId: string; config: SessionConfig; worktreeCwd: string; autoWorktreeBranch?: string; operator?: boolean;
  text: string; attachments: readonly Attachment[]; noteCard?: NoteComposerCard; objectives?: readonly string[];
}): SessionCreateParams {
  return {
    projectId, harness: config.harness, model: config.model, modelSettings: config.modelSettings, runtimeMode: config.runtimeMode as RuntimeMode,
    worktreeCwd, ...(autoWorktreeBranch ? { autoWorktreeBranch } : {}), ...(operator ? { agentMode: 'operator' as const } : {}),
    ...(objectives?.length ? { objectives: [...objectives] } : {}),
    initialMessage: { text, ...(attachments.length ? { attachments: [...attachments] } : {}), ...(noteCard ? { presentation: { noteCard } } : {}) },
  };
}
