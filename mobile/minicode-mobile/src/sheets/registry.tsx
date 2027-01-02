import type { ModalEntry } from '@minicode/modals';
import { WorktreeChoiceSheet, type WorktreeChoiceProps } from './WorktreeChoiceSheet';
import { host } from '@minicode/host';
import type { AgentModel, FileText, GitBranches, HostDirectory, HostProject, McpServer, Note, SignInProgress } from '@minicode/protocol';
import type { AccessMode, MachineIconName, Skill, SkillCatalog } from '@minicode/core';
import type { AttachChoice } from '../chat/attachments/useUploads';
import { savedMachines } from '../data/machineList';
import { BrowseSheet, type BrowseSheetProps } from './BrowseSheet';
import {
  AppearanceResetSheet, DisconnectConfirmSheet, NoteDeleteSheet, NoteDiscardSheet, OperatorConfirmSheet, ResetConfirmSheet, SessionsStopSheet, StopAllSheet, UseResetSheet,
  type DisconnectConfirmProps, type NoteDeleteProps, type OperatorConfirmProps, type ResetConfirmProps, type SessionsStopProps, type StopAllProps, type UseResetProps,
} from './ConfirmSheet';
import { AccountPickerSheet, type AccountPickerProps, type AccountPickerResult } from './AccountPickerSheet';
import { AddAccountSheet, type AddAccountChoice } from './AddAccountSheet';
import { LoginActionsSheet, type LoginAction, type LoginActionsProps } from './LoginActionsSheet';
import { FallbackActionsSheet, type FallbackActionsProps, type FallbackSheetAction } from './FallbackActionsSheet';
import { CodeSignInSheet, DeviceSignInSheet, SecretSheet, TokenSheet, type SecretResult, type SecretSheetProps, type SignInSheetProps, type TokenSheetProps } from './SignInSheets';
import { AccessSheet, type AccessSheetProps } from './AccessSheet';
import { AttachNotesSheet, AttachSheet, CommandsSheet, commandsCatalog, type AttachNotesProps, type AttachSheetProps, type CommandsSheetProps } from './AttachSheets';
import { AgentsSheet, type AgentsSheetProps } from './AgentsSheet';
import { JobsSheet, type JobsSheetProps } from './JobsSheet';
import { ObjectivesSheet, type ObjectivePick, type ObjectivesSheetProps } from './ObjectivesSheet';
import { PromptsSheet, type PromptsSheetProps } from './PromptsSheet';
import { QuestionsSheet, type QuestionsSheetProps } from './QuestionsSheet';
import { TasksSheet, type TasksSheetProps } from './TasksSheet';
import { ContextSheet, type ContextSheetProps } from './ContextSheet';
import { AutomationDeleteSheet, AutomationMoreSheet, type AutomationDeleteProps, type AutomationMoreAction, type AutomationMoreProps } from './AutomationSheets';
import { MachineIconSheet, type MachineIconProps } from './MachineIconSheet';
import { MachinePickSheet, type MachinePickProps } from './MachinePickSheet';
import { MachineInfoSheet } from './MachineInfoSheet';
import { McpServerSheet, type McpServerProps } from './McpServerSheet';
import { McpToolsSheet, type McpToolsProps } from './McpToolsSheet';
import { readSkill, SkillSheet, type SkillSheetProps } from './SkillSheet';
import { QueuedMessageSheet, type QueuedMessageAction, type QueuedMessageProps } from './QueuedMessageSheet';
import { QueuedEditSheet, type QueuedEditProps } from './QueuedEditSheet';
import type { QueuedEditResult } from '../chat/queuedEdits';
import type { MachineKey } from '../data/machines';
import { MascotSheet, type MascotSheetProps } from './MascotSheet';
import { PairScanSheet, type PairScanProps } from './PairScanSheet';
import { ModelSheet, type ModelSheetProps } from './ModelSheet';
import { EffortSheet, type EffortSheetProps } from './EffortSheet';
import { ProjectsSheet, type ProjectsChoice, type ProjectsSheetProps } from './ProjectsSheet';
import { ArchiveSessionSheet, DeleteSessionSheet, StopArchiveSheet, RemindSheet, RenameSheet, SessionFallbackSheet, SessionMenuSheet, type ArchiveSessionProps, type DeleteSessionProps, type RemindChoice, type RemindProps, type RenameProps, type SessionFallbackChoice, type SessionMenuAction, type SessionMenuProps } from './SessionSheets';
import type { SheetConfig } from './sheetContext';
import { AccountRotationSheet, type AccountRotationSheetProps } from '../screens/settings/AccountRotationPanel';


