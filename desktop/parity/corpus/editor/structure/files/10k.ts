import { displayPath, isEqualOrInside, pathKey, projectName, rebasePath, HARNESS_LABEL, formatSessionTitle, sessionDisplayTitle, dropContextWindow, presentNotifications, shouldNotify, UNDO_SEND_DELAY_MS, type NotificationIntent } from "@minicode/core";
import { loadFollowUpBehavior, loadUndoSend } from "../features/settings/model/settings";
import { acceptHeldSend, doubtHeldSend, dropHeldSend, heldForUndo, holdDesktopSend, listStatusSessions, reconcileHeldSends, sessionBusy, settleRefusedSend, undoDesktopSend } from "../features/sessions/model/pendingDesktopSend";
import { getStartupCatalog, subscribeStartupCatalog } from "../features/sessions/model/startupCatalog";
import { markForcing, markSteering, pruneSteering, steeringRefusal, unmarkForcing } from "../features/sessions/model/queueSteering";
import { dropQueuedSend, markQueuedSend } from "../features/sessions/model/queuedSends";
import { scopedHarnessCatalog, sessionCatalogReady, sessionCatalogScope } from "../features/sessions/model/harnessCatalog";
import { acceptQuickLaunch } from "./model/quickLaunchSession";
import { host, HostError } from "@minicode/host";
import { localFiles } from "../platform/capabilities";
import { subscribeEnvironment } from "../shared/host/subscribeEnvironment";
import { applyPresentationIntent, reportWindowActivity, reportWindowFocus, subscribePresentationIntents } from "../features/workspace/model/presentationIntents";
import type { MethodParams } from "@minicode/host";

import { bootView, registerWindowEditorPreflight } from "./hostBootstrap";
import { BackendOffline } from "../features/connections/ui/BackendOffline";
import { surfaceTabPresentation } from "../features/workspace/ui/SurfaceTabs";
import { backendPty } from "../features/terminal/model/backendPty";

import {
  closeBackendTerminalFiles,
  restoreBackendTerminals,
  terminalEnvironments,
} from "../features/terminal/model/backendRestore";
import {
  backendSnapshot,
  createBackendRouting,
  subscribeBackendSession,
  subscribeBackendSessions,
  subscribeBackendBindings,
  mergeBackendPaint,
  backendErrorMessage,
  answeredElsewhere,
  supersededRead,
  withBackendBinding,
} from "../features/sessions/model/backendSession";
import { sendReplyOnce } from "../features/sessions/model/replyInFlight";

import { collectWorkspaceSnapshot, normalizeWorkspaceTabs } from "../features/workspace/model/workspaceSnapshot";
import { workspaceInFlightRefs } from "./model/backendRouting";
import { backendShellId } from "../features/sessions/model/backendSessionState";
import { attachBackendNotifications } from "../features/notifications/model/backendNotifications";
import { loadSoundsEnabled, playCue } from "../features/settings/model/sounds";
import { allowsProjectNotification } from "../features/notifications/model/notificationPreferences";
import { knownNotificationProject } from "../features/notifications/model/notificationProjects";

import { useWorkspaceNavigation } from "./hooks/useWorkspaceNavigation";
import { subscribeWorktreeReservations } from "../features/source-control/model/backendWorktreeReservations";
import { type SubmissionAcceptance } from "./model/submissionAcceptance";
import { invoke } from "@tauri-apps/api/core";
import { flushSync } from "react-dom";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ask, message } from "@tauri-apps/plugin-dialog";
import {
  startTransition,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type SetStateAction,
} from "react";
import { Sidebar } from "./shell/Sidebar";
import { ApprovalToasts } from "../features/sessions/ui/ApprovalToasts";
import { HarnessUpdateNotice } from "../features/providers/ui/HarnessUpdateNotice";
import { ConnectionNotice } from "../features/connections/ui/ConnectionNotice";
import { TitleBar, titleTabStripVisible, type Tab as TitleTab } from "./shell/TitleBar";
import { MenuBar } from "./shell/MenuBar";
import { FilePicker } from "../features/files/ui/FilePicker";
import {
  assertWorktreeFilesClosed,
  detachSessionWorktree,
  checkWorktreeRemoval,
  listWorktrees,
  closeReservedFiles,
  removeWorktree,
  reservedTabOpen,
  reservedWorktree,
  WORKTREE_REMOVING_MESSAGE,
  worktreeSessionIds,
  type WorktreeReservation,
  type Worktree,
} from "../features/source-control/model/worktrees";
import { UsageFooter } from "./shell/UsageFooter";
import { useProjectBranches } from "../features/source-control/hooks/useProjectBranches";
import { useInboxActivity } from "../features/inbox/hooks/useInboxUnseen";
import {
  loadProjectRailOpen,
  loadSessionSidebarOpen,
  saveProjectRailOpen,
  saveSessionSidebarOpen,
  type SidebarTabId,
} from "../features/settings/model/appearance";
import { HAS_NATIVE_GLASS, IS_MAC } from "../platform/tauri/platform";
import { loadProjectSidebarTab, saveProjectSidebarTab } from "../features/settings/model/projectSidebarTab";
import { useSessionSort } from "../features/settings/model/sessionSort";
import { useNavigatorProject } from "../features/settings/model/sessionNavigator";
import {
  applyUiScale,
  loadUiScale,
  saveUiScale,
  UI_SCALE_DEFAULT,
  zoomInUiScale,
  zoomOutUiScale,
} from "../features/settings/model/uiScale";
import { resolveZoomKeybinding } from "../features/settings/model/zoomKeybinding";
import {
  resolveAppShortcut,
  resolveSearchScopeShortcut,
} from "../features/settings/model/appShortcuts";
import { loadSearchScope } from "../features/search/model/searchScope";
import type { SearchScope } from "../features/search/model/appSearch";

