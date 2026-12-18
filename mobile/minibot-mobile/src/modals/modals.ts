import { createModals, type BaseConfig } from "@minicode/modals";
import type { GorhomSizing } from "@minicode/modals/gorhom";
import type { MinibotModalDefs } from "@minicode/minibot/demo";
import type { SessionRef } from "@minicode/client";
import type { AgentModel, McpServer, MinibotHome, SignInProgress } from "@minicode/protocol";
import type { LoginProvider } from "@minicode/core";
import type { AccountPickerProps, AccountPickerResult, LiveMinibotSource, SubagentRow } from "@minicode/minibot";
import type { LoginAction } from "../live/Accounts";
import type { ArchivedChatSheetDef } from "../settings/ArchivedChats";
/** The home session with the machine it lives on. */
export type HomeRef = MinibotHome & { environmentId: string };
export type MobileModalDefs = MinibotModalDefs & {
  attach: { props: Record<string, never>; result: "camera" | "photos" | "files"; data: undefined };
  "message-menu": { props: Record<string, never>; result: "copy" | "share"; data: undefined };
  "side-tasks": {
    props: Record<string, never>;
    result: { open: string } | { create: true };
    data: undefined;
  };
  "new-task": { props: Record<string, never>; result: string; data: undefined };
  "archived-chat": ArchivedChatSheetDef;
};
export type MobileModalConfig = BaseConfig & { sizing?: GorhomSizing };
export const modals = createModals<MobileModalDefs, MobileModalConfig>();
export type LiveModalDefs = Pick<MobileModalDefs, 'confirm' | 'attach' | 'message-menu' | 'choice' | 'time' | 'edit-text' | 'archived-chat'> & {
  'background-output': { props: { source: LiveMinibotSource; target: SessionRef; blockId: string; title: string }; result: undefined; data: undefined };
  'background-stop': { props: { source: LiveMinibotSource; target: SessionRef; onConfirm(): Promise<void> }; result: undefined; data: undefined };
  'backend-error': { props: { message: string }; result: undefined; data: undefined };
  'memory-editor': { props: { title: string; value?: string }; result: string; data: undefined };
  'subagents': { props: { target: SessionRef }; result: { open: SubagentRow }; data: undefined };
  'side-tasks': { props: { home: HomeRef | null }; result: { open: SessionRef } | { create: true }; data: undefined };
  'new-task': { props: { home: HomeRef }; result: SessionRef; data: undefined };
  'machine-choice': { props: { selected: string }; result: string; data: undefined };
  'conversation-actions': { props: { title: string; detail: string; enabled: boolean; stoppable: boolean; archivable: boolean }; result: 'archive' | 'stop'; data: undefined };
  'pair-scan': { props: Record<string, never>; result: string | undefined; data: undefined };
  /** `onSave` answers why it failed, or nothing once saved. */
  rename: { props: { label: string; value: string; chars: number; required: boolean; placeholder: string; onSave(name: string): Promise<string | undefined> }; result: undefined; data: undefined };
  'machine-icon': { props: { value: string; onSave(icon: string): Promise<string | undefined> }; result: undefined; data: undefined };
  'account-login': { props: { env: string; provider: LoginProvider; loginId: string; labels: Readonly<Record<string, string>>; error?: string; dismissible: boolean }; result: LoginAction; data: undefined };
  'account-rotation': { props: { env: string; provider: LoginProvider; labels: Readonly<Record<string, string>> }; result: undefined; data: undefined };
  'account-picker': { props: AccountPickerProps & { initialPlaceId?: string }; result: AccountPickerResult; data: undefined };
  'account-secret': { props: { provider: LoginProvider; title: string }; result: string; data: undefined };
  'account-name': { props: { value: string }; result: string; data: undefined };
  /** `loginId` signs that login in again, keeping its provider. */
  'account-add': { props: { env: string; provider?: LoginProvider | 'antigravity'; loginId?: string }; result: { loginId: string; signIn?: SignInProgress }; data: undefined };
  'account-token': { props: { title: string; reveal(): Promise<string> }; result: undefined; data: undefined };
  skill: { props: { environmentId: string; name: string; path: string; harnesses: string }; result: undefined; data: undefined };
  'mcp-server': { props: { environmentId: string; cwd: string; server: McpServer }; result: undefined; data: undefined };
  'model-picker': { props: { environmentId: string; projectId?: string; title: string; selected?: { harness: string; model: string }; boundHarness?: string }; result: AgentModel; data: undefined };
};
export const liveModals = createModals<LiveModalDefs, MobileModalConfig>();