/** Every sheet kind: its props, the value it resolves with, and what it prefetches at tap time. */
export type SheetDefs = {
  'machine-info': { props: { machine: string; machines?: never } | { machines: string[]; machine?: never }; result: undefined; data: undefined };
  'worktree-choice': { props: WorktreeChoiceProps; result: string; data: undefined };
  model: { props: ModelSheetProps; result: AgentModel; data: undefined };
  effort: { props: EffortSheetProps; result: true; data: undefined };
  projects: { props: ProjectsSheetProps; result: ProjectsChoice; data: undefined };
  browse: { props: BrowseSheetProps; result: HostProject; data: Promise<HostDirectory> };
  'session-menu': { props: SessionMenuProps; result: SessionMenuAction; data: undefined };
  'session-fallback': { props: { selected: SessionFallbackChoice }; result: SessionFallbackChoice; data: undefined };
  'queued-message': { props: QueuedMessageProps; result: QueuedMessageAction; data: undefined };
  'queued-edit': { props: QueuedEditProps; result: QueuedEditResult; data: undefined };
  rename: { props: RenameProps; result: string; data: undefined };
  'delete-confirm': { props: DeleteSessionProps; result: boolean; data: undefined };
  'stop-archive': { props: Record<string, never>; result: boolean; data: undefined };
  'archive-confirm': { props: ArchiveSessionProps; result: boolean; data: undefined };
  remind: { props: RemindProps; result: RemindChoice; data: undefined };
  'machine-icon': { props: MachineIconProps; result: MachineIconName; data: undefined };
  'disconnect-confirm': { props: DisconnectConfirmProps; result: true; data: undefined };
  'reset-confirm': { props: ResetConfirmProps; result: true; data: undefined };
  'sessions-stop': { props: SessionsStopProps; result: 'stop' | 'keep'; data: undefined };
  'use-reset': { props: UseResetProps; result: true; data: undefined };
  'operator-confirm': { props: OperatorConfirmProps; result: true; data: undefined };
  'stop-all': { props: StopAllProps; result: true; data: undefined };
  'account-rotation': { props: AccountRotationSheetProps; result: undefined; data: undefined };
  'login-actions': { props: LoginActionsProps; result: LoginAction; data: undefined };
  'fallback-actions': { props: FallbackActionsProps; result: FallbackSheetAction; data: undefined };
  'account-picker': { props: AccountPickerProps; result: AccountPickerResult; data: undefined };
  'add-account': { props: Record<string, never>; result: AddAccountChoice; data: undefined };
  'signin-code': { props: SignInSheetProps; result: SignInProgress; data: undefined };
  'signin-device': { props: SignInSheetProps; result: SignInProgress; data: undefined };
  'login-secret': { props: SecretSheetProps; result: SecretResult; data: undefined };
  'login-token': { props: TokenSheetProps; result: undefined; data: undefined };
  mascot: { props: MascotSheetProps; result: true; data: undefined };
  access: { props: AccessSheetProps; result: AccessMode; data: undefined };
  context: { props: ContextSheetProps; result: undefined; data: Promise<GitBranches> };
  agents: { props: AgentsSheetProps; result: undefined; data: undefined };
  jobs: { props: JobsSheetProps; result: undefined; data: undefined };
  objectives: { props: ObjectivesSheetProps; result: ObjectivePick; data: undefined };
  prompts: { props: PromptsSheetProps; result: string; data: undefined };
  tasks: { props: TasksSheetProps; result: undefined; data: undefined };
  questions: { props: QuestionsSheetProps; result: undefined; data: undefined };
  'auto-more': { props: AutomationMoreProps; result: AutomationMoreAction; data: undefined };
  'auto-delete': { props: AutomationDeleteProps; result: true; data: undefined };
  'note-delete': { props: NoteDeleteProps; result: true; data: undefined };
  'note-discard': { props: Record<string, never>; result: true; data: undefined };
  'appearance-reset': { props: Record<string, never>; result: true; data: undefined };
  attach: { props: AttachSheetProps; result: AttachChoice; data: undefined };
  'attach-notes': { props: AttachNotesProps; result: Note; data: undefined };
  commands: { props: CommandsSheetProps; result: Skill; data: Promise<SkillCatalog> };
  'machine-pick': { props: MachinePickProps; result: MachineKey; data: undefined };
  'mcp-tools': { props: McpToolsProps; result: McpServer; data: undefined };
  'mcp-server': { props: McpServerProps; result: undefined; data: undefined };
  skill: { props: SkillSheetProps; result: undefined; data: Promise<FileText> };
  'pair-scan': { props: PairScanProps; result: string; data: undefined };
};