import {
  notifyGitChanged,
  defaultCwd,
} from "../platform/tauri/fs";
import { pickFolders } from "../features/connections/ui/hostFolderPicker";
import { basename } from "../shared/transcript/pathNames";
import {
  type GitFileDiffKind,
  type GitHistoryCommit,
} from "../shared/transcript/workspaceTypes";
import {
  invalidateProjectFiles,
  prefetchProjectFiles,
  rememberOpenedFile,
  resolveFileOpenRequest,
  resolveOpenablePath,
} from "../features/files/model/fileIndex";
import {
  closeEditorPanes,
  focusedFileTab,
  isChangesTab,
  isPreviewableTab,
  isFilesystemTab,
  isCommitTab,
  newEditorWorkspaceTab,
  newFileTab,
  newChangesTab,
  newCommitTab,
  newSessionChangesTab,
  newArtifactTab,
  newSubagentTab,
  newTab,
  newTerminalFile,
  filesInWorkspaceTabs,
  openAgentTab,
  pinEditorFile,
  openWorkspaceFile,
  previewWorkspaceFile,
  resetTabToSession,
  type ArtifactTabSource,
  type SubagentTabSource,
  type EditorPane,
  type FilePaneTab,
  type WorkspaceTab,
} from "../features/workspace/model/layout";
import { mergeOrderedSubset, orderByIds } from "../shared/lib/reorder";
import {
  addTerminalToDock,
  applyDockGridStyle,
  closeTerminalInDock,
  createProjectTerminal,
  findProjectTerminal,
  focusedDockTerminalId,
  mapProjectTerminal,
  nextDockTerminalTitle,
  patchProjectTerminals,
  reorderDockTerminals,
  selectDockTerminal,
  withDockOpen,
  withDockSide,
  withDockSize,
} from "../features/projects/model/projectTerminal";
import {
  type DockSide,
  type ProjectTerminalDock as ProjectTerminal,
} from "../shared/transcript/projectTerminalTypes";
import { insertTabBesideActive } from "../features/workspace/model/tabGroups";
import {
  confirmCloseTerminal,
  confirmCloseTerminals,
} from "../features/terminal/model/terminalClose";
import {
  listRunningTerminals,
  newTerminalCwd,
  type TerminalMetaPatch,
} from "../features/terminal/model/terminalTab";
import {
  pickTextHarness,
  stopStreaming,
  type ApprovalDecision,
} from "../features/sessions/model/transcriptHelpers";
import type { UserQuestionReply } from "../features/sessions/model/userQuestion";
import {
  latestTurnNeedsHarnessLogin,
  supportsHarnessLogin,
} from "../features/providers/model/authSupport";

import {
  flushSessionCheckpoint,
  keepSessionChanges,
  notifyReviewChanged,
} from "../features/sessions/model/checkpoint";

import {
  type EditorNavigationTarget,
  type OpenFileFn,
} from "../features/search/model/search";
import {
  catalogDefaultHarness,
  defaultSessionChoice,
  mergeModelSettings,
  preferredModelSettings,
  resolveModel,
  saveLastAccessPick,
  saveLastModelPick,
  saveRecentModelChoice,
  turnModelFor,
} from "../features/sessions/model/models";

import {
  addProject,
  archiveProject,
  loadProjects,
  primedProjects,
  openProject,
  subscribeRailProjects,
  type RecentProject,
  isRemoteProjectPath,
  looksLikeProject,
  normalizeProjectPath,
  projectRailItems,
  sameProjectPath,
} from "../features/projects/model/recents";
import { machineProjectsErrors, subscribeMachineProjects } from "../features/projects/model/machineProjects";
import {
  filterTabsForProject,
  findOpenSessionTab,
  planWorkspaceTabClose,
  openWorkspaceSession,
  workspaceTabCwd,
  focusedWorkspaceTabCwd,
  releasableSessionIds,
} from "../features/workspace/model/workspaceTabGroups";
import { getComposerDraft, hasComposerSnapshot } from "../features/sessions/model/draftCache";
import { applyAddToChatRequest } from "../features/sessions/model/addChatToWorkspace";
import { newWorkspaceSession } from "./model/newWorkspaceSession";
import { useStableValue } from "../shared/hooks/useStableValue";
import {
  ADD_TO_CHAT_EVENT,
  type AddToChatRequest,
} from "../features/sessions/model/quoteDraft";
import { createSessionRemover } from "../features/sessions/model/sessionRemoval";

import { listenProviderAccountsChanged } from "../features/providers/model/providerLogins";
import { pruneUnconfirmedSends, settlePendingStops, unconfirmedUserBlock, withUnconfirmedSend, type UnconfirmedSend } from "../features/sessions/model/unconfirmedTurn";
import { sessionNeedsInput, newDefaultSession, newSession, retargetSessionToProject, sessionDraftBlock, sessionWorkCwd, type Attachment, type ComposerTurnOptions, type HarnessId, type LinkedWorkItem, type QueuedMessage, type RuntimeMode, type SendingHold, type Session, type WorkspaceMode } from "../features/sessions/model/session";

import {
  backendSessionId,
  getSession,
  listLinkedSessions,
  listSessionsByProject,
  replaceInFlightSessions,
  saveWorkspaceSnapshot,
  setS