/** Where Add a project opens (root D30): the folder last added from on that machine, else its home when that folder is gone. */
function browseStart(machine: string): Promise<HostDirectory> {
  const home = () => host.call('projects.browse', {}, { env: machine });
  const last = savedMachines().find(entry => entry.environmentId === machine)?.lastAddFolder;
  return last ? host.call('projects.browse', { path: last }, { env: machine }).catch(home) : home();
}

type Entry<K extends keyof SheetDefs> = ModalEntry<SheetDefs[K], SheetConfig>;

export const SHEETS: { [K in keyof SheetDefs]: Entry<K> } = {
  'worktree-choice': { get component() { return WorktreeChoiceSheet; } },
  model: {
    get component() { return ModelSheet; },
    config: { sizing: 'scroll' },
  },
  effort: { get component() { return EffortSheet; } },
  projects: { get component() { return ProjectsSheet; } },
  browse: { get component() { return BrowseSheet; }, config: { sizing: 'scroll' }, prefetch: ({ machineKey }) => browseStart(machineKey) },
  'session-menu': { get component() { return SessionMenuSheet; } },
  'session-fallback': { get component() { return SessionFallbackSheet; } },
  'queued-message': { get component() { return QueuedMessageSheet; } },
  'queued-edit': { get component() { return QueuedEditSheet; } },
  rename: { get component() { return RenameSheet; } },
  'delete-confirm': { get component() { return DeleteSessionSheet; } },
  'stop-archive': { get component() { return StopArchiveSheet; } },
  'archive-confirm': { get component() { return ArchiveSessionSheet; } },
  remind: { get component() { return RemindSheet; } },
  'machine-icon': { get component() { return MachineIconSheet; } },
  'disconnect-confirm': { get component() { return DisconnectConfirmSheet; } },
  'reset-confirm': { get component() { return ResetConfirmSheet; } },
  'sessions-stop': { get component() { return SessionsStopSheet; } },
  'use-reset': { get component() { return UseResetSheet; } },
  'operator-confirm': { get component() { return OperatorConfirmSheet; } },
  'stop-all': { get component() { return StopAllSheet; } },
  'account-rotation': { get component() { return AccountRotationSheet; } },
  'login-actions': { get component() { return LoginActionsSheet; } },
  'fallback-actions': { get component() { return FallbackActionsSheet; } },
  'account-picker': { get component() { return AccountPickerSheet; } },
  'add-account': { get component() { return AddAccountSheet; } },
  'signin-code': { get component() { return CodeSignInSheet; } },
  'signin-device': { get component() { return DeviceSignInSheet; } },
  'login-secret': { get component() { return SecretSheet; } },
  'login-token': { get component() { return TokenSheet; } },
  mascot: { get component() { return MascotSheet; } },
  access: { get component() { return AccessSheet; } },
  context: { get component() { return ContextSheet; }, prefetch: ({ cwd, machineKey }) => host.call('git.branches', { cwd }, { env: machineKey }) },
  agents: { get component() { return AgentsSheet; } },
  jobs: { get component() { return JobsSheet; } },
  objectives: { get component() { return ObjectivesSheet; }, config: { sizing: 'scroll' } },
  prompts: { get component() { return PromptsSheet; }, config: { sizing: 'scroll' } },
  tasks: { get component() { return TasksSheet; }, config: { sizing: 'dynamic-scroll' } },
  questions: { get component() { return QuestionsSheet; }, config: { sizing: 'dynamic-scroll' } },
  'auto-more': { get component() { return AutomationMoreSheet; } },
  'auto-delete': { get component() { return AutomationDeleteSheet; } },
  'note-delete': { get component() { return NoteDeleteSheet; } },
  'note-discard': { get component() { return NoteDiscardSheet; } },
  'appearance-reset': { get component() { return AppearanceResetSheet; } },
  attach: { get component() { return AttachSheet; } },
  'attach-notes': { get component() { return AttachNotesSheet; }, config: { sizing: 'scroll' } },
  commands: { get component() { return CommandsSheet; }, config: { sizing: 'scroll' }, prefetch: commandsCatalog },
  'machine-pick': { get component() { return MachinePickSheet; } },
  'machine-info': { get component() { return MachineInfoSheet; } },
  'mcp-tools': { get component() { return McpToolsSheet; } },
  'mcp-server': { get component() { return McpServerSheet; } },
  skill: { get component() { return SkillSheet; }, config: { sizing: 'full' }, prefetch: props => readSkill(props) },
  'pair-scan': { get component() { return PairScanSheet; } },
};
