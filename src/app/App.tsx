import { SshPromptDialog } from "@/modules/ssh/components/SshPromptDialog";
import {
  explorerNavigationScopeKey,
  planRemoteExplorerSessionRelease,
  prepareExplorerNavigation,
  type PendingExplorerNavigation,
} from "@/app/lib/remoteExplorerEnv";
import { useHarnessDesktopContext } from "@/modules/surfaces/lib/useHarnessDesktopContext";
import { toggleHarnessSessions, useLayoutVisibilityStore } from "@/modules/sidebar/layoutVisibility";
import { useSurfaceTerminalCommand } from "@/modules/surfaces/lib/useSurfaceTerminalCommand";
import { useDirectoryTerminalOpening } from "@/modules/surfaces/lib/useDirectoryTerminalOpening";
import { usePathOpening } from "@/modules/surfaces/lib/usePathOpening";
import { useNativeResourceDrop } from "@/modules/surfaces/lib/useNativeResourceDrop";
import { useGitHistoryRequests } from "@/modules/source-control/useGitHistoryRequests";
import { useHarnessSourceControlOpening } from "@/modules/source-control/useHarnessSourceControlOpening";
import type { BlameTarget } from "@/modules/source-control/useBlameOpening";
import {
  requestPathOpening,
  type PathOpeningRequest,
} from "@/modules/surfaces/lib/pathOpeningRequest";
import { nativeFolderSource } from "@/modules/explorer/lib/nativeFolderSelection";
import { useKanbanCardDrop } from "@/modules/notes-board/lib/useKanbanCardDrop";
import { tabDirectoryTarget } from "@/modules/surfaces/lib/tabDirectoryTarget";
import { useHarnessProjectOpening } from "@/modules/surfaces/lib/useHarnessProjectOpening";
import { useTabGitSplit } from "@/modules/surfaces/lib/useTabGitSplit";
import { usePreviewFileNavigation } from "@/modules/preview/lib/usePreviewFileNavigation";
import { usePreviewOpening } from "@/modules/preview/lib/usePreviewOpening";
import { usePreviewOpeningCommand } from "@/modules/preview/lib/usePreviewOpeningCommand";
import { useEditorSplitCreation } from "@/modules/surfaces/lib/useEditorSplitCreation";
import { desktopSurfaceCwd } from "@/modules/surfaces/lib/desktopSurface";
import { useDesktopSurface, useSurfaceDirectoryNavigation } from "@/modules/surfaces/lib/useDesktopSurface";
import { terminalCwdTarget } from "@/app/lib/terminalCwd";
import { planTerminalTitle } from "@/app/lib/terminalTitle";
import { TransferQueuePanel } from "@/modules/ssh-native/components/TransferQueuePanel";
import { decideTransferConflict } from "@/modules/ssh-native/transferBridge";
import { ErrorBoundary } from "@/components/ui/error-boundary";
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from "@/components/ui/resizable";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  getInitialLaunchRequest,
  getLaunchBootstrap,
  type LaunchRequest,
  launchPathKey,
  launchRequestCwd,
  normalizeLaunchPaths,
} from "@/lib/launchRequest";
import { quoteShellArg } from "@/lib/shellQuote";
import { shouldSkipBootDirectoryLaunchRequest } from "@/modules/spaces/lib/bootLaunchRequest";
import { playErrorTone } from "@/lib/sound";
import { IS_ANDROID } from "@/lib/platform";
import { usePresence } from "@/lib/usePresence";
import { useZoom } from "@/lib/useZoom";
import { cn, isMarkdownPath } from "@/lib/utils";
import {
  type AgentLaunchRequest,
  AgentNotificationsBridge,
  findAgentLauncher,
  matchAgentFromTitle,
  nextAttentionTarget,
  validateAgentLaunchCommand,
} from "@/modules/agents";
import { useAgentHistoryStore } from "@/modules/agent-history/store/agentHistoryStore";
import {
  AgentRunBridge,
  AiMiniWindow,
  AiSidebarPanel,
  LocalAgentNotificationsBridge,
  SelectionAskAi,
  useAiBootstrap,
  useAiLiveBridge,
  useChatStore,
  useSelectionAskAi,
} from "@/modules/ai";
import { AiComposerProvider } from "@/modules/ai/lib/composer";
import { canRequestFileAttachment, requestFileAttachment } from "@/modules/ai/lib/fileAttachmentRequest";
import { native } from "@/modules/ai/lib/native";
import {
  GuestConnectDialog,
  type GuestTerminalCredentials,
  HostShareDialog,
  type HostShareTarget,
} from "@/modules/collab";
import { lazyDialog, useFirstOpen } from "@/components/lazyDialog";
import { CommandPalette, createCommandItems } from "@/modules/command-palette";
import { useSshDisconnection } from "@/modules/connections/hooks/useSshDisconnection";
import {
  createLauncherItems,
  type LauncherActionContext,
  ToolLauncher,
} from "@/modules/launcher";
import { useControlBridge } from "@/modules/control";
import { useCompanionPairingPrompt } from "@/modules/companion/useCompanionPairingPrompt";
import { CompanionPairingModal } from "@/modules/companion/CompanionPairingModal";
import {
  type EditorGroupHandle,
  type EditorPaneHandle,
  type IdeProblem,
  type IdeSymbol,
  NewEditorDialog,
  OutlinePanel,
  ProblemsPanel,
  useApplyEditorFontSize,
  useEditorFileSync,
} from "@/modules/editor";
import {
  createNavigationHistory,
  type EditorNavigationLocation,
  navigateHistory,
  recordNavigation,
} from "@/modules/editor/lib/navigationHistory";
import {
  loadNavigationHistory,
  saveNavigationHistory,
} from "@/modules/editor/lib/navigationHistoryStore";
import { FileExplorer, type FileExplorerHandle } from "@/modules/explorer";
import { useTabExplorerReveal } from "@/modules/explorer/lib/useTabExplorerReveal";
import { useNativeFolderOpening } from "@/modules/explorer/lib/useNativeFolderOpening";
import { useExtensionStore } from "@/modules/extensions";
import type { GitHistorySearchHandle } from "@/modules/git-history";
import { useAutomationsRequest } from "@/modules/harness/lib/automationsRequest";
import {
  ensurePreviewTunnel,
  wasLaunchedByPreview,
} from "@/modules/preview/lib/previewTunnels";
import {
  isRemoteCapture,
  resolveCaptureTarget,
  type CaptureTarget,
} from "@/modules/preview/lib/resolveCaptureTarget";
import { getLeafWorkspaceEnv } from "@/modules/terminal/lib/useTerminalSession";
import type { AttentionItem } from "@/modules/agent-feed/lib/attention";
import {
  type AttentionOrigin,
  type TeamView,
  useAgentAttention,
} from "@/modules/agent-feed/lib/attentionStore";
import { lastProjectPath } from "@/modules/harness/lib/recents";
import {
  Header,
  type SearchInlineHandle,
  type SearchTarget,
} from "@/modules/header";
import { useTranslation } from "@/modules/i18n";
import { setLspNavigator } from "@/modules/lsp";
import type { MarkdownSearchHandle } from "@/modules/markdown";
import { KanbanAgentBridge } from "@/modules/notes-board";
import { useSettingsModalStore } from "@/modules/settings/settingsModalStore";
import {
  type DevServerCapture,
  extractLocalPort,
  type PreviewPaneHandle,
  useDevServerCaptureStore,
  useLiveComponentStore,
  useWebServerStore,
} from "@/modules/preview";
import {
  QuickOpenDialog,
  quickOpenScope,
  recordQuickOpenFile,
  workspaceRelativePath,
} from "@/modules/quick-open";
import { openRemoteWorkspace } from "@/modules/remote";
import { closeRemoteSessionById, remoteSessions } from "@/modules/remote/sessionManager";
import { SerialConnectModal } from "@/modules/serial";
import { openSettingsWindow } from "@/modules/settings/openSettingsWindow";
import { usePreferencesStore } from "@/modules/settings/preferences";
import { setShowHidden, setTabStyle } from "@/modules/settings/store";
import {
  type ShortcutHandlers,
  type ShortcutId,
  shouldDisableShortcut,
  useGlobalShortcuts,
} from "@/modules/shortcuts";
import {
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SidebarRail,
  type SidebarViewId,
  useSidebarPanel,
} from "@/modules/sidebar";
import {
  BlameDialog,
  GitCloneModal,
  SourceControlPanel,
  useRepositoryTargeting,
  useSourceControlContext,
} from "@/modules/source-control";
import {
  SpaceSwitcher,
  SpaceWorkspace,
  useSpacePersistence,
  useSpaces,
  useSpacesBoot,
  WorkspaceDragLiveRegion,
} from "@/modules/spaces";
import { planContextualSpaceInsertion } from "@/modules/spaces/lib/contextualInsertion";
import { planWorkspaceDrop } from "@/modules/spaces/lib/planWorkspaceDrop";
import { updateSpaceSplitRatio } from "@/modules/spaces/lib/spaceGeometry";
import { collectLayoutSlots, type SlotId } from "@/modules/spaces/lib/spaceLayout";
import {
  projectPaneBudget,
  tabAssignmentPaneBudget,
  viewSpacePaneBudget,
} from "@/modules/spaces/lib/spacePaneBudget";
import {
  activeTabIdFromStrip,
  activeTabKeyFromViewSpace,
  planTabCloseFocus,
  projectStripEntries,
} from "@/modules/spaces/lib/spaceProjection";
import type {
  WorkspaceDragSource,
  WorkspaceDropTarget,
} from "@/modules/spaces/lib/workspaceDrag";
import {
  probeSshMultiplexer,
  type RemoteMultiplexerProbe,
  type SshConnection,
  SshConnectionDialog,
  SshSessionPickerModal,
} from "@/modules/ssh";
import { ConsoleUptimeWidget, StatusBar } from "@/modules/statusbar";
import { useResidentHarness } from "@/modules/surfaces/lib/useResidentHarness";
import { requestHarnessTerminalAdoption } from "@/modules/surfaces/lib/harnessTerminalAdoption";
import { HarnessRailButton } from "@/modules/sidebar/HarnessRailButton";
import { preloadHarnessApp } from "@/modules/harness/components/HarnessStack";
import {
  ActiveTabsLaunchpad,
  type CloseTabsPlan,
  labelFor,
  type OpenFileTabOptions,
  type PreviewTab,
  selectLocalTerminalSpawnContext,
  type Tab,
  TabSwitcherHud,
  useTabSwitcher,
  useTabs,
  useWindowTitle,
  useWorkspaceCwd,
  VerticalTabBar,
} from "@/modules/tabs";
import {
  saveTabIconPreference,
  tabIconRouteKey,
  type TabIconId,
} from "@/modules/tabs/lib/tabIcon";
import { DEFAULT_SPACE_ID, NO_ACTIVE_TAB_ID } from "@/modules/tabs/lib/useTabs";
import {
  clearFocusedTerminal,
  disposeSession,
  findLeafCwd,
  focusLeafInput,
  getActiveTerminalLeafId,
  getLeafTerminalStats,
  getLiveLeafCwd,
  useLeafWorkspaceEnv,
  hasLeaf,
  leafIds,
  navigateFocusedBlocks,
  type PaneBounds,
  markLeafFocused,
  isAgentActivePty,
  ptyIdForLeaf,
  respawnSession,
  setLeafBlocks,
  type TerminalPaneHandle,
  useAgentActivityStore,
  useTerminalFileDrop,
  waitForLeafConnection,
  whenSessionReady,
  writeToSession,
  useCommandHistoryStore,
} from "@/modules/terminal";
import { toggleDictation } from "@/modules/terminal/dictation/dictation";
import { useTerminalCopilotStore } from "@/modules/terminal/copilot/terminalCopilotStore";
import {
  ThemeProvider,
  useThemeFileEditing,
  WindowVibrancyBridge,
} from "@/modules/theme";
import { UpdaterDialog } from "@/modules/updater";
import { WorkbenchPanel, type WorkbenchBuiltinTab } from "@/modules/workbench";
import {
  type DockerWorkspaceConnection,
  getWslHome,
  isWindowsNativePath,
  LOCAL_WORKSPACE,
  type SerialConnectionConfig,
  useWorkspaceEnvStore,
  type WorkspaceEnv,
  workspaceForDocumentPath,
  workspaceScopeKey,
} from "@/modules/workspace";
import {
  WorkspaceTextEditDialog,
  type WorkspaceTextEditRequest,
} from "@/modules/workspace-edit";
import {
  type WorkspaceSearchHit,
  WorkspaceSearchPanel,
} from "@/modules/workspace-search";
import { BootstrapLoader } from "@/modules/mobile";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useInstallTerminal } from "@/modules/computer-use/useInstallTerminal";
import type { SearchAddon } from "@xterm/addon-search";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { PanelImperativeHandle } from "react-resizable-panels";
import { toast } from "sonner";
import { CloseDialogs } from "./components/CloseDialogs";
import { EmptyWorkspace } from "./components/EmptyWorkspace";
import { WorkspaceContent } from "@/app/components/WorkspaceContent";
import { WorkspaceInputBar } from "./components/WorkspaceInputBar";
import { useAppCloseGuard } from "./hooks/useAppCloseGuard";
import { useLaunchRequests } from "./hooks/useLaunchRequests";
import { useTrayCommands } from "@/app/hooks/useTrayCommands";
import { useTabCloseGuards } from "./hooks/useTabCloseGuards";
import { useWorkspaceSwitcher } from "./hooks/useWorkspaceSwitcher";
import { useProjectTerminalRequests } from "@/app/hooks/useProjectTerminalRequests";
import {
  shouldPickSshMultiplexer,
  type SshMultiplexerSelection,
} from "@/modules/ssh/multiplexerSelection";

const RIGHT_PANEL_DEFAULT_WIDTH = 280;
const RIGHT_PANEL_MIN_WIDTH = 180;
const RIGHT_PANEL_MAX_WIDTH = 800;
const RIGHT_PANEL_WIDTH_STORAGE_KEY = "voktty.rightPanel.width";

function clampRightPanelWidth(width: number): number {
  return Math.min(
    RIGHT_PANEL_MAX_WIDTH,
    Math.max(RIGHT_PANEL_MIN_WIDTH, Math.round(width)),
  );
}

/**
 * Native, single source of truth for "opening something split creates or
 * joins a Space": every entry point that can open a tab side-by-side with
 * the active one (preview/dev-server launch from the top or bottom menu,
 * duplicate tab, split-pane shortcut) resolves the same target view space
 * through this pair of helpers, instead of re-deriving it per call site.
 */
function resolveSpaceJoinTarget(referenceTab: Tab) {
  const spaceId = referenceTab.spaceId;
  const spacesState = useSpaces.getState();
  const existingOwner = spacesState.viewSpaces.find(
    (vs) => !vs.deleted && vs.memberOrder.includes(referenceTab.tabKey),
  );
  const workspaceViewSpace = spacesState.viewSpaces.find(
    (vs) => !vs.deleted && vs.id === `view-${spaceId}`,
  );
  const targetViewSpace = existingOwner ?? workspaceViewSpace;
  const currentMemberCount = targetViewSpace
    ? targetViewSpace.memberOrder.length
    : 1;
  return { spaceId, spacesState, targetViewSpace, currentMemberCount };
}

function hasRoomToSplit(referenceTab: Tab, limit: number): boolean {
  return resolveSpaceJoinTarget(referenceTab).currentMemberCount < limit;
}

/** Joins `newTab` into the space `referenceTab` lives in, creating that
 * space on first use. Returns false (no-op) once the space is at `limit`. */
function joinTabIntoSpaceNextTo(
  referenceTab: Tab,
  newTab: Tab,
  limit: number,
): boolean {
  const { spaceId, spacesState, targetViewSpace, currentMemberCount } =
    resolveSpaceJoinTarget(referenceTab);
  if (currentMemberCount >= limit) return false;

  const targetViewSpaceId = targetViewSpace
    ? targetViewSpace.id
    : spacesState.ensureViewSpace({
        workspaceId: spaceId,
        name: spacesState.spaces.find((s) => s.id === spaceId)?.name ?? spaceId,
        color: spacesState.spaces.find((s) => s.id === spaceId)?.color,
        initialMember: referenceTab.tabKey,
      });

  if (
    !spacesState.viewSpaces
      .find((vs) => vs.id === targetViewSpaceId)
      ?.memberOrder.includes(referenceTab.tabKey)
  ) {
    spacesState.addMemberToViewSpace(
      targetViewSpaceId,
      referenceTab.tabKey,
      limit,
    );
  }
  spacesState.addMemberToViewSpace(targetViewSpaceId, newTab.tabKey, limit);
  spacesState.openViewSpace(targetViewSpaceId);
  spacesState.focusVisualMember(newTab.tabKey);
  return true;
}

function readRightPanelWidth(): number {
  try {
    const stored = window.localStorage.getItem(RIGHT_PANEL_WIDTH_STORAGE_KEY);
    const parsed = stored ? Number.parseInt(stored, 10) : NaN;
    return Number.isFinite(parsed)
      ? clampRightPanelWidth(parsed)
      : RIGHT_PANEL_DEFAULT_WIDTH;
  } catch {
    return RIGHT_PANEL_DEFAULT_WIDTH;
  }
}

const ConnectionsLaunchpad = lazyDialog(
  async () => (await import("@/modules/connections/ConnectionsLaunchpad")).ConnectionsLaunchpad,
);
const LazySettingsModal = lazy(() =>
  import("@/settings/SettingsModal").then((m) => ({ default: m.SettingsModal })),
);
const LazyCommandHistoryModal = lazy(() =>
  import("@/modules/terminal/history/CommandHistoryModal").then((m) => ({
    default: m.CommandHistoryModal,
  })),
);
const LazyOnboardingWizard = lazy(() =>
  import("@/modules/onboarding/OnboardingWizard").then((m) => ({
    default: m.OnboardingWizard,
  })),
);

// Lazy: pulls in the harness icon catalog (chrome/icons.tsx), which must
// stay out of the main window's eager graph (see eager-budget.test.ts).
const BroadcastToAgentsDialog = lazyDialog(
  async () => (await import("@/modules/harness/components/BroadcastToAgentsDialog")).BroadcastToAgentsDialog,
);

// Lazy and mounted only while open: the team communications log polls the
// active project's Claude Code sessions, locally or through the SSH helper.

// Always mounted, loaded after first paint: watches every host behind the
// open tabs for agents that wait for the owner.
const LazyAgentFeedWatcher = lazy(
  () => import("@/modules/agent-feed/components/AgentFeedWatcher"),
);

const LazyHarnessNotch = lazy(() =>
  import("@/modules/harness/chrome/HarnessNotch").then((m) => ({
    default: m.HarnessNotch,
  })),
);

const LazyAgentHistoryModal = lazy(() =>
  import("@/modules/agent-history/components/AgentHistoryModal").then(
    (module) => ({ default: module.AgentHistoryModal }),
  ),
);

const LazyCompanionMobileApp = lazy(() =>
  import("@/modules/companion/CompanionMobileApp").then((module) => ({
    default: module.CompanionMobileApp,
  })),
);

export default function App() {
  if (IS_ANDROID)
    return (
      <Suspense fallback={null}>
        <LazyCompanionMobileApp />
      </Suspense>
    );
  return <DesktopApp />;
}

function DesktopApp() {
  const initialLaunchRequest = getInitialLaunchRequest();
  const initialLaunchCwd = launchRequestCwd(initialLaunchRequest);
  const {
    tabs,
    getTab,
    activeId,
    setActiveId,
    allocId,
    booted,
    replaceTabs,
    warmTabs,
    moveTabToSpace,
    reorderTab,
    reorderTabByGap,
    newTabInSpace,
    markBooted,
    setActiveSpaceForNewTabs,
    newTab,
    newBlockTab,
    newAgentTab,
    newAgentGroupTab,
    newSshTab,
    newSerialTab,
    newGuestTerminalTab,
    newDockerTab,
    newShellTab,
    newWslTab,
    duplicateTab,
    newPrivateTab,
    openFileTab,
    newPreviewTab,
    newMarkdownTab,
    newRdpTab,
    newApiClientTab,
    newHarnessTab,
    newTeamTab,
    setMarkdownView,
    setOverrideLanguage,
    openAiDiffTab,
    closeAiDiffTab,
    openGitDiffTab,
    openCommitHistoryTab,
    openCommitFileDiffTab,
    openCommitDiffTab,
    closeTab,
    closeTabs,
    reopenClosedEditor,
    pinTab,
    updateTab,
    assignTerminalProject,
    setLeafCwd,
    focusPane,
    focusNextPaneInTab,
    swapActivePaneInDirection,
    closeActivePane,
    closePaneByLeaf,
    toggleTabBlocks,
    resetWorkspace,
  } = useTabs(initialLaunchCwd ? { cwd: initialLaunchCwd } : undefined);

  // Scheduled callbacks need the latest pane state instead of a stale closure.
  const { t } = useTranslation();
  const [androidBootstrapped, setAndroidBootstrapped] = useState(false);
  const tabsRef = useRef(tabs);
  const activeIdRef = useRef(activeId);
  const activeSpaceId = useSpaces((s) => s.activeId);
  const spaces = useSpaces((s) => s.spaces);
  const viewSpaces = useSpaces((s) => s.viewSpaces);
  const stripEntries = useSpaces((s) => s.stripEntries);
  const activeStripItem = useSpaces((s) => s.activeStripItem);

  const focusedContextTabId = useMemo(() => {
    const fallbackTabKey =
      tabs.find((tab) => tab.id === activeId)?.tabKey ?? null;
    const focusedTabKey = activeTabKeyFromViewSpace(
      viewSpaces,
      activeStripItem,
      fallbackTabKey,
    );
    return tabs.find((tab) => tab.tabKey === focusedTabKey)?.id ?? activeId;
  }, [activeId, activeStripItem, tabs, viewSpaces]);

  const activeTerminalTab = useMemo(() => {
    const t = tabs.find((x) => x.id === focusedContextTabId);
    return t && t.kind === "terminal" ? t : null;
  }, [focusedContextTabId, tabs]);
  const activeLeafId = activeTerminalTab?.activeLeafId ?? null;

  const searchAddons = useRef<Map<number, SearchAddon>>(new Map());
  const [activeSearchAddon, setActiveSearchAddon] =
    useState<SearchAddon | null>(null);
  const searchInlineRef = useRef<SearchInlineHandle | null>(null);
  const terminalRefs = useRef<Map<number, TerminalPaneHandle>>(new Map());
  const pendingExplorer = useRef(new Map<number, PendingExplorerNavigation>());
  useEffect(() => {
    const pending = pendingExplorer.current;
    return () => pending.clear();
  }, []);
  const explorerWorkspaceEnvsRef = useRef<Map<number, WorkspaceEnv>>(new Map());
  const [, setExplorerWorkspaceRevision] = useState(0);
  const editorRefs = useRef<Map<number, EditorPaneHandle>>(new Map());
  const markdownRefs = useRef<Map<number, MarkdownSearchHandle>>(new Map());
  const editorGroupHandleRef = useRef<EditorGroupHandle | null>(null);
  const pendingEditorNavigation = useRef<
    Map<
      number,
      {
        line?: number;
        column?: number;
        matchLength?: number;
        focus: boolean;
      }
    >
  >(new Map());
  const navigationHistoryRef = useRef(createNavigationHistory());
  const navigationActionRef = useRef<(direction: "back" | "forward") => void>(
    () => {},
  );
  const [navigationAvailability, setNavigationAvailability] = useState({
    canGoBack: false,
    canGoForward: false,
  });
  const previewRefs = useRef<Map<number, PreviewPaneHandle>>(new Map());
  const [activeEditorHandle, setActiveEditorHandle] =
    useState<EditorPaneHandle | null>(null);
  const [workspaceEditContext, setWorkspaceEditContext] = useState<{
    request: WorkspaceTextEditRequest;
    workspace: WorkspaceEnv;
  } | null>(null);
  const [gitHistoryHandle, setGitHistoryHandle] =
    useState<GitHistorySearchHandle | null>(null);
  const { zoomIn, zoomOut, zoomReset } = useZoom();
  useApplyEditorFontSize();
  const initExtensions = useExtensionStore((s) => s.init);
  useEffect(() => {
    void initExtensions();
  }, [initExtensions]);
  const terminalPathDropTarget = useTerminalFileDrop();
  const explorerRef = useRef<FileExplorerHandle>(null);

  // Drives session disposal off the pane tree, not React lifecycles —
  // split/unsplit re-mount components but the leaf is still live.
  const liveLeavesRef = useRef<Set<number>>(new Set());

  const clearWorkspaceState = useCallback(() => {
    for (const id of liveLeavesRef.current) disposeSession(id);
    pendingExplorer.current.clear();
    const explorerTabIds = [...explorerWorkspaceEnvsRef.current.keys()];
    for (const sessionId of planRemoteExplorerSessionRelease(
      explorerWorkspaceEnvsRef.current,
      explorerTabIds,
      tabsRef.current,
      useSpaces.getState().spaces,
    )) {
      void closeRemoteSessionById("workspace", sessionId).catch(() => {});
    }
    explorerWorkspaceEnvsRef.current.clear();
    setExplorerWorkspaceRevision((revision) => revision + 1);
    searchAddons.current.clear();
    terminalRefs.current.clear();
    editorRefs.current.clear();
    pendingEditorNavigation.current.clear();
    navigationHistoryRef.current = createNavigationHistory();
    setNavigationAvailability({ canGoBack: false, canGoForward: false });
    previewRefs.current.clear();
    setActiveSearchAddon(null);
    setActiveEditorHandle(null);
  }, []);

  const workspaceEnv = useWorkspaceEnvStore((s) => s.env);
  const setWorkspaceEnv = useWorkspaceEnvStore((s) => s.setEnv);
  const {
    home,
    launchCwd,
    localHome,
    localLaunchCwd,
    launchCwdResolved,
    activateWorkspaceEnv,
    adoptWorkspaceEnv,
  } = useWorkspaceSwitcher({
    tabsRef,
    workspaceEnv,
    setWorkspaceEnv,
    resetWorkspace,
    clearWorkspaceState,
  });

  const spacesHydrated = useSpaces((s) => s.hydrated);
  const activeSpace = useSpaces((s) =>
    s.spaces.find((space) => space.id === activeSpaceId),
  );
  const activeSpaceIdRef = useRef(activeSpaceId);
  useLayoutEffect(() => {
    tabsRef.current = tabs;
    activeIdRef.current = activeId;
    activeSpaceIdRef.current = activeSpaceId;
  }, [tabs, activeId, activeSpaceId]);
  const sourceControlSpaceId = activeSpaceId ?? DEFAULT_SPACE_ID;

  const { bootError, retryBoot, wasDirectoryRequestAppliedAtBoot } = useSpacesBoot({
    ready: launchCwdResolved,
    initialRequest: initialLaunchRequest,
    launchCwd,
    home,
    allocId,
    replaceTabs,
    markBooted,
    setActiveSpaceForNewTabs,
    adoptWorkspaceEnv,
  });

  const { flushAndPromoteSession } = useSpacePersistence({
    tabs,
    activeId: focusedContextTabId,
    activeSpaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    enabled: booted && spacesHydrated,
    ownerInstanceId: getLaunchBootstrap().instanceId,
  });

  const prevSpaceRef = useRef(activeSpaceId);
  const activeSpaceTabCount = tabs.filter(
    (tab) => tab.spaceId === (activeSpaceId ?? DEFAULT_SPACE_ID),
  ).length;
  useEffect(() => {
    if (!booted || !spacesHydrated || !activeSpaceId) return;
    setActiveSpaceForNewTabs(activeSpaceId);
    const prev = prevSpaceRef.current;
    prevSpaceRef.current = activeSpaceId;
    const meta = useSpaces
      .getState()
      .spaces.find((s) => s.id === activeSpaceId);
    const inSpace = tabsRef.current.filter((t) => t.spaceId === activeSpaceId);
    if (activeSpaceTabCount === 0) {
      setActiveId(NO_ACTIVE_TAB_ID);
      if (activeSpaceId) {
        useSpaces.getState().setEnv(activeSpaceId, LOCAL_WORKSPACE);
        useSpaces
          .getState()
          .setRoot(
            activeSpaceId,
            localLaunchCwd ?? localHome ?? initialLaunchCwd ?? null,
          );
      }
      if (workspaceEnv.kind !== "local") {
        void activateWorkspaceEnv(LOCAL_WORKSPACE);
      }
      return;
    }
    if (prev === null || prev === activeSpaceId) return;
    if (meta) void activateWorkspaceEnv(meta.env);
    // Keep the active tab if it already belongs to the newly active space (a
    // cross-space jump set it explicitly); else fall to the space's last tab.
    if (inSpace.some((t) => t.id === activeId)) return;
    setActiveId(inSpace[inSpace.length - 1].id);
  }, [
    activeSpaceId,
    activeId,
    activeSpaceTabCount,
    booted,
    spacesHydrated,
    setActiveSpaceForNewTabs,
    setActiveId,
    activateWorkspaceEnv,
    workspaceEnv.kind,
  ]);

  const [switcherOpen, setSwitcherOpen] = useState(false);

  const spaceTabs = useMemo(
    () => tabs.filter((t) => t.spaceId === (activeSpaceId ?? DEFAULT_SPACE_ID)),
    [tabs, activeSpaceId],
  );
  const projectedStripItems = useMemo(
    () => projectStripEntries({ tabs, viewSpaces, stripEntries }),
    [tabs, viewSpaces, stripEntries],
  );
  const activeResourceTabId = activeTabIdFromStrip(
    projectedStripItems,
    activeStripItem,
    tabs.find((tab) => tab.id === focusedContextTabId)?.tabKey ?? null,
  );
  const effectiveActiveId = activeResourceTabId ?? focusedContextTabId;
  const activeViewSpace = useMemo(
    () =>
      activeStripItem?.kind === "space"
        ? (viewSpaces.find((space) => space.id === activeStripItem.spaceId) ??
          null)
        : null,
    [activeStripItem, viewSpaces],
  );
  const spaceViewLimit = usePreferencesStore((s) => s.spaceViewLimit);

  useEffect(() => {
    if (!booted || !spacesHydrated) return;
    const activeTabKey =
      tabs.find((tab) => tab.id === activeId)?.tabKey ?? null;
    useSpaces.getState().reconcileLiveTabs(
      tabs.map((tab) => tab.tabKey),
      activeTabKey,
      spaceViewLimit,
    );
  }, [activeId, booted, spaceViewLimit, spacesHydrated, tabs]);

  useEffect(() => {
    if (
      !booted ||
      !activeViewSpace ||
      activeViewSpace.presentation !== "composite"
    ) {
      return;
    }
    const memberKeys = new Set(activeViewSpace.memberOrder);
    const memberTabIds = tabs
      .filter((tab) => memberKeys.has(tab.tabKey) && tab.cold)
      .map((tab) => tab.id);
    if (memberTabIds.length > 0) {
      warmTabs(memberTabIds);
    }
  }, [activeViewSpace, booted, tabs, warmTabs]);
  const selectProjectedTabByIndex = useCallback(
    (index: number) => {
      const item = projectedStripItems[index];
      if (!item) return;
      const tabKey =
        item.kind === "space"
          ? (item.activeTabKey ?? item.tabs[0]?.tabKey)
          : item.tabKey;
      const tab = tabKey
        ? tabsRef.current.find((candidate) => candidate.tabKey === tabKey)
        : undefined;
      if (!tab) return;
      setActiveId(tab.id);
      useSpaces.getState().setActive(tab.spaceId);
      useSpaces.getState().focusVisualMember(tab.tabKey);
    },
    [projectedStripItems, setActiveId],
  );

  const {
    sidebarRef,
    sidebarWidthRef,
    sidebarView,
    initialSidebarCollapsed,
    sidebarCollapsed,
    persistSidebarCollapsed,
    toggleSidebar,
    cycleSidebarView,
    openSidebarView,
    persistSidebarWidth,
    toggleExplorerFocus,
  } = useSidebarPanel(explorerRef);
  const focusMode = useLayoutVisibilityStore((state) => state.focusMode);

  const tabStyle = usePreferencesStore((s) => s.tabStyle);
  const panelOpen = useChatStore((s) => s.panelOpen);
  const miniOpen = useChatStore((s) => s.mini.open);
  const miniCollapsed = useChatStore((s) => s.mini.collapsed);
  const miniPresence = usePresence(miniOpen, 200);

  const verticalTabsPanelRef = useRef<PanelImperativeHandle | null>(null);
  const rightPanelWidthRef = useRef(readRightPanelWidth());
  const [verticalTabsCollapsed, setVerticalTabsCollapsed] = useState(
    () => tabStyle === "horizontal" && !panelOpen,
  );
  const aiSidebarOwnsRightPanelRef = useRef(panelOpen);
  const aiSidebarPreviousCollapsedRef = useRef(tabStyle === "horizontal");

  const persistRightPanelWidth = useCallback((width: number) => {
    if (width <= 0) return;
    const clamped = clampRightPanelWidth(width);
    rightPanelWidthRef.current = clamped;
    try {
      window.localStorage.setItem(
        RIGHT_PANEL_WIDTH_STORAGE_KEY,
        String(clamped),
      );
    } catch {
      // storage may fail in private mode
    }
  }, []);

  const toggleTabStyle = useCallback(() => {
    const next = tabStyle === "horizontal" ? "vertical" : "horizontal";
    void setTabStyle(next);
    const p = verticalTabsPanelRef.current;
    if (!p) return;
    if (next === "vertical") {
      p.resize(`${rightPanelWidthRef.current}px`);
    } else if (!panelOpen) {
      p.collapse();
    }
  }, [tabStyle, panelOpen]);

  const [newEditorOpen, setNewEditorOpen] = useState(false);
  const pendingSpaceSlotRef = useRef<{
    viewSpaceId: string;
    slotId: SlotId;
  } | null>(null);
  const pendingAdaptiveViewSpaceRef = useRef<string | null>(null);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [commandPaletteMode, setCommandPaletteMode] = useState<
    "commands" | "content"
  >("commands");
  const [quickOpenOpen, setQuickOpenOpen] = useState(false);
  const [workspaceSearchMounted, setWorkspaceSearchMounted] = useState(
    sidebarView === "search",
  );
  const [workspaceSearchFocusRequest, setWorkspaceSearchFocusRequest] =
    useState(0);
  const [activeTabsLaunchpadOpen, setActiveTabsLaunchpadOpen] = useState(false);
  const [connectionsLaunchpadOpen, setConnectionsLaunchpadOpen] =
    useState(false);
  const openCommandPalette = useCallback(() => {
    setCommandPaletteMode("commands");
    setCommandPaletteOpen(true);
  }, []);
  const openWorkspaceSearch = useCallback(() => {
    setWorkspaceSearchMounted(true);
    openSidebarView("search");
    setWorkspaceSearchFocusRequest((request) => request + 1);
  }, [openSidebarView]);
  const openOutline = useCallback(() => {
    openSidebarView("outline");
  }, [openSidebarView]);
  const openProblems = useCallback(() => {
    openSidebarView("problems");
  }, [openSidebarView]);
  const [runDebugInitialTab, setRunDebugInitialTab] =
    useState<WorkbenchBuiltinTab | null>(null);
  const openRunDebug = useCallback(
    (tab?: WorkbenchBuiltinTab) => {
      setRunDebugInitialTab(tab ?? null);
      openSidebarView("run-debug");
    },
    [openSidebarView],
  );
  const handleSidebarViewSelect = useCallback(
    (view: SidebarViewId) => {
      if (view === "search") {
        setWorkspaceSearchMounted(true);
        setWorkspaceSearchFocusRequest((request) => request + 1);
      }
      cycleSidebarView(view);
    },
    [cycleSidebarView],
  );
  const openQuickOpen = useCallback(() => {
    setQuickOpenOpen(true);
  }, []);
  const openActiveTabsLaunchpad = useCallback(() => {
    setActiveTabsLaunchpadOpen(true);
  }, []);
  const openConnectionsLaunchpad = useCallback(() => {
    setConnectionsLaunchpadOpen(true);
  }, []);
  const focusInput = useChatStore((s) => s.focusInput);
  const closePanel = useChatStore((s) => s.closePanel);
  const openMini = useChatStore((s) => s.openMini);
  const closeMini = useChatStore((s) => s.closeMini);
  const presentChat = useChatStore((s) => s.presentChat);
  const [aiSidebarMounted, setAiSidebarMounted] = useState(panelOpen);
  const agentHistoryOpen = useAgentHistoryStore((state) => state.isOpen);
  const agentHistoryMounted = useFirstOpen(agentHistoryOpen);
  const settingsMounted = useFirstOpen(useSettingsModalStore((s) => s.open));
  const historyMounted = useFirstOpen(useCommandHistoryStore((s) => s.isOpen));
  const setLive = useChatStore((s) => s.setLive);
  const respondToApproval = useChatStore((s) => s.respondToApproval);

  useEffect(() => {
    if (panelOpen) setAiSidebarMounted(true);
  }, [panelOpen]);

  useEffect(() => {
    const panel = verticalTabsPanelRef.current;
    if (!panel) return;

    try {
      if (panelOpen) {
        if (!aiSidebarOwnsRightPanelRef.current) {
          aiSidebarPreviousCollapsedRef.current = verticalTabsCollapsed;
          aiSidebarOwnsRightPanelRef.current = true;
        }
        const currentPx = panel.getSize()?.inPixels ?? 0;
        if (currentPx <= 0) {
          panel.resize(`${rightPanelWidthRef.current}px`);
        }
        return;
      }

      if (!aiSidebarOwnsRightPanelRef.current) return;
      aiSidebarOwnsRightPanelRef.current = false;
      if (aiSidebarPreviousCollapsedRef.current) panel.collapse();
      else panel.resize(`${rightPanelWidthRef.current}px`);
    } catch {
      // Safe fallback if panel is unmounted or in transitional state
    }
  }, [panelOpen, verticalTabsCollapsed]);

  const { hasComposer, keysLoaded } = useAiBootstrap();
  const activeAgentSessionId = useChatStore((s) => s.activeSessionId);

  useEffect(() => {
    if (!keysLoaded || hasComposer) return;
    closePanel();
    closeMini();
    setAiSidebarMounted(false);
  }, [closeMini, closePanel, hasComposer, keysLoaded]);

  const activeTab = tabs.find((t) => t.id === effectiveActiveId);
  const activeTabKey = activeTab?.tabKey ?? null;
  const activeContextViewSpace = useMemo(() => {
    if (activeViewSpace) return activeViewSpace;
    if (!activeTabKey) return null;
    return (
      viewSpaces.find(
        (space) => !space.deleted && space.memberOrder.includes(activeTabKey),
      ) ?? null
    );
  }, [activeTabKey, activeViewSpace, viewSpaces]);
  const harnessContext = useHarnessDesktopContext({ activeTab, tabsRef, updateTab, lastProjectPath });
  const { projectCwd: activeHarnessCwd, folder: activeHarnessFolder, setProjectFallback: setHarnessCwd } = harnessContext;

  const activeLeafWorkspaceEnv = useLeafWorkspaceEnv(
    activeTab?.kind === "terminal" ? activeTab.activeLeafId : null,
  );
  const activeTabWorkspaceEnv = useMemo(() => {
    if (activeSpaceTabCount === 0) return LOCAL_WORKSPACE;
    // A local Harness project inside a Space that also holds an SSH tab must
    // not show, browse or run Git against that SSH host. Only a Windows path
    // is unambiguously local: a remote project's resolved folder is a POSIX
    // path, and judging it against the Space's root flipped the Space between
    // local and SSH while the remote project kept reconnecting it.
    const harnessFolder =
      activeTab?.kind === "harness"
        ? (activeHarnessFolder ?? activeHarnessCwd)
        : null;
    if (harnessFolder && isWindowsNativePath(harnessFolder)) {
      return LOCAL_WORKSPACE;
    }
    if (activeTab?.kind === "terminal") {
      return (
        activeLeafWorkspaceEnv ?? activeTab.workspaceEnv ?? LOCAL_WORKSPACE
      );
    }
    if (
      activeTab &&
      "path" in activeTab &&
      typeof (activeTab as { path?: unknown }).path === "string"
    ) {
      const pathTab = activeTab as {
        path: string;
        workspaceEnv?: WorkspaceEnv;
      };
      return workspaceForDocumentPath(
        pathTab.workspaceEnv ?? activeSpace?.env,
        pathTab.path,
      );
    }
    return activeSpace?.env ?? LOCAL_WORKSPACE;
  }, [
    activeSpaceTabCount,
    activeTab,
    activeSpace?.env,
    activeHarnessCwd,
    activeHarnessFolder,
    activeLeafWorkspaceEnv,
  ]);

  const localFallbackRoot =
    localLaunchCwd ?? localHome ?? initialLaunchCwd ?? null;
  const spaceFallbackRoot =
    activeSpaceTabCount === 0 ||
    !activeSpace?.env ||
    activeSpace.env.kind === "local"
      ? localFallbackRoot
      : (activeSpace?.root ?? launchCwd ?? home);

  const { explorerRoot, explorerTerminalId, inheritedCwdForNewTab } =
    useWorkspaceCwd(
      harnessContext.workspaceTab,
      tabs,
      spaceFallbackRoot,
      activeSpaceId ?? DEFAULT_SPACE_ID,
    );

  const effectiveExplorerRoot = activeHarnessFolder || explorerRoot;
  const explorerTerminal =
    explorerTerminalId === null
      ? undefined
      : tabs.find((tab) => tab.id === explorerTerminalId);
  const explorerLeafWorkspaceEnv = useLeafWorkspaceEnv(
    explorerTerminal?.kind === "terminal"
      ? explorerTerminal.activeLeafId
      : null,
  );
  const activeExplorerWorkspaceEnv =
    activeSpaceTabCount === 0
      ? LOCAL_WORKSPACE
      : ((explorerTerminalId !== null
          ? explorerWorkspaceEnvsRef.current.get(explorerTerminalId)
          : undefined) ??
        (explorerTerminal?.kind === "terminal"
          ? (explorerLeafWorkspaceEnv ??
            explorerTerminal.workspaceEnv ??
            LOCAL_WORKSPACE)
          : (activeSpace?.env ?? LOCAL_WORKSPACE)));
  const activeWorkspaceSessionId =
    activeTab &&
    "workspaceEnv" in activeTab &&
    activeTab.workspaceEnv?.kind === "ssh"
      ? activeTab.workspaceEnv.sessionId
      : undefined;
  const activeWorkspaceTabId =
    activeTab?.kind === "terminal" ||
    activeTab?.kind === "editor" ||
    activeTab?.kind === "markdown"
      ? activeTab.id
      : null;

  useEffect(() => {
    useLiveComponentStore
      .getState()
      .setActiveWorkspaceRoot(
        effectiveExplorerRoot || activeSpace?.root || null,
      );
  }, [effectiveExplorerRoot, activeSpace?.root]);

  useEffect(() => {
    if (!booted || !spacesHydrated || !activeSpaceId) return;
    void activateWorkspaceEnv(activeTabWorkspaceEnv)
      .then((prepared) => {
        if (prepared) {
          useSpaces.getState().setEnv(activeSpaceId, prepared);
          if (prepared.kind === "ssh") {
            useSpaces.getState().setRoot(activeSpaceId, prepared.root);
          } else if (prepared.kind === "local") {
            useSpaces
              .getState()
              .setRoot(
                activeSpaceId,
                localLaunchCwd ?? localHome ?? initialLaunchCwd ?? null,
              );
          }
        }
        if (
          prepared?.kind === "ssh" &&
          activeWorkspaceTabId !== null &&
          activeWorkspaceSessionId !== prepared.sessionId
        ) {
          updateTab(activeWorkspaceTabId, { workspaceEnv: prepared });
        }
      })
      .catch((error) => {
        console.error("[voktty] automatic workspace activation failed", error);
      });
  }, [
    activeWorkspaceTabId,
    activeWorkspaceSessionId,
    activeTabWorkspaceEnv,
    activateWorkspaceEnv,
    activeSpaceId,
    booted,
    spacesHydrated,
    updateTab,
    localLaunchCwd,
    localHome,
    initialLaunchCwd,
  ]);
  const isTerminalTab = activeTab?.kind === "terminal";
  const isBlockTab = activeTerminalTab?.blocks === true;
  const isEditorTab = activeTab?.kind === "editor";
  const isMarkdownTab = activeTab?.kind === "markdown";
  const isGitHistoryTab = activeTab?.kind === "git-history";

  useEditorFileSync({ tabs, tabsRef, editorRefs, workspace: workspaceEnv });
  useThemeFileEditing({ tabsRef, openFileTab });

  const quickOpenRoot = effectiveExplorerRoot ?? launchCwd ?? home;
  const workspaceSearchDirtyPaths = useMemo(
    () =>
      tabs.flatMap((tab) =>
        tab.kind === "editor" && tab.dirty ? [tab.path] : [],
      ),
    [tabs],
  );
  const handleWorkspaceEditRequest = useCallback(
    (request: WorkspaceTextEditRequest) => {
      setWorkspaceEditContext({ request, workspace: activeTabWorkspaceEnv });
    },
    [activeTabWorkspaceEnv],
  );
  const recentFilePath =
    activeTab?.kind === "editor" || activeTab?.kind === "markdown"
      ? activeTab.path
      : null;

  useEffect(() => {
    if (!quickOpenRoot || !recentFilePath) return;
    const relative = workspaceRelativePath(quickOpenRoot, recentFilePath);
    if (!relative) return;
    recordQuickOpenFile(
      quickOpenScope(quickOpenRoot, workspaceScopeKey(activeTabWorkspaceEnv)),
      relative,
    );
  }, [recentFilePath, activeTabWorkspaceEnv, quickOpenRoot]);

  useWindowTitle(activeTab, explorerRoot, activeContextViewSpace?.name);

  useEffect(() => {
    setActiveSearchAddon(
      activeLeafId !== null
        ? (searchAddons.current.get(activeLeafId) ?? null)
        : null,
    );
    setActiveEditorHandle(editorRefs.current.get(effectiveActiveId) ?? null);
  }, [effectiveActiveId, activeLeafId]);

  const handleSearchReady = useCallback(
    (leafId: number, addon: SearchAddon) => {
      searchAddons.current.set(leafId, addon);
      if (leafId === activeLeafId) setActiveSearchAddon(addon);
    },
    [activeLeafId],
  );

  const disposeTab = useCallback(
    (id: number) => {
      const closingTab = tabsRef.current.find((t) => t.id === id);
      if (!closingTab || closingTab.locked) return;
      const focusPlan = planTabCloseFocus(
        projectedStripItems,
        tabsRef.current,
        id,
        effectiveActiveId,
      );
      pendingExplorer.current.delete(id);
      const explorerEnv = explorerWorkspaceEnvsRef.current.get(id);
      if (explorerEnv) {
        const sessionsToClose = planRemoteExplorerSessionRelease(
          explorerWorkspaceEnvsRef.current,
          [id],
          tabsRef.current,
          useSpaces.getState().spaces,
        );
        explorerWorkspaceEnvsRef.current.delete(id);
        setExplorerWorkspaceRevision((revision) => revision + 1);
        for (const sessionId of sessionsToClose) {
          void closeRemoteSessionById("workspace", sessionId).catch(() => {});
        }
      }
      if (closingTab && closingTab.kind === "preview" && closingTab.url) {
        const port = extractLocalPort(closingTab.url);
        if (port) {
          const remainingWithSamePort = tabsRef.current.filter(
            (t) =>
              t.id !== id &&
              t.kind === "preview" &&
              t.url &&
              extractLocalPort(t.url) === port,
          );
          if (remainingWithSamePort.length === 0) {
            void useWebServerStore.getState().stopServerByUrl(closingTab.url);
          }
        }
      }

      editorRefs.current.delete(id);
      previewRefs.current.delete(id);
      closeTab(
        id,
        focusPlan.activeWasClosed ? focusPlan.nextActiveId : undefined,
      );
      if (
        focusPlan.activeWasClosed &&
        focusPlan.nextSpaceId &&
        focusPlan.nextTabKey
      ) {
        const spaces = useSpaces.getState();
        spaces.setActive(focusPlan.nextSpaceId);
        spaces.focusVisualMember(focusPlan.nextTabKey);
      }

      const remainingTabs = tabsRef.current.filter((t) => t.id !== id);
      const spaceId = closingTab.spaceId;
      const remainingInSpace = remainingTabs.filter(
        (t) => t.spaceId === spaceId,
      );
      const remainingSshTabs = remainingInSpace.filter(
        (t) => "workspaceEnv" in t && t.workspaceEnv?.kind === "ssh",
      );
      if (spaceId && remainingSshTabs.length === 0) {
        useSpaces.getState().setEnv(spaceId, LOCAL_WORKSPACE);
        useSpaces
          .getState()
          .setRoot(
            spaceId,
            localLaunchCwd ?? localHome ?? initialLaunchCwd ?? null,
          );
        if (spaceId === activeSpaceId) {
          void activateWorkspaceEnv(LOCAL_WORKSPACE);
        }
      }
    },
    [
      closeTab,
      effectiveActiveId,
      projectedStripItems,
      activeSpaceId,
      activateWorkspaceEnv,
      localLaunchCwd,
      localHome,
      initialLaunchCwd,
    ],
  );

  const disposeTabs = useCallback(
    (anchorId: number, plan: CloseTabsPlan) => {
      const closedTabs = tabsRef.current.filter((t) =>
        plan.closeIds.includes(t.id),
      );
      const closedTabIds = closedTabs.map((tab) => tab.id);
      const explorerSessionsToClose = planRemoteExplorerSessionRelease(
        explorerWorkspaceEnvsRef.current,
        closedTabIds,
        tabsRef.current,
        useSpaces.getState().spaces,
      );
      let removedExplorerWorkspace = false;
      for (const tab of closedTabs) {
        pendingExplorer.current.delete(tab.id);
        const explorerEnv = explorerWorkspaceEnvsRef.current.get(tab.id);
        if (explorerEnv) {
          explorerWorkspaceEnvsRef.current.delete(tab.id);
          removedExplorerWorkspace = true;
        }
        if (tab.kind === "preview" && tab.url) {
          const port = extractLocalPort(tab.url);
          if (port) {
            const remainingWithSamePort = tabsRef.current.filter(
              (t) =>
                !plan.closeIds.includes(t.id) &&
                t.kind === "preview" &&
                t.url &&
                extractLocalPort(t.url) === port,
            );
            if (remainingWithSamePort.length === 0) {
              void useWebServerStore.getState().stopServerByUrl(tab.url);
            }
          }
        }
      }

      for (const sessionId of explorerSessionsToClose) {
        void closeRemoteSessionById("workspace", sessionId).catch(() => {});
      }

      const closedIds = closeTabs(anchorId, plan);
      if (removedExplorerWorkspace) {
        setExplorerWorkspaceRevision((revision) => revision + 1);
      }
      for (const id of closedIds) {
        editorRefs.current.delete(id);
        previewRefs.current.delete(id);
      }

      const remainingTabs = tabsRef.current.filter(
        (t) => !plan.closeIds.includes(t.id),
      );
      const affectedSpaceIds = new Set(
        closedTabs.map((t) => t.spaceId).filter(Boolean),
      );
      for (const spaceId of affectedSpaceIds) {
        const remainingInSpace = remainingTabs.filter(
          (t) => t.spaceId === spaceId,
        );
        const remainingSshTabs = remainingInSpace.filter(
          (t) => "workspaceEnv" in t && t.workspaceEnv?.kind === "ssh",
        );
        if (remainingSshTabs.length === 0) {
          useSpaces.getState().setEnv(spaceId, LOCAL_WORKSPACE);
          useSpaces
            .getState()
            .setRoot(
              spaceId,
              localLaunchCwd ?? localHome ?? initialLaunchCwd ?? null,
            );
          if (spaceId === activeSpaceId) {
            void activateWorkspaceEnv(LOCAL_WORKSPACE);
          }
        }
      }
    },
    [
      closeTabs,
      activeSpaceId,
      activateWorkspaceEnv,
      localLaunchCwd,
      localHome,
      initialLaunchCwd,
    ],
  );

  const {
    pendingCloseTab,
    pendingTerminalCloseTab,
    pendingDeleteTabs,
    pendingCloseMany,
    closeManyConfirming,
    handleClose,
    handleCloseTabsToRight,
    handleCloseOtherTabs,
    handleCloseAllTabs,
    confirmClose,
    cancelClose,
    confirmTerminalClose,
    cancelTerminalClose,
    confirmDeleteClose,
    cancelDeleteClose,
    confirmCloseMany,
    cancelCloseMany,
    handlePathDeleted,
  } = useTabCloseGuards({
    tabs,
    activeId: effectiveActiveId,
    disposeTab,
    disposeTabs,
  });

  const { pendingAppClose, confirmAppClose, cancelAppClose } = useAppCloseGuard(
    tabsRef,
    flushAndPromoteSession,
  );

  useEffect(() => {
    const live = new Set<number>();
    for (const t of tabs) {
      if (t.kind === "terminal") {
        for (const id of leafIds(t.paneTree)) live.add(id);
      }
    }
    for (const id of liveLeavesRef.current) {
      if (!live.has(id)) disposeSession(id);
    }
    liveLeavesRef.current = live;
    for (const k of [...terminalRefs.current.keys()])
      if (!live.has(k)) terminalRefs.current.delete(k);
    for (const k of [...searchAddons.current.keys()])
      if (!live.has(k)) searchAddons.current.delete(k);
  }, [tabs]);

  useEffect(() => {
    const tab = tabsRef.current.find((t) => t.id === effectiveActiveId);
    if (tab?.kind !== "terminal") return;
    const ptyIds = leafIds(tab.paneTree).flatMap((leafId) => {
      const ptyId = ptyIdForLeaf(leafId);
      return ptyId === null ? [] : [ptyId];
    });
    useAgentActivityStore.getState().acknowledgeAttention(ptyIds);
  }, [effectiveActiveId]);

  // Most-recently-used tab ids, most recent first, pruned to live tabs. Drives
  // the Ctrl+Tab quick switcher so it cycles by recency, not strip order.
  const mruRef = useRef<number[]>([effectiveActiveId]);
  useEffect(() => {
    activeIdRef.current = effectiveActiveId;
    mruRef.current = [
      effectiveActiveId,
      ...mruRef.current.filter((id) => id !== effectiveActiveId),
    ];
  }, [effectiveActiveId]);
  useEffect(() => {
    const live = new Set(tabs.map((t) => t.id));
    mruRef.current = mruRef.current.filter((id) => live.has(id));
  }, [tabs]);

  const getSwitcherOrder = useCallback(() => {
    const currentTabs = tabsRef.current;
    const state = useSpaces.getState();
    const visualItems = projectStripEntries({
      tabs: currentTabs,
      viewSpaces: state.viewSpaces,
      stripEntries: state.stripEntries,
    });
    const visualIds = visualItems.flatMap((item) => {
      const tabKey =
        item.kind === "space"
          ? (item.activeTabKey ?? item.tabs[0]?.tabKey)
          : item.tabKey;
      const tab = tabKey
        ? currentTabs.find((candidate) => candidate.tabKey === tabKey)
        : undefined;
      return tab ? [tab.id] : [];
    });
    const present = new Set(visualIds);
    const ordered = mruRef.current.filter((id) => present.has(id));
    for (const id of visualIds) if (!ordered.includes(id)) ordered.push(id);
    return [
      activeIdRef.current,
      ...ordered.filter((id) => id !== activeIdRef.current),
    ];
  }, []);

  const { state: switcherState, step: stepSwitcher } = useTabSwitcher({
    getOrder: getSwitcherOrder,
    onCommit: (id) => {
      const tab = tabsRef.current.find((candidate) => candidate.id === id);
      if (!tab) return;
      setActiveId(id);
      useSpaces.getState().setActive(tab.spaceId);
      useSpaces.getState().focusVisualMember(tab.tabKey);
    },
  });

  const cycleSpace = useCallback((delta: 1 | -1) => {
    const { spaces, activeId: sid, setActive } = useSpaces.getState();
    if (spaces.length < 2) return;
    const idx = spaces.findIndex((s) => s.id === sid);
    const next = (idx + delta + spaces.length) % spaces.length;
    setActive(spaces[next].id);
  }, []);

  const captureActiveSelection = useCallback((): string | null => {
    const t = tabs.find((x) => x.id === effectiveActiveId);
    if (!t) return null;
    if (t.kind === "terminal") {
      const lid = t.activeLeafId;
      return terminalRefs.current.get(lid)?.getSelection() ?? null;
    }
    if (t.kind === "editor") {
      return editorRefs.current.get(effectiveActiveId)?.getSelection() ?? null;
    }
    return null;
  }, [tabs, effectiveActiveId]);

  const togglePanelAndFocus = useCallback(() => {
    if (!hasComposer) {
      void openSettingsWindow("models");
      return;
    }
    if (panelOpen) {
      closePanel();
    } else if (miniOpen && !miniCollapsed) {
      closeMini();
    } else {
      openMini();
      focusInput(null);
    }
  }, [
    closeMini,
    closePanel,
    hasComposer,
    miniOpen,
    miniCollapsed,
    openMini,
    panelOpen,
    focusInput,
  ]);

  const attachSelection = useChatStore((s) => s.attachSelection);

  const handleAttachFileToAgent = useCallback(
    (path: string, workspace: WorkspaceEnv, isCurrent: () => boolean = () => true) => {
      if (!isCurrent()) return;
      if (!canRequestFileAttachment(path, workspace)) {
        toast.info(t("git.unsupportedFilesystem"));
        return;
      }
      if (!hasComposer) {
        void openSettingsWindow("models");
        return;
      }
      if (!requestFileAttachment(path, workspace, isCurrent) || !isCurrent()) return;
      presentChat();
      if (!isCurrent()) return;
      focusInput(null);
    },
    [hasComposer, presentChat, focusInput, t],
  );

  const [blameTarget, setBlameTarget] = useState<BlameTarget | null>(null);

  const askFromSelection = useCallback(() => {
    if (!hasComposer) {
      void openSettingsWindow("models");
      return;
    }
    const selection = captureActiveSelection();
    if (!selection || !selection.trim()) {
      focusInput(null);
      return;
    }
    const source: "terminal" | "editor" =
      activeTab?.kind === "editor" ? "editor" : "terminal";
    attachSelection(selection, source);
    focusInput(null);
  }, [
    hasComposer,
    captureActiveSelection,
    focusInput,
    attachSelection,
    activeTab,
  ]);

  const editFromSelection = useCallback(() => {
    if (activeTab?.kind !== "editor") return;
    editorRefs.current.get(effectiveActiveId)?.triggerInlineAi();
  }, [effectiveActiveId, activeTab]);

  const { askPopup, setAskPopup, onAskFromSelection } = useSelectionAskAi({
    captureActiveSelection,
    askFromSelection,
  });
  const askPresence = usePresence(Boolean(askPopup), 120);

  const contextualInsertionTarget = useCallback(
    (terminalLeaves = 0): string | null => {
      const state = useSpaces.getState();
      const plan = planContextualSpaceInsertion(
        state.viewSpaces,
        state.activeStripItem,
        spaceViewLimit,
      );
      if (plan.kind === "standalone") return null;
      const viewSpace = state.viewSpaces.find(
        (candidate) => candidate.id === plan.viewSpaceId,
      );
      if (!viewSpace) return null;
      const current = viewSpacePaneBudget(
        tabsRef.current,
        viewSpace.memberOrder,
      );
      if (
        terminalLeaves > 0 &&
        !projectPaneBudget(current.current, terminalLeaves, current.max).allowed
      ) {
        return null;
      }
      return plan.viewSpaceId;
    },
    [spaceViewLimit],
  );

  const appendCreatedTabToViewSpace = useCallback(
    (viewSpaceId: string, tabId: number) => {
      window.setTimeout(() => {
        const tab = tabsRef.current.find((candidate) => candidate.id === tabId);
        if (!tab) return;
        const state = useSpaces.getState();
        const viewSpace = state.viewSpaces.find(
          (candidate) => candidate.id === viewSpaceId,
        );
        if (!viewSpace) return;
        if (
          !tabAssignmentPaneBudget(
            tabsRef.current,
            viewSpace.memberOrder,
            tab.tabKey,
          ).allowed
        ) {
          toast.error(t("spaces.rendererCapacity"));
          return;
        }
        if (
          !state.addMemberToViewSpace(viewSpaceId, tab.tabKey, spaceViewLimit)
        ) {
          toast.error(t("spaces.maxSlots"));
          return;
        }
        state.openViewSpace(viewSpaceId);
        state.setActive(tab.spaceId);
        state.focusVisualMember(tab.tabKey);
        setActiveSpaceForNewTabs(tab.spaceId);
        setActiveId(tab.id);
      }, 0);
    },
    [setActiveId, setActiveSpaceForNewTabs, spaceViewLimit, t],
  );

  const openNewTab = useCallback(() => {
    const target = contextualInsertionTarget(1);
    setWorkspaceEnv(LOCAL_WORKSPACE);
    const id = newTab(localHome ?? undefined, LOCAL_WORKSPACE);
    if (target) appendCreatedTabToViewSpace(target, id);
  }, [
    appendCreatedTabToViewSpace,
    contextualInsertionTarget,
    localHome,
    newTab,
    setWorkspaceEnv,
  ]);

  const openNewPrivateTab = useCallback(() => {
    const target = contextualInsertionTarget(1);
    setWorkspaceEnv(LOCAL_WORKSPACE);
    const id = newPrivateTab(localHome ?? undefined, LOCAL_WORKSPACE);
    if (target) appendCreatedTabToViewSpace(target, id);
  }, [
    appendCreatedTabToViewSpace,
    contextualInsertionTarget,
    localHome,
    newPrivateTab,
    setWorkspaceEnv,
  ]);

  const openNewBlockTab = useCallback(() => {
    const target = contextualInsertionTarget(1);
    setWorkspaceEnv(LOCAL_WORKSPACE);
    const id = newBlockTab(localHome ?? undefined, LOCAL_WORKSPACE);
    if (target) appendCreatedTabToViewSpace(target, id);
  }, [
    appendCreatedTabToViewSpace,
    contextualInsertionTarget,
    localHome,
    newBlockTab,
    setWorkspaceEnv,
  ]);

  const openNewShellTab = useCallback(
    (shellPath: string, name: string) => {
      const target = contextualInsertionTarget(1);
      setWorkspaceEnv(LOCAL_WORKSPACE);
      const id = newShellTab(shellPath, name, localHome ?? undefined);
      if (target) appendCreatedTabToViewSpace(target, id);
    },
    [
      appendCreatedTabToViewSpace,
      contextualInsertionTarget,
      localHome,
      newShellTab,
      setWorkspaceEnv,
    ],
  );

  const openNewWslTab = useCallback(
    (distro: string) => {
      const target = contextualInsertionTarget(1);
      const opened = newWslTab(distro);
      if (target) appendCreatedTabToViewSpace(target, opened.tabId);
    },
    [appendCreatedTabToViewSpace, contextualInsertionTarget, newWslTab],
  );

  const openNewEditor = useCallback(() => {
    const target = contextualInsertionTarget();
    pendingSpaceSlotRef.current = null;
    pendingAdaptiveViewSpaceRef.current = target;
    setNewEditorOpen(true);
  }, [contextualInsertionTarget]);

  const [newSshDialogOpen, setNewSshDialogOpen] = useState(false);
  const [sessionPickerOpen, setSessionPickerOpen] = useState(false);
  const [sessionPickerConn, setSessionPickerConn] =
    useState<SshConnection | null>(null);
  const [sessionPickerProbe, setSessionPickerProbe] =
    useState<RemoteMultiplexerProbe | null>(null);
  const projectPickerRef = useRef<{
    owner: object;
    resolve: (selection: SshMultiplexerSelection | null) => void;
  } | null>(null);
  const cancelProjectPicker = useCallback((owner?: object) => {
    const pending = projectPickerRef.current;
    if (!pending || (owner !== undefined && pending.owner !== owner)) return;
    projectPickerRef.current = null;
    setSessionPickerOpen(false);
    pending.resolve(null);
  }, []);
  const pickProjectMultiplexer = useCallback(
    (owner: object, connection: SshConnection, probe: RemoteMultiplexerProbe) => {
      cancelProjectPicker();
      return new Promise<SshMultiplexerSelection | null>((resolve) => {
        projectPickerRef.current = { owner, resolve };
        setSessionPickerConn(connection);
        setSessionPickerProbe(probe);
        setSessionPickerOpen(true);
      });
    },
    [cancelProjectPicker],
  );
  const [serialDialogOpen, setSerialDialogOpen] = useState(false);
  const [guestConnectOpen, setGuestConnectOpen] = useState(false);
  const [hostShareOpen, setHostShareOpen] = useState(false);
  const [hostShareTarget, setHostShareTarget] =
    useState<HostShareTarget | null>(null);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const prefsHydrated = usePreferencesStore((s) => s.hydrated);
  const hasCompletedOnboarding = usePreferencesStore(
    (s) => s.hasCompletedOnboarding,
  );

  useEffect(() => {
    if (prefsHydrated && !hasCompletedOnboarding) {
      setOnboardingOpen(true);
    }
  }, [prefsHydrated, hasCompletedOnboarding]);

  useEffect(() => {
    const handler = () => setOnboardingOpen(true);
    window.addEventListener("voktty:open-onboarding", handler);
    let unlistenTauri: (() => void) | undefined;
    void listen("voktty://open-onboarding", handler).then((u) => {
      unlistenTauri = u;
    });
    return () => {
      window.removeEventListener("voktty:open-onboarding", handler);
      unlistenTauri?.();
    };
  }, []);

  const startSshConnection = useCallback(
    async (conn: SshConnection, openTab: boolean = true): Promise<void> => {
      const toastId = `ssh-${conn.id}`;
      let tabOpened = false;
      const targetLabel =
        conn.name || `${conn.user ? `${conn.user}@` : ""}${conn.host}`;
      toast.loading(t("ssh.connecting", { name: targetLabel }), {
        id: toastId,
      });
      const envCandidate: Extract<WorkspaceEnv, { kind: "ssh" }> = {
        kind: "ssh",
        connection: conn,
        root: conn.initialDirectory?.trim() || ".",
      };
      try {
        const connected = await activateWorkspaceEnv(envCandidate);
        if (connected?.kind !== "ssh") {
          throw new Error(t("feedback.remoteSessionFailed"));
        }
        if (activeSpaceId && openTab)
          useSpaces.getState().setEnv(activeSpaceId, connected);
        if (openTab) {
          const opened = newSshTab(connected.root, targetLabel, connected);
          tabOpened = true;
          await waitForLeafConnection(opened.leafId);
        }
        useWorkspaceEnvStore.getState().clearConnection(envCandidate);
        toast.success(t("ssh.connected", { name: targetLabel }), {
          id: toastId,
          description: `${conn.user ? `${conn.user}@` : ""}${conn.host}:${conn.port ?? 22}`,
        });
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        useWorkspaceEnvStore
          .getState()
          .failConnection(envCandidate, targetLabel, message);
        // Once a tab exists it reconnects on its own; retrying here would
        // open a second tab, so only a failure before the tab offers Retry.
        toast.error(t("ssh.connectionFailed", { name: targetLabel }), {
          id: toastId,
          description: message,
          action: tabOpened
            ? undefined
            : {
                label: t("common.retry"),
                onClick: () => void startSshConnectionRef.current(conn, openTab),
              },
        });
      }
    },
    [activateWorkspaceEnv, activeSpaceId, newSshTab, t],
  );
  const startSshConnectionRef = useRef(startSshConnection);
  startSshConnectionRef.current = startSshConnection;

  useInstallTerminal({
    local: LOCAL_WORKSPACE,
    localCwd: localLaunchCwd ?? localHome ?? initialLaunchCwd ?? undefined,
    openTerminal: (workspace, cwd) =>
      newAgentGroupTab(cwd, t("settings.computerUse.title"), 1, workspace)
        .leafIds[0],
    connect: (connection) =>
      activateWorkspaceEnv({
        kind: "ssh",
        connection,
        root: connection.initialDirectory?.trim() || ".",
      }),
    whenReady: whenSessionReady,
    write: writeToSession,
    onFailure: () => toast.error(t("settings.computerUse.installFailed")),
  });

  const handleConnectSsh = useCallback(
    async (
      conn: SshConnection,
      forcePickSession: boolean = false,
      openTab: boolean = true,
    ) => {
      const mode = conn.multiplexerMode ?? "auto";
      if (openTab && mode !== "none") {
        let probe: RemoteMultiplexerProbe;
        try {
          probe = await probeSshMultiplexer(conn);
        } catch (err) {
          // Connecting anyway would silently start a new session and hide
          // the ones already on the host, so the choice goes to the user.
          const targetLabel =
            conn.name || `${conn.user ? `${conn.user}@` : ""}${conn.host}`;
          toast.error(t("ssh.sessionProbeFailed", { name: targetLabel }), {
            id: `ssh-${conn.id}`,
            description: err instanceof Error ? err.message : String(err),
            action: {
              label: t("common.retry"),
              onClick: () =>
                void handleConnectSshRef.current(conn, forcePickSession, openTab),
            },
            cancel: {
              label: t("ssh.connectWithoutSessionChoice"),
              onClick: () => void startSshConnection(conn, openTab),
            },
          });
          return;
        }
        if (
          probe.supported &&
          (forcePickSession || shouldPickSshMultiplexer(conn, probe))
        ) {
          cancelProjectPicker();
          setSessionPickerConn(conn);
          setSessionPickerProbe(probe);
          setSessionPickerOpen(true);
          return;
        }
      }
      await startSshConnection(conn, openTab);
    },
    [cancelProjectPicker, startSshConnection, t],
  );
  const handleConnectSshRef = useRef(handleConnectSsh);
  handleConnectSshRef.current = handleConnectSsh;

  const openProjectTerminal = useProjectTerminalRequests({
    source: activeTab,
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    projectCwd: activeHarnessCwd,
    newTab,
    getTab,
    closeTab,
    pick: pickProjectMultiplexer,
    setActiveSpaceForNewTabs,
    cancelPicker: cancelProjectPicker,
    onError: () => toast.error(t("feedback.remoteSessionFailed")),
  });

  useEffect(() => {
    const handler = (e: Event) => {
      const customEvent = e as CustomEvent<{
        connection: SshConnection;
        forcePickSession?: boolean;
        openTab?: boolean;
      }>;
      if (customEvent.detail?.connection) {
        void handleConnectSsh(
          customEvent.detail.connection,
          customEvent.detail.forcePickSession,
          customEvent.detail.openTab ?? true,
        );
      }
    };
    window.addEventListener("voktty:connect-ssh", handler);
    return () => {
      window.removeEventListener("voktty:connect-ssh", handler);
    };
  }, [handleConnectSsh]);


  const handleConnectDocker = useCallback(
    async (conn: DockerWorkspaceConnection) => {
      const toastId = `docker-${conn.containerId}`;
      const targetLabel = conn.containerName || conn.containerId.slice(0, 12);
      toast.loading(t("docker.connecting", { name: targetLabel }), {
        id: toastId,
      });
      try {
        const opened = newDockerTab(conn);
        await waitForLeafConnection(opened.leafId);
        toast.success(t("docker.connected", { name: targetLabel }), {
          id: toastId,
          description: conn.image,
        });
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        toast.error(t("docker.connectionFailed", { name: targetLabel }), {
          id: toastId,
          description: message,
        });
      }
    },
    [newDockerTab, t],
  );

  const handleConnectSerial = useCallback(
    async (config: SerialConnectionConfig) => {
      const toastId = `serial-${config.portName}`;
      toast.loading(t("serial.connecting", { port: config.portName }), {
        id: toastId,
      });
      try {
        const opened = newSerialTab(config);
        await waitForLeafConnection(opened.leafId);
        toast.success(t("serial.connected", { port: config.portName }), {
          id: toastId,
          description: `${config.baudRate} baud · ${config.dataBits ?? 8}${config.parity ? config.parity[0].toUpperCase() : "N"}${config.stopBits ?? 1}`,
        });
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        toast.error(
          t("feedback.serialConnectionFailed", { port: config.portName }),
          { id: toastId, description: message },
        );
      }
    },
    [newSerialTab, t],
  );

  const handleConnectGuest = useCallback(
    (credentials: GuestTerminalCredentials) => {
      newGuestTerminalTab(credentials, t("collab.guest.tabTitle"));
    },
    [newGuestTerminalTab, t],
  );

  const handleWorkspaceChange = useCallback(
    async (env: WorkspaceEnv) => {
      if (env.kind === "wsl") {
        const toastId = `wsl-${env.distro}`;
        const targetLabel = `WSL: ${env.distro}`;
        toast.loading(
          t("terminal.connection.connecting", { name: targetLabel }),
          { id: toastId },
        );
        useWorkspaceEnvStore.getState().beginConnection(env, targetLabel);
        try {
          if (activeSpaceId) {
            useSpaces.getState().setEnv(activeSpaceId, env);
          }
          setWorkspaceEnv(env);
          const wslHome = await getWslHome(env.distro).catch(() => undefined);
          const opened = newWslTab(env.distro, wslHome);
          const target = contextualInsertionTarget(1);
          if (target) appendCreatedTabToViewSpace(target, opened.tabId);
          await waitForLeafConnection(opened.leafId);
          useWorkspaceEnvStore.getState().clearConnection(env);
          toast.success(
            t("terminal.connection.connected", { name: targetLabel }),
            {
              id: toastId,
              description: env.distro,
            },
          );
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          useWorkspaceEnvStore
            .getState()
            .failConnection(env, targetLabel, message);
          toast.error(
            t("terminal.connection.connectionFailed", { name: targetLabel }),
            {
              id: toastId,
              description: message,
            },
          );
        }
        return;
      }

      if (env.kind === "ssh") {
        await handleConnectSsh(env.connection);
        return;
      }

      if (env.kind === "docker") {
        await handleConnectDocker(env.connection);
        return;
      }

      // Local workspace
      if (activeSpaceId) {
        useSpaces.getState().setEnv(activeSpaceId, LOCAL_WORKSPACE);
      }
      setWorkspaceEnv(LOCAL_WORKSPACE);
      const target = contextualInsertionTarget(1);
      const tabId = openNewTab();
      if (target && tabId !== undefined) {
        appendCreatedTabToViewSpace(target, tabId);
      }
    },
    [
      activeSpaceId,
      appendCreatedTabToViewSpace,
      contextualInsertionTarget,
      handleConnectDocker,
      handleConnectSsh,
      newWslTab,
      openNewTab,
      setWorkspaceEnv,
      t,
    ],
  );

  const getSelectedTab = useCallback(() => getTab(activeIdRef.current), [getTab]);
  useEffect(() => {
    let active = true;
    const subscription = listen<number>("voktty:ssh-channel-lost", ({ payload }) => {
      if (active) remoteSessions.channelLost(payload);
    });
    return () => {
      active = false;
      void subscription.then((stop) => stop()).catch(() => {});
    };
  }, []);

  useSshDisconnection({
    tabsRef,
    getTab,
    getSelectedTab,
    updateTab,
    setProjectFallback: setHarnessCwd,
    localHome,
    localRoot: localLaunchCwd ?? localHome ?? initialLaunchCwd ?? null,
  });

  const handleShareTerminal = useCallback(
    (tabId: number) => {
      const tab = tabsRef.current.find((candidate) => candidate.id === tabId);
      if (tab?.kind !== "terminal" || tab.collaboration) return;
      const ptyId = ptyIdForLeaf(tab.activeLeafId);
      const stats = getLeafTerminalStats(tab.activeLeafId);
      if (ptyId === null || !stats) {
        toast.error(t("collab.host.terminalNotReady"));
        return;
      }
      setHostShareTarget({
        leafId: tab.activeLeafId,
        ptyId,
        cols: stats.cols,
        rows: stats.rows,
        title: tab.customTitle || tab.title,
        workspaceRoot:
          (tab.workspaceEnv?.kind ?? "local") === "local"
            ? (explorerRoot ?? tab.cwd ?? null)
            : null,
      });
      setHostShareOpen(true);
    },
    [explorerRoot, t],
  );

  const launchAgentGroup = useCallback(
    (request: AgentLaunchRequest) => {
      const command = validateAgentLaunchCommand(request.command);
      if (!command.ok) return;
      const launcher = findAgentLauncher(request.agent);
      const title =
        request.instances === 1
          ? launcher.label
          : `${launcher.label} × ${request.instances}`;
      const { leafIds: agentLeafIds } = newAgentGroupTab(
        localLaunchCwd ?? localHome ?? initialLaunchCwd ?? undefined,
        title,
        request.instances,
        LOCAL_WORKSPACE,
      );
      const hooksReady = launcher.supportsHooks
        ? invoke("agent_enable_hooks", {
            agent: request.agent,
          }).catch((error) => {
            console.warn(
              `[voktty] could not enable ${request.agent} notifications:`,
              error,
            );
          })
        : Promise.resolve();

      for (const leafId of agentLeafIds) {
        void (async () => {
          await Promise.all([whenSessionReady(leafId), hooksReady]);
          if (!writeToSession(leafId, `${command.command}\r`)) {
            console.error(
              `[voktty] agent terminal ${leafId} closed before launch`,
            );
          }
        })();
      }
    },
    [initialLaunchCwd, localHome, localLaunchCwd, newAgentGroupTab],
  );

  const sendCd = useCallback(
    (path: string) => {
      if (activeLeafId === null) return;
      const term = terminalRefs.current.get(activeLeafId);
      if (!term) return;
      term.write(`cd ${quoteShellArg(path)}\r`);
      term.focus();
    },
    [activeLeafId],
  );

  const openLocalDirectoryTerminal = useCallback(
    (path: string) => {
      newTab(path, LOCAL_WORKSPACE);
    },
    [newTab],
  );

  const createDirectoryTerminal = useCallback(
    (path: string, workspace: WorkspaceEnv, spaceId: string) => {
      setActiveSpaceForNewTabs(spaceId);
      newTab(path, workspace);
    },
    [newTab, setActiveSpaceForNewTabs],
  );
  const reportDirectoryTerminalError = useCallback(
    () => toast.error(t("feedback.somethingWentWrong")),
    [t],
  );
  const revealExplorerDirectoryInTerminal = useDirectoryTerminalOpening({
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    selectedKey: activeTabKey,
    root: effectiveExplorerRoot,
    workspace: activeExplorerWorkspaceEnv,
    create: createDirectoryTerminal,
    openProject: openProjectTerminal,
    onError: reportDirectoryTerminalError,
  });

  const handleOpenFile = useCallback(
    (path: string, pin?: boolean, options?: OpenFileTabOptions) => {
      return isMarkdownPath(path)
        ? newMarkdownTab(path, options)
        : openFileTab(path, pin ?? true, options);
    },
    [openFileTab, newMarkdownTab],
  );

  const openLaunchFile = useCallback(
    (path: string) => {
      const key = launchPathKey(path);
      const existing = tabsRef.current.find(
        (tab) =>
          (tab.kind === "editor" || tab.kind === "markdown") &&
          launchPathKey(tab.path) === key,
      );
      if (existing) {
        if (existing.kind === "editor" && existing.preview) pinTab(existing.id);
        if (useSpaces.getState().activeId !== existing.spaceId) {
          useSpaces.getState().setActive(existing.spaceId);
        }
        useSpaces.getState().focusVisualMember(existing.tabKey);
        setActiveId(existing.id);
        return existing.id;
      }
      const id = handleOpenFile(path, true);
      const created = tabsRef.current.find((tab) => tab.id === id);
      if (created) useSpaces.getState().ensureStandaloneTab(created.tabKey);
      return id;
    },
    [handleOpenFile, pinTab, setActiveId],
  );

  const openLaunchFiles = useCallback(
    (paths: readonly string[]) => {
      for (const path of normalizeLaunchPaths(paths)) openLaunchFile(path);
    },
    [openLaunchFile],
  );

  const applyLaunchRequest = useCallback(
    (request: LaunchRequest) => {
      switch (request.intent) {
        case "restoreLastSession":
          return;
        case "openFilesOnly":
        case "openFilesInCurrentSession":
          openLaunchFiles(request.paths);
          return;
        case "openDirectoryOnly":
          if (
            shouldSkipBootDirectoryLaunchRequest(
              request,
              wasDirectoryRequestAppliedAtBoot,
            )
          )
            return;
          newTab(normalizeLaunchPaths(request.paths)[0], LOCAL_WORKSPACE);
          return;
        case "openDirectoryInCurrentSession":
          newTab(normalizeLaunchPaths(request.paths)[0], LOCAL_WORKSPACE);
          return;
        case "newStandaloneTab":
          newTab(undefined, LOCAL_WORKSPACE);
          return;
      }
    },
    [newTab, openLaunchFiles, wasDirectoryRequestAppliedAtBoot],
  );

  const openRequestedFile = useCallback(
    (request: PathOpeningRequest) => {
      handleOpenFile(request.path, true, {
        workspaceEnv: request.workspace,
        spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
      });
    },
    [handleOpenFile, activeSpaceId],
  );
  const openRequestedDirectory = useCallback(
    (request: PathOpeningRequest, current: () => boolean) => {
      const spaceId = activeSpaceId ?? DEFAULT_SPACE_ID;
      const selection = useSpaces.getState().activeId;
      if (!useSpaces.getState().setContext(
        spaceId, request.path, request.workspace, current,
      )) return;
      if (
        useSpaces.getState().activeId !== selection ||
        tabsRef.current.some((tab) => tab.spaceId === spaceId)
      ) return;
      if (request.path.startsWith("remote://")) newHarnessTab(spaceId, request.path);
      else {
        setActiveSpaceForNewTabs(spaceId);
        newTab(request.path, request.workspace);
      }
    },
    [activeSpaceId, newHarnessTab, newTab, setActiveSpaceForNewTabs],
  );
  usePathOpening({
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    sourceKey: nativeFolderSource(activeTab, activeSpace),
    openFile: openRequestedFile,
    openDirectory: openRequestedDirectory,
    onError: reportDirectoryTerminalError,
  });
  const handleDroppedPath = useCallback(
    (path: string) => requestPathOpening(path, LOCAL_WORKSPACE, "unknown"),
    [],
  );

  useGitHistoryRequests({
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    sourceKey: JSON.stringify([
      nativeFolderSource(activeTab, activeSpace),
      activeHarnessFolder,
      activeTabWorkspaceEnv,
    ]),
    open: openCommitHistoryTab,
  });

  const pickAndOpenFile = useCallback(async () => {
    const target = contextualInsertionTarget();
    try {
      const activeEditorWorkspace =
        activeTab?.kind === "editor"
          ? workspaceForDocumentPath(
              activeTab.workspaceEnv ?? activeSpace?.env,
              activeTab.path,
            )
          : null;
      const activeTerminalWorkspace =
        activeTab?.kind === "terminal"
          ? (activeTab.workspaceEnv ?? activeSpace?.env ?? LOCAL_WORKSPACE)
          : null;
      const defaultDir =
        activeTab?.kind === "terminal" &&
        activeTab.cwd &&
        activeTerminalWorkspace?.kind === "local"
          ? activeTab.cwd
          : activeTab?.kind === "editor" &&
              activeTab.path &&
              activeEditorWorkspace?.kind === "local"
            ? activeTab.path.replace(/[\\/][^\\/]+$/, "")
            : activeSpace?.env.kind === "local" && activeSpace.root
              ? activeSpace.root
              : localLaunchCwd || localHome || undefined;

      const picked = await invoke<string | null>("fs_pick_file", {
        defaultPath: defaultDir,
      });
      if (picked) {
        const id = handleOpenFile(picked, true, {
          workspaceEnv: LOCAL_WORKSPACE,
        });
        if (target) appendCreatedTabToViewSpace(target, id);
      }
    } catch (e) {
      console.error("Failed to pick file:", e);
    }
  }, [
    activeTab,
    activeSpace?.env,
    activeSpace?.root,
    appendCreatedTabToViewSpace,
    contextualInsertionTarget,
    localLaunchCwd,
    localHome,
    handleOpenFile,
  ]);

  const pickAndOpenFolder = useNativeFolderOpening({
    source: activeTab,
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    localLaunchCwd,
    localHome,
  });

  const activateHarnessTab = useCallback((id: number) => {
    const tab = getTab(id);
    if (!tab) return;
    const state = useSpaces.getState();
    state.setActive(tab.spaceId);
    state.focusVisualMember(tab.tabKey);
    setActiveId(id);
  }, [getTab, setActiveId]);
  const reportHarnessOpeningError = useCallback((error: unknown) => {
    toast.error(error instanceof Error ? error.message : String(error));
  }, []);
  const reportMissingHarnessProject = useCallback(() => {
    toast.error(t("commandPalette.commands.worktreeNeedsProject"));
  }, [t]);
  const createLocalHarnessWorktree = useCallback((root: string, name: string) =>
    native.gitWorktreeAdd(root, name, LOCAL_WORKSPACE), []);
  const { openNewHarness, openNewHarnessInWorktree } = useHarnessProjectOpening({
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    selectedTabKey: activeTab?.tabKey,
    localRoot: ((!activeSpace?.env || activeSpace.env.kind === "local") && activeSpace?.root) ||
      localLaunchCwd || localHome || initialLaunchCwd || undefined,
    tabsRef,
    getTab,
    newHarnessTab,
    activateTab: activateHarnessTab,
    createWorktree: createLocalHarnessWorktree,
    onError: reportHarnessOpeningError,
    onMissingProject: reportMissingHarnessProject,
  });
  useResidentHarness({
    ready: booted && spacesHydrated,
    spaceId: activeSpaceId,
    tabsRef,
    localRoot:
      ((!activeSpace?.env || activeSpace.env.kind === "local") &&
        activeSpace?.root) ||
      localLaunchCwd ||
      localHome ||
      initialLaunchCwd ||
      undefined,
    newHarnessTab,
  });

  const teamOpeningOwner = useMemo(() => ({}), [activeSpaceId, activeSpace?.root, activeSpace?.env]);
  const teamOpeningOwnerRef = useRef<object | null>(null);
  const teamOpeningPendingRef = useRef(false);
  useLayoutEffect(() => {
    teamOpeningOwnerRef.current = teamOpeningOwner;
    return () => { teamOpeningOwnerRef.current = null; };
  }, [teamOpeningOwner]);
  const handleOpenTeamBoard = useCallback(
    (customPath?: string) => {
      if (teamOpeningPendingRef.current || teamOpeningOwnerRef.current !== teamOpeningOwner) return;
      // The board belongs to the project on screen: the Harness folder or
      // the explorer root, local or on the tab's SSH host. Never the folder
      // Voktty was launched from.
      const onScreen = customPath ?? (effectiveExplorerRoot || activeSpace?.root || undefined);
      const env = activeTabWorkspaceEnv;
      teamOpeningPendingRef.current = true;
      void (async () => {
        let project = onScreen;
        if (!project && env.kind === "local") {
          project =
            (await invoke<string | null>("fs_pick_folder", {
              defaultPath: localLaunchCwd || localHome || undefined,
            })) ?? undefined;
          if (!project) return;
        }
        const { teamBoardProject } = await import("@/modules/teams/lib/teamProject");
        if (teamOpeningOwnerRef.current !== teamOpeningOwner) return;
        const p = teamBoardProject(
          { root: activeSpace?.root ?? null, env },
          project,
          null,
        );
        newTeamTab(p, activeSpaceId ?? undefined);
      })()
        .catch((error) => {
          if (teamOpeningOwnerRef.current === teamOpeningOwner) reportHarnessOpeningError(error);
        })
        .finally(() => {
          teamOpeningPendingRef.current = false;
        });
    },
    [
      activeTabWorkspaceEnv,
      effectiveExplorerRoot,
      activeSpace?.root,
      localLaunchCwd,
      localHome,
      activeSpaceId,
      newTeamTab,
      reportHarnessOpeningError,
      teamOpeningOwner,
    ],
  );

  const pickAndOpenProjectInHarness = useCallback(async () => {
    const isLocalSpace = !activeSpace?.env || activeSpace.env.kind === "local";
    if (isLocalSpace && activeSpace?.root) {
      newHarnessTab(undefined, activeSpace.root);
      return;
    }
    try {
      const defaultDir =
        localLaunchCwd || localHome || initialLaunchCwd || undefined;
      const picked = await invoke<string | null>("fs_pick_folder", {
        defaultPath: defaultDir,
      });
      if (picked) {
        newHarnessTab(undefined, picked);
      } else {
        openNewHarness();
      }
    } catch {
      openNewHarness();
    }
  }, [
    activeSpace?.env,
    activeSpace?.root,
    initialLaunchCwd,
    localHome,
    localLaunchCwd,
    newHarnessTab,
    openNewHarness,
  ]);

  useLaunchRequests({
    ready: booted && spacesHydrated,
    onRequest: applyLaunchRequest,
  });

  useTrayCommands(openNewTab, newPreviewTab);

  const handlePathRenamed = useCallback(
    (from: string, to: string) => {
      for (const t of tabs) {
        if (t.kind !== "editor") continue;
        if (t.path === from) {
          const i = to.lastIndexOf("/");
          updateTab(t.id, { path: to, title: i === -1 ? to : to.slice(i + 1) });
        } else if (t.path.startsWith(`${from}/`)) {
          const suffix = t.path.slice(from.length);
          const newPath = `${to}${suffix}`;
          const i = newPath.lastIndexOf("/");
          updateTab(t.id, {
            path: newPath,
            title: i === -1 ? newPath : newPath.slice(i + 1),
          });
        }
      }
    },
    [tabs, updateTab],
  );

  const activeTerminalLeafCwd =
    activeTab?.kind === "terminal"
      ? (findLeafCwd(activeTab.paneTree, activeTab.activeLeafId) ??
        activeTab.cwd ??
        null)
      : null;

  const activeFilePath = (() => {
    if (activeTab?.kind === "editor") return activeTab.path;
    if (activeTab?.kind === "git-diff") {
      if (/^([A-Za-z]:|\/|\\)/.test(activeTab.path)) return activeTab.path;
      const root = activeTab.repoRoot.replace(/[\\/]+$/, "");
      const rel = activeTab.path.replace(/^[\\/]+/, "");
      return `${root}/${rel}`;
    }
    if (activeTab?.kind === "git-commit-file") {
      const root = activeTab.repoRoot.replace(/[\\/]+$/, "");
      const rel = activeTab.path.replace(/^[\\/]+/, "");
      return `${root}/${rel}`;
    }
    return null;
  })();
  const explorerActiveFilePath =
    activeTab?.kind === "editor" || activeTab?.kind === "markdown"
      ? activeTab.path
      : null;
  const isRepositoryContextCurrent = useCallback(
    (spaceId: string, workspaceKey: string) => {
      const currentSpaceId = useSpaces.getState().activeId ?? DEFAULT_SPACE_ID;
      const currentWorkspaceKey = workspaceScopeKey(
        useWorkspaceEnvStore.getState().env,
      );
      return spaceId === currentSpaceId && workspaceKey === currentWorkspaceKey;
    },
    [],
  );
  const openSourceControl = useCallback(() => {
    openSidebarView("source-control");
  }, [openSidebarView]);
  const toggleHiddenFiles = useCallback(() => {
    openSidebarView("explorer");
    void setShowHidden(!usePreferencesStore.getState().showHidden);
  }, [openSidebarView]);
  const openExplorerForReveal = useCallback(
    () => openSidebarView("explorer"),
    [openSidebarView],
  );
  const handleRevealInExplorer = useTabExplorerReveal({
    tabs,
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    selectedTabKey: activeTab?.tabKey ?? null,
    root: effectiveExplorerRoot,
    workspace: activeExplorerWorkspaceEnv,
    ready: sidebarView === "explorer" && !sidebarCollapsed,
    explorerRef,
    openExplorer: openExplorerForReveal,
  });
  const revealActiveFileInExplorer = useCallback(() => {
    if (activeTab?.kind === "editor" || activeTab?.kind === "markdown") {
      handleRevealInExplorer(activeTab);
    }
  }, [activeTab, handleRevealInExplorer]);
  const {
    repositoryTarget: sourceControlRepositoryTarget,
    openInSourceControl: handleOpenRepositoryInSourceControl,
    openGitHistory: handleOpenGitHistoryForPath,
    followActiveContext: handleFollowRepositoryContext,
  } = useRepositoryTargeting({
    spaceId: sourceControlSpaceId,
    workspaceKey: workspaceScopeKey(workspaceEnv),
    isContextCurrent: isRepositoryContextCurrent,
    openSourceControl,
    openCommitHistoryTab,
  });
  useHarnessSourceControlOpening({
    sourceKey: activeTab?.kind === "harness"
      ? JSON.stringify([activeTab.tabKey, activeHarnessFolder])
      : null,
    open: handleOpenRepositoryInSourceControl,
  });
  const explorerGitDecorations = usePreferencesStore(
    (s) => s.explorerGitDecorations,
  );
  const { sourceControl, toggleSourceControl, openGitGraphFromContext } =
    useSourceControlContext({
      activeTab,
      tabs,
      activeTerminalLeafCwd,
      explorerRoot: effectiveExplorerRoot,
      launchCwd,
      launchCwdResolved,
      home,
      sidebarView,
      explorerGitDecorations,
      repositoryTarget: sourceControlRepositoryTarget,
      cycleSidebarView,
      openCommitHistoryTab,
    });
  const [gitCloneModalOpen, setGitCloneModalOpen] = useState(false);
  const revealRepositoryDirectoryInTerminal = useDirectoryTerminalOpening({
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    selectedKey: activeTabKey,
    root: sourceControl.repo?.repoRoot ?? sourceControl.contextPath,
    workspace: sourceControl.workspaceEnv ?? workspaceEnv,
    create: createDirectoryTerminal,
    openProject: openProjectTerminal,
    onError: reportDirectoryTerminalError,
  });
  const [broadcastToAgentsOpen, setBroadcastToAgentsOpen] = useState(false);
  // One entry for teams: the board and the communications log share the
  // team tab. A waiting agent opens the team of the project it works in.
  const openTeamFor = useCallback(
    (view: TeamView, origin?: AttentionOrigin | null, item?: AttentionItem | null) => {
      useAgentAttention.getState().requestView(view);
      const cwd = item?.cwd?.replace(/[\\/]+$/, "");
      if (origin && cwd) {
        handleOpenTeamBoard(
          origin.env.kind === "ssh"
            ? `remote://voktty-ssh-${encodeURIComponent(origin.env.connection.id)}${cwd}`
            : cwd,
        );
        return;
      }
      handleOpenTeamBoard();
    },
    [handleOpenTeamBoard],
  );

  const previewRoot = effectiveExplorerRoot || activeSpace?.root || localLaunchCwd || localHome || null;
  const openPreviewTab = usePreviewOpening({
    tabs,
    selectedId: effectiveActiveId,
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    root: previewRoot,
    workspace: activeExplorerWorkspaceEnv,
    limit: spaceViewLimit,
    getTab,
    destination: (source) => resolveSpaceJoinTarget(source).targetViewSpace ?? null,
    hasRoom: hasRoomToSplit,
    start: (root) => useWebServerStore.getState().startServer(root),
    open: newPreviewTab,
    join: joinTabIntoSpaceNextTo,
    activate: (id) => {
      const tab = getTab(id);
      if (!tab) return;
      useSpaces.getState().setActive(tab.spaceId);
      setActiveId(id);
    },
    onFull: () => {
      playErrorTone();
      toast.error(t("spaces.maxSlots"));
    },
    onUnavailable: () => toast.info(t("editor.status.previewNotSupported")),
    onError: () => toast.error(t("feedback.somethingWentWrong")),
  });

  const previewSource = tabs.find((tab) => tab.id === effectiveActiveId);
  const previewCommand = usePreviewOpeningCommand({
    source: previewSource,
    space: spaces.find((space) => space.id === (previewSource?.spaceId ?? activeSpaceId)),
    root: previewRoot,
    workspace: activeExplorerWorkspaceEnv,
    hasRoom: !previewSource || hasRoomToSplit(previewSource, spaceViewLimit),
    open: openPreviewTab,
  });
  const previewDisabledReason = previewCommand.disabledReason ? t(previewCommand.disabledReason) : undefined;

  const navigateFileInPreview = usePreviewFileNavigation({
    tabs,
    selectedId: effectiveActiveId,
    root: effectiveExplorerRoot || activeSpace?.root || null,
    workspace: activeExplorerWorkspaceEnv,
    getTab,
    servers: () => Object.values(useWebServerStore.getState().servers),
    start: (root) => useWebServerStore.getState().startServer(root),
    update: (tab, url, current) => updateTab(tab.id, { url }, (live) =>
      current() && live.tabKey === tab.tabKey && live.kind === "preview" &&
      live.url === tab.url && live.spaceId === tab.spaceId),
    reload: (id) => previewRefs.current.get(id)?.reload(),
    onUnavailable: () => toast.info(t("editor.status.previewNotSupported")),
    onError: () => toast.error(t("feedback.somethingWentWrong")),
  });

  const openCapturedPreview = useCallback(
    (capture: DevServerCapture, target: CaptureTarget) => {
      const linked = tabsRef.current.find(
        (tab): tab is PreviewTab =>
          tab.kind === "preview" && tab.devServerScope === capture.scope,
      );
      if (linked) {
        if (
          linked.url !== target.url ||
          Boolean(linked.inspectViaProxy) !== target.inspectViaProxy
        ) {
          updateTab(linked.id, {
            url: target.url,
            inspectViaProxy: target.inspectViaProxy,
          });
        }
        setActiveId(linked.id);
        return linked.id;
      }
      const id = newPreviewTab(target.url, {
        devServerScope: capture.scope,
        inspectViaProxy: target.inspectViaProxy,
      });
      const activeTab = tabsRef.current.find((t) => t.id === effectiveActiveId);
      if (activeTab) {
        const newTab = tabsRef.current.find((t) => t.id === id);
        if (newTab) {
          joinTabIntoSpaceNextTo(activeTab, newTab, spaceViewLimit);
        }
      }
      return id;
    },
    [effectiveActiveId, newPreviewTab, setActiveId, spaceViewLimit, updateTab],
  );

  const captureDeps = useMemo(
    () => ({
      leafEnv: getLeafWorkspaceEnv,
      tunnel: ensurePreviewTunnel,
      launched: wasLaunchedByPreview,
    }),
    [],
  );

  // A capture from a remote terminal needs an SSH tunnel first; a local one
  // opens immediately, as before.
  const openDevServerPreview = useCallback(
    (capture: DevServerCapture) => {
      if (!isRemoteCapture(capture.leafId, getLeafWorkspaceEnv)) {
        return openCapturedPreview(capture, {
          url: capture.url,
          inspectViaProxy: false,
        });
      }
      void resolveCaptureTarget(capture, captureDeps)
        .then((target) => openCapturedPreview(capture, target))
        .catch(() => toast.error(t("preview.tunnelFailed")));
      return undefined;
    },
    [captureDeps, openCapturedPreview, t],
  );

  useEffect(() => {
    return useDevServerCaptureStore.subscribe((state, previous) => {
      for (const captures of Object.values(state.capturesByLeaf)) {
        for (const capture of captures) {
          const wasPresent = previous.capturesByLeaf[capture.leafId]?.some(
            (candidate) => candidate.id === capture.id,
          );
          if (wasPresent) continue;
          const linked = tabsRef.current.find(
            (tab): tab is PreviewTab =>
              tab.kind === "preview" && tab.devServerScope === capture.scope,
          );
          if (!linked) continue;
          void resolveCaptureTarget(capture, captureDeps)
            .then((target) => {
              if (linked.url !== target.url) {
                updateTab(linked.id, {
                  url: target.url,
                  inspectViaProxy: target.inspectViaProxy,
                });
              }
            })
            .catch(() => undefined);
        }
      }
    });
  }, [captureDeps, updateTab]);

  useEffect(() => {
    const handleJumpToComponent = (e: Event) => {
      const customEvent = e as CustomEvent<{
        path: string;
        line?: number;
        column?: number;
        workspaceEnv?: WorkspaceEnv;
      }>;
      const detail = customEvent.detail;
      if (!detail?.path) return;
      const tabId = openFileTab(detail.path, true, {
        activate: true,
        ...(detail.workspaceEnv ? { workspaceEnv: detail.workspaceEnv } : {}),
      });
      if (typeof detail.line === "number" && detail.line > 0) {
        setTimeout(() => {
          const handle = editorRefs.current.get(tabId);
          if (handle) {
            handle.gotoLocation(detail.line!, detail.column ?? 1, undefined, {
              focus: true,
            });
          }
        }, 80);
      }
    };
    window.addEventListener("voktty:jump-to-component", handleJumpToComponent);
    return () => {
      window.removeEventListener(
        "voktty:jump-to-component",
        handleJumpToComponent,
      );
    };
  }, [openFileTab]);

  useEffect(() => {
    const handleOpenPreview = (e: Event) => {
      const customEvent = e as CustomEvent<{
        target?: string;
        sourceId?: number;
      }>;
      const target = customEvent.detail?.target ?? "";
      const source = customEvent.detail?.sourceId
        ? tabs.find((t) => t.id === customEvent.detail.sourceId)
        : tabs.find((t) => t.id === effectiveActiveId);
      void openPreviewTab(target, { source });
    };
    window.addEventListener("voktty:open-preview", handleOpenPreview);
    return () => {
      window.removeEventListener("voktty:open-preview", handleOpenPreview);
    };
  }, [effectiveActiveId, openPreviewTab, tabs]);

  const openNewBrowser = useCallback(() => {
    return newPreviewTab("about:blank");
  }, [newPreviewTab]);

  const openPreviewSplit = useCallback((sourceId?: number) => {
    const source = tabs.find((tab) => tab.id === (sourceId ?? effectiveActiveId));
    if (!source) return;
    return openPreviewTab("", { source });
  }, [tabs, effectiveActiveId, openPreviewTab]);

  const openGitGraphSplit = useTabGitSplit({
    tabs,
    selectedId: effectiveActiveId,
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    limit: spaceViewLimit,
    getTab,
    destination: (source) => resolveSpaceJoinTarget(source).targetViewSpace ?? null,
    hasRoom: hasRoomToSplit,
    resolve: native.gitResolveRepo,
    open: openCommitHistoryTab,
    join: joinTabIntoSpaceNextTo,
    activate: (id) => {
      const tab = getTab(id);
      if (!tab) return;
      useSpaces.getState().setActive(tab.spaceId);
      setActiveId(id);
    },
    onFull: () => {
      playErrorTone();
      toast.error(t("spaces.maxSlots"));
    },
    onMissing: () => toast.info(t("feedback.noGitRepository")),
    onError: (error) => toast.error(t("feedback.resolveGitRepositoryFailed"), {
      description: error instanceof Error ? error.message : String(error),
    }),
  });

  const editorSplit = useEditorSplitCreation({
    tabs,
    selectedId: effectiveActiveId,
    spaceId: activeSpaceId ?? DEFAULT_SPACE_ID,
    limit: spaceViewLimit,
    getTab,
    destination: (source) => resolveSpaceJoinTarget(source).targetViewSpace ?? null,
    hasRoom: hasRoomToSplit,
    open: openFileTab,
    join: joinTabIntoSpaceNextTo,
    activate: (id) => {
      const tab = getTab(id);
      if (!tab) return;
      useSpaces.getState().setActive(tab.spaceId);
      setActiveId(id);
    },
    onFull: () => {
      playErrorTone();
      toast.error(t("spaces.maxSlots"));
    },
  });
  const openEditorSplit = useCallback((sourceId?: number) => {
    if (editorSplit.openEditorSplit(sourceId)) setNewEditorOpen(false);
  }, [editorSplit.openEditorSplit]);
  useLayoutEffect(() => {
    if (newEditorOpen && editorSplit.request) editorSplit.close(editorSplit.request);
  }, [newEditorOpen, editorSplit.request, editorSplit.close]);

  const handleDuplicateTab = useCallback(
    async (id: number) => {
      const original = getTab(id);
      if (original?.kind !== "terminal" || original.collaboration) return;
      const leaf = original.activeLeafId;
      const liveEnv = getLeafWorkspaceEnv(leaf);
      const spaceEnv = useSpaces.getState().spaces.find(
        (space) => space.id === original.spaceId,
      )?.env;
      const env = liveEnv ?? original.workspaceEnv ?? spaceEnv ?? LOCAL_WORKSPACE;
      const cwd = env.kind === "ssh" ? await getLiveLeafCwd(leaf) : undefined;
      const source = getTab(id);
      if (
        source?.kind !== "terminal" ||
        source.activeLeafId !== leaf ||
        source.spaceId !== original.spaceId ||
        source.workspaceEnv !== original.workspaceEnv ||
        getLeafWorkspaceEnv(leaf) !== liveEnv
      ) return;

      if (!hasRoomToSplit(source, spaceViewLimit)) {
        playErrorTone();
        toast.error(t("spaces.maxSlots"));
        return;
      }

      setWorkspaceEnv(env);
      const newTabId = duplicateTab(id, env, cwd ?? undefined);
      if (newTabId === null) return;

      const newTab = getTab(newTabId);
      if (newTab) {
        joinTabIntoSpaceNextTo(source, newTab, spaceViewLimit);
        setActiveId(newTabId);
      }
    },
    [duplicateTab, getTab, setActiveId, setWorkspaceEnv, spaceViewLimit, t],
  );

  const handleReconnectTab = useCallback((tab: Tab) => {
    if (tab.kind === "terminal") {
      const ids = leafIds(tab.paneTree);
      for (const leafId of ids) {
        void respawnSession(leafId);
      }
    }
  }, []);

  const handleToggleTabBlocks = useCallback(
    (tabId: number) => {
      const tab = getTab(tabId);
      if (!tab || tab.kind !== "terminal") return;
      const nextBlocks = !tab.blocks;
      toggleTabBlocks(tabId);
      setActiveId(tabId);
      const ids = leafIds(tab.paneTree);
      for (const lid of ids) {
        setLeafBlocks(lid, nextBlocks);
        if (nextBlocks) {
          requestAnimationFrame(() => focusLeafInput(lid));
        }
      }
    },
    [getTab, toggleTabBlocks, setActiveId],
  );

  const splitActivePaneInActiveTab = useCallback(
    (_dir: "row" | "col", tabId?: number) => {
      const activeTab = getTab(tabId ?? effectiveActiveId);
      if (!activeTab) return;
      if (activeTab.kind === "terminal") {
        handleDuplicateTab(activeTab.id);
      } else if (activeTab.kind === "editor" && activeTab.path) {
        openEditorSplit(activeTab.id);
      }
    },
    [
      effectiveActiveId,
      getTab,
      handleDuplicateTab,
      openEditorSplit,
    ],
  );

  const handleOpenCommitDiffWithSplit = useCallback(
    (input: Parameters<typeof openCommitDiffTab>[0] & { split?: boolean }) => {
      const activeTab = getTab(effectiveActiveId);
      const newTabId = openCommitDiffTab(input);
      if (input.split && activeTab && newTabId) {
        setTimeout(() => {
          const newTab = getTab(newTabId);
          if (newTab && newTab.id !== activeTab.id) {
            joinTabIntoSpaceNextTo(activeTab, newTab, spaceViewLimit);
          }
        }, 0);
      }
      return newTabId;
    },
    [effectiveActiveId, getTab, openCommitDiffTab, spaceViewLimit],
  );

  const handleOpenCommitFileWithSplit = useCallback(
    (
      input: Parameters<typeof openCommitFileDiffTab>[0] & { split?: boolean },
    ) => {
      const activeTab = getTab(effectiveActiveId);
      const newTabId = openCommitFileDiffTab(input);
      if (input.split && activeTab && newTabId) {
        setTimeout(() => {
          const newTab = getTab(newTabId);
          if (newTab && newTab.id !== activeTab.id) {
            joinTabIntoSpaceNextTo(activeTab, newTab, spaceViewLimit);
          }
        }, 0);
      }
      return newTabId;
    },
    [effectiveActiveId, getTab, openCommitFileDiffTab, spaceViewLimit],
  );

  const livePaneBounds = useCallback((tabId: number): PaneBounds[] => {
    const tab = document.querySelector<HTMLElement>(
      `[data-terminal-tab="${tabId}"]`,
    );
    if (!tab) return [];
    return [...tab.querySelectorAll<HTMLElement>("[data-pane-leaf]")].flatMap(
      (element) => {
        const id = Number(element.dataset.paneLeaf);
        if (!Number.isFinite(id)) return [];
        const { left, right, top, bottom } = element.getBoundingClientRect();
        return [{ id, left, right, top, bottom }];
      },
    );
  }, []);

  const swapActivePane = useCallback(
    (direction: "left" | "right" | "up" | "down") => {
      swapActivePaneInDirection(
        effectiveActiveId,
        direction,
        livePaneBounds(effectiveActiveId),
      );
    },
    [effectiveActiveId, livePaneBounds, swapActivePaneInDirection],
  );

  const handleCloseTabOrPane = useCallback(() => {
    const t = tabsRef.current.find((x) => x.id === effectiveActiveId);
    if (t?.locked) {
      void import("sonner").then(({ toast }) => {
        void import("@/modules/i18n").then(({ t: translate }) => {
          toast.warning(translate("tabs.tabIsLockedWarning"), {
            id: `tab-locked-${effectiveActiveId}`,
          });
        });
      });
      return;
    }
    if (t?.kind === "terminal" && leafIds(t.paneTree).length > 1) {
      closeActivePane(effectiveActiveId);
      return;
    }
    void handleClose(effectiveActiveId);
  }, [closeActivePane, effectiveActiveId, handleClose]);

  const [zenMode, setZenMode] = useState(false);

  // Focus an agent's tab, switching to its space first so the header and tab
  // strip don't end up showing a different space than the focused pane.
  const activateAgentTarget = useCallback(
    (tabId: number, leafId: number) => {
      const space = tabsRef.current.find((t) => t.id === tabId)?.spaceId;
      if (space && space !== useSpaces.getState().activeId) {
        useSpaces.getState().setActive(space);
      }
      setActiveId(tabId);
      focusPane(tabId, leafId);
    },
    [setActiveId, focusPane],
  );

  const handleCardDropOnTab = useKanbanCardDrop(tabs, activateAgentTarget);

  const shortcutHandlers = useMemo<ShortcutHandlers>(
    () => ({
      "commandPalette.open": openCommandPalette,
      "commandPalette.content": openWorkspaceSearch,
      "file.quickOpen": openQuickOpen,
      "editor.navigateBack": () => navigationActionRef.current("back"),
      "editor.navigateForward": () => navigationActionRef.current("forward"),
      "editor.outline": openOutline,
      "tabs.launchpad": openActiveTabsLaunchpad,
      "connections.launchpad": openConnectionsLaunchpad,
      "tab.new": openNewTab,
      "tab.newBlock": openNewBlockTab,
      "tab.newPrivate": openNewPrivateTab,
      "tab.newPreview": previewCommand.run,
      "preview.toggleInspector": () =>
        useLiveComponentStore.getState().toggleInspector(),
      "tab.newApiClient": () => newApiClientTab(),
      "tab.newEditor": openNewEditor,
      "tab.newHarness": openNewHarness,
      "tab.close": handleCloseTabOrPane,
      "tab.closeOthers": () => handleCloseOtherTabs(effectiveActiveId),
      "tab.closeAll": () => handleCloseAllTabs(effectiveActiveId),
      "tab.next": () => stepSwitcher(1),
      "tab.prev": () => stepSwitcher(-1),
      "tab.selectByIndex": (e) =>
        selectProjectedTabByIndex(parseInt(e.key, 10) - 1),
      "space.next": () => cycleSpace(1),
      "space.prev": () => cycleSpace(-1),
      "space.overview": () => setSwitcherOpen(true),
      "pane.splitRight": () => splitActivePaneInActiveTab("row"),
      "pane.splitDown": () => splitActivePaneInActiveTab("col"),
      "pane.focusNext": () => focusNextPaneInTab(effectiveActiveId, 1),
      "pane.focusPrev": () => focusNextPaneInTab(effectiveActiveId, -1),
      "pane.swapLeft": () => swapActivePane("left"),
      "pane.swapRight": () => swapActivePane("right"),
      "pane.swapUp": () => swapActivePane("up"),
      "pane.swapDown": () => swapActivePane("down"),
      "pane.source": toggleSourceControl,
      "terminal.clear": () => {
        clearFocusedTerminal();
      },
      "terminal.copilot": () => {
        const currentTab = tabsRef.current.find(
          (t) => t.id === effectiveActiveId,
        );
        const leafId =
          currentTab?.kind === "terminal"
            ? currentTab.activeLeafId
            : getActiveTerminalLeafId();
        useTerminalCopilotStore.getState().toggleCopilot(leafId);
      },
      "terminal.dictate": () => {
        const tab = tabsRef.current.find((item) => item.id === effectiveActiveId);
        if (tab?.kind === "terminal") toggleDictation(tab.activeLeafId);
      },
      "terminal.toggleInput": () => {
        const currentTab = tabsRef.current.find(
          (t) => t.id === effectiveActiveId,
        );
        if (currentTab?.kind === "terminal") {
          handleToggleTabBlocks(currentTab.id);
        }
      },
      "terminal.history": () => {
        const currentTab = tabsRef.current.find(
          (t) => t.id === effectiveActiveId,
        );
        const leafId =
          currentTab?.kind === "terminal"
            ? currentTab.activeLeafId
            : getActiveTerminalLeafId();
        useCommandHistoryStore.getState().openHistory("", leafId);
      },
      "blocks.prev": () => navigateFocusedBlocks(-1),
      "blocks.next": () => navigateFocusedBlocks(1),
      "search.focus": (e) => {
        const isBackward = e?.shiftKey;
        const isF3orG = e?.key === "F3" || e?.key === "g" || e?.key === "G";
        const editor = editorRefs.current.get(effectiveActiveId);
        if (editor) {
          if (isF3orG) {
            if (isBackward) editor.findPrevious();
            else editor.findNext();
          } else {
            editor.openSearch();
          }
          return;
        }
        const inline = searchInlineRef.current;
        if (inline) {
          if (isF3orG && inline.isOpen()) {
            if (isBackward) inline.findPrevious();
            else inline.findNext();
          } else {
            inline.focus();
          }
        }
      },
      "ai.toggle": togglePanelAndFocus,
      "ai.toggleMini": () => {
        if (!hasComposer) {
          void openSettingsWindow("models");
          return;
        }
        togglePanelAndFocus();
      },
      "ai.askSelection": onAskFromSelection,
      "ai.broadcastToAgents": () => setBroadcastToAgentsOpen(true),
      "agentHistory.open": () => useAgentHistoryStore.getState().openHistory(),
      "agent.focusAttention": () => {
        const t = nextAttentionTarget();
        if (t) activateAgentTarget(t.tabId, t.leafId);
      },
      "settings.open": () => void openSettingsWindow(),
      "sidebar.toggle": toggleSidebar,
      "harness.sessionsToggle": toggleHarnessSessions,
      "view.focusMode": () => useLayoutVisibilityStore.getState().toggleFocus(),
      "sourceControl.toggle": toggleSourceControl,
      "explorer.focus": toggleExplorerFocus,
      "explorer.toggleHidden": toggleHiddenFiles,
      "view.zoomIn": zoomIn,
      "view.zoomOut": zoomOut,
      "view.zoomReset": zoomReset,
      "view.zenMode": () => setZenMode((v) => !v),
      "editor.undo": () => editorRefs.current.get(effectiveActiveId)?.undo(),
      "editor.redo": () => editorRefs.current.get(effectiveActiveId)?.redo(),
      "editor.aiComplete": () =>
        editorRefs.current.get(effectiveActiveId)?.triggerAiComplete(),
      "editor.codeComplete": () =>
        editorRefs.current.get(effectiveActiveId)?.triggerCodeComplete(),
      "editor.gotoLine": () =>
        editorRefs.current.get(effectiveActiveId)?.openGotoLine(),
      "editor.formatDocument": () =>
        editorRefs.current.get(effectiveActiveId)?.formatDocument(),
      "editor.quickFix": () =>
        editorRefs.current.get(effectiveActiveId)?.triggerQuickFix(),
      "editor.signatureHelp": () =>
        editorRefs.current.get(effectiveActiveId)?.triggerSignatureHelp(),
      "editor.goToDefinition": () =>
        editorRefs.current
          .get(effectiveActiveId)
          ?.triggerLspNavigation("definition"),
      "editor.peekDefinition": () =>
        editorRefs.current.get(effectiveActiveId)?.triggerLspPeek("definition"),
      "editor.goToTypeDefinition": () =>
        editorRefs.current
          .get(effectiveActiveId)
          ?.triggerLspNavigation("typeDefinition"),
      "editor.goToImplementation": () =>
        editorRefs.current
          .get(effectiveActiveId)
          ?.triggerLspNavigation("implementation"),
      "editor.findReferences": () =>
        editorRefs.current.get(effectiveActiveId)?.triggerLspPeek("references"),
      "editor.openFile": pickAndOpenFile,
      "editor.openFolder": pickAndOpenFolder,
    }),
    [
      effectiveActiveId,
      activeTab,
      openCommandPalette,
      openWorkspaceSearch,
      openQuickOpen,
      openOutline,
      openActiveTabsLaunchpad,
      openConnectionsLaunchpad,
      stepSwitcher,
      cycleSpace,
      handleCloseTabOrPane,
      openNewTab,
      openNewBlockTab,
      openNewPrivateTab,
      openNewEditor,
      openNewHarness,
      previewCommand.run,
      selectProjectedTabByIndex,
      splitActivePaneInActiveTab,
      focusNextPaneInTab,
      swapActivePane,
      toggleSourceControl,
      handleToggleTabBlocks,
      hasComposer,
      togglePanelAndFocus,
      onAskFromSelection,
      toggleSidebar,
      toggleExplorerFocus,
      toggleHiddenFiles,
      zoomIn,
      zoomOut,
      zoomReset,
      activateAgentTarget,
      pickAndOpenFile,
      pickAndOpenFolder,
    ],
  );

  const shortcutsDisabled = useCallback(
    (id: ShortcutId, e: KeyboardEvent) => {
      const terminalPaneCount =
        activeTab?.kind === "terminal"
          ? leafIds(activeTab.paneTree).length
          : null;
      const sel = id === "ai.askSelection" ? captureActiveSelection() : null;
      return shouldDisableShortcut({
        id,
        event: e,
        activeTabKind: activeTab?.kind,
        terminalPaneCount,
        blocksMode: activeTab?.kind === "terminal" && activeTab.blocks === true,
        hasSelection: !!sel && !!sel.trim(),
        previewDisabledReason,
      });
    },
    [activeTab, captureActiveSelection, previewDisabledReason],
  );

  useGlobalShortcuts(shortcutHandlers, { isDisabled: shortcutsDisabled });

  const registerTerminalHandle = useCallback(
    (leafId: number, h: TerminalPaneHandle | null) => {
      if (h) terminalRefs.current.set(leafId, h);
      else terminalRefs.current.delete(leafId);
    },
    [],
  );

  const registerEditorHandle = useCallback(
    (id: number, h: EditorPaneHandle | null) => {
      if (h) {
        editorRefs.current.set(id, h);
        const pending = pendingEditorNavigation.current.get(id);
        if (pending != null) {
          pendingEditorNavigation.current.delete(id);
          if (pending.line === undefined) h.focus();
          else
            h.gotoLocation(
              pending.line,
              pending.column ?? 1,
              pending.matchLength ?? 0,
              { focus: pending.focus },
            );
        }
      } else {
        editorRefs.current.delete(id);
      }
      if (id === effectiveActiveId) setActiveEditorHandle(h);
    },
    [effectiveActiveId],
  );

  const registerEditorGroupHandle = useCallback(
    (handle: EditorGroupHandle | null) => {
      editorGroupHandleRef.current = handle;
    },
    [],
  );

  const registerPreviewHandle = useCallback(
    (id: number, h: PreviewPaneHandle | null) => {
      if (h) previewRefs.current.set(id, h);
      else previewRefs.current.delete(id);
    },
    [],
  );

  const registerMarkdownHandle = useCallback(
    (id: number, h: MarkdownSearchHandle | null) => {
      if (h) markdownRefs.current.set(id, h);
      else markdownRefs.current.delete(id);
    },
    [],
  );

  const handlePreviewUrl = useCallback(
    (id: number, url: string) => updateTab(id, { url }),
    [updateTab],
  );

  const authorizedCwds = useRef(new Set<string>());
  const handleTerminalCwd = useCallback(
    (leafId: number, cwd: string) => {
      const target = terminalCwdTarget(tabsRef.current, leafId, workspaceEnv);
      if (!target) return;
      setLeafCwd(leafId, cwd);
      if (target.authorizeLocally && cwd && !authorizedCwds.current.has(cwd)) {
        authorizedCwds.current.add(cwd);
        native.workspaceAuthorize(cwd).catch(() => {
          authorizedCwds.current.delete(cwd);
        });
      }
    },
    [setLeafCwd, workspaceEnv],
  );

  const handleSyncActiveTerminal = useCallback(async (): Promise<
    string | null
  > => {
    const tab = tabsRef.current.find((t) => t.id === effectiveActiveId);
    const activeLeafId =
      tab?.kind === "terminal" ? tab.activeLeafId : undefined;
    if (activeLeafId !== undefined) {
      const liveCwd = await getLiveLeafCwd(activeLeafId);
      if (liveCwd) {
        handleTerminalCwd(activeLeafId, liveCwd);
        return liveCwd;
      }
    }
    return null;
  }, [effectiveActiveId, handleTerminalCwd]);

  const handleTerminalTitle = useCallback(
    (leafId: number, title: string) => {
      const tab = tabsRef.current.find(
        (t) => t.kind === "terminal" && hasLeaf(t.paneTree, leafId),
      );
      if (!tab || tab.kind !== "terminal") return;

      const ptyId = ptyIdForLeaf(leafId);
      const decision = planTerminalTitle({
        customTitle: tab.customTitle,
        currentTitle: tab.title,
        incomingTitle: title,
        agentActive: ptyId !== null && isAgentActivePty(ptyId),
        agentLabel: matchAgentFromTitle(title)?.label ?? null,
      });
      if (decision.kind === "rename") {
        updateTab(tab.id, { title: decision.title });
      }
    },
    [updateTab],
  );

  const handlePrepareExplorerNavigationRoot = useCallback(
    async (rootPath: string): Promise<boolean> => {
      const tab = tabsRef.current.find(
        (candidate) => candidate.id === explorerTerminalId,
      );
      if (tab?.kind !== "terminal") return false;
      const previousExplorerEnv = explorerWorkspaceEnvsRef.current.get(tab.id);
      const currentEnv =
        previousExplorerEnv ??
        explorerLeafWorkspaceEnv ??
        tab.workspaceEnv ??
        workspaceEnv;
      const release = (retired: WorkspaceEnv) => {
        const sessions = planRemoteExplorerSessionRelease(
          explorerWorkspaceEnvsRef.current,
          [],
          tabsRef.current,
          useSpaces.getState().spaces,
          retired,
        );
        for (const id of sessions) {
          void closeRemoteSessionById("workspace", id).catch(() => {});
        }
      };
      return prepareExplorerNavigation(
        pendingExplorer.current,
        tab.id,
        tab.activeLeafId,
        currentEnv,
        rootPath,
        openRemoteWorkspace,
        (next) => {
          const latest = tabsRef.current.find((entry) => entry.id === tab.id);
          if (
            latest?.kind !== "terminal" ||
            latest.tabKey !== tab.tabKey ||
            latest.activeLeafId !== tab.activeLeafId ||
            latest.workspaceEnv !== tab.workspaceEnv ||
            explorerWorkspaceEnvsRef.current.get(tab.id) !== previousExplorerEnv
          ) return false;
          explorerWorkspaceEnvsRef.current.set(tab.id, next);
          setExplorerWorkspaceRevision((revision) => revision + 1);
          if (previousExplorerEnv) release(previousExplorerEnv);
          return true;
        },
        release,
      );
    },
    [explorerTerminalId, explorerLeafWorkspaceEnv, workspaceEnv],
  );

  const handleFocusLeaf = useCallback(
    (tabId: number, leafId: number) => {
      markLeafFocused(leafId);
      focusPane(tabId, leafId);
    },
    [focusPane],
  );

  const onActivateAgent = activateAgentTarget;

  const onActivateLocalAgent = useCallback(() => {
    presentChat();
    focusInput(null);
  }, [presentChat, focusInput]);

  const handleLeafExit = useCallback(
    (leafId: number, code: number) => {
      const all = tabsRef.current;
      const tab = all.find(
        (t) => t.kind === "terminal" && hasLeaf(t.paneTree, leafId),
      );
      if (tab?.kind !== "terminal") return;
      const isRemoteTerminal =
        "workspaceEnv" in tab && tab.workspaceEnv?.kind === "ssh";
      if (isRemoteTerminal && code !== 0) {
        return;
      }
      // A shell exit only closes its terminal surface. Voktty stays open so the
      // workspace can render its empty state and offer a new terminal/file.
      if (leafIds(tab.paneTree).length === 1) disposeTab(tab.id);
      else closePaneByLeaf(leafId);
    },
    [closePaneByLeaf, disposeTab],
  );

  const handleEditorDirty = useCallback(
    (id: number, dirty: boolean) => updateTab(id, { dirty }),
    [updateTab],
  );

  const handleRenameTab = useCallback(
    (id: number, title: string) => updateTab(id, { customTitle: title.trim() }),
    [updateTab],
  );

  const handleSetTabColor = useCallback(
    (id: number, color: string | null) => updateTab(id, { color }),
    [updateTab],
  );

  const handleSetTabIcon = useCallback(
    (id: number, icon: TabIconId | null) => {
      const tab = tabsRef.current.find((candidate) => candidate.id === id);
      if (!tab) return;
      saveTabIconPreference(tabIconRouteKey(tab), icon);
      updateTab(id, { icon });
    },
    [updateTab],
  );

  const handleToggleLockTab = useCallback(
    (id: number) => {
      const tab = tabsRef.current.find((t) => t.id === id);
      if (!tab) return;
      updateTab(id, { locked: !tab.locked });
    },
    [updateTab],
  );

  const searchTarget = useMemo<SearchTarget>(() => {
    if (isTerminalTab && activeLeafId !== null && activeSearchAddon)
      return {
        kind: "terminal",
        addon: activeSearchAddon,
        focus: () => terminalRefs.current.get(activeLeafId)?.focus(),
      };
    if (isEditorTab && activeEditorHandle)
      return {
        kind: "editor",
        handle: activeEditorHandle,
        focus: () => activeEditorHandle.focus(),
      };
    if (
      isMarkdownTab &&
      effectiveActiveId !== null &&
      markdownRefs.current.has(effectiveActiveId)
    ) {
      const handle = markdownRefs.current.get(effectiveActiveId)!;
      return {
        kind: "markdown",
        handle,
        focus: () => handle.focus(),
      };
    }
    if (isGitHistoryTab && gitHistoryHandle)
      return {
        kind: "git-history",
        handle: gitHistoryHandle,
        focus: () => {},
      };
    return null;
  }, [
    isTerminalTab,
    isEditorTab,
    isMarkdownTab,
    isGitHistoryTab,
    effectiveActiveId,
    activeLeafId,
    activeSearchAddon,
    activeEditorHandle,
    gitHistoryHandle,
  ]);

  // Every source here crosses a boundary where the type is asserted and not
  // checked: a persisted session document, a harness row, a CustomEvent
  // detail. Coerce once, so a poisoned value cannot reach a consumer that
  // calls a string method on it.
  const activeCwd = desktopSurfaceCwd(
    activeTab?.kind, activeTerminalLeafCwd, activeHarnessFolder,
    [
      activeTab && "cwd" in activeTab
        ? (activeTab as { cwd?: unknown }).cwd
        : null,
      explorerRoot,
      inheritedCwdForNewTab,
      activeSpace?.root,
      lastProjectPath(),
    ],
  );
  useDesktopSurface({
    ownerId: activeTab?.id,
    tabKind: activeTab?.kind,
    projectCwd: activeHarnessCwd,
    focusFolder: activeHarnessFolder,
    cwd: activeCwd,
    editorFolder: effectiveExplorerRoot,
    workspaceEnv: activeTabWorkspaceEnv,
  });
  const localWorkspaceRoot = localHome;

  const handleStatusBarCd = useSurfaceDirectoryNavigation(activeTab?.id, harnessContext.selectProject, sendCd);

  const handleNewSpace = useCallback(() => {
    const { spaces, create, ensureViewSpace, openViewSpace, setActive } =
      useSpaces.getState();
    const meta = create({
      name: `Space ${spaces.length + 1}`,
      root: localWorkspaceRoot,
      env: LOCAL_WORKSPACE,
    });
    setActiveSpaceForNewTabs(meta.id);
    const viewSpaceId = ensureViewSpace({
      workspaceId: meta.id,
      name: meta.name,
    });
    openViewSpace(viewSpaceId);
    setActive(meta.id);
    return meta.id;
  }, [localWorkspaceRoot, setActiveSpaceForNewTabs]);

  const handleDeleteSpace = useCallback(
    (id: string) => {
      const viewSpaceId = id.startsWith("view-") ? id : `view-${id}`;
      const workspaceId = viewSpaceId.slice("view-".length);
      const state = useSpaces.getState();
      const fallback =
        state.spaces.find((space) => space.id !== workspaceId) ??
        state.create({
          name: t("common.default"),
          root: localWorkspaceRoot,
          env: LOCAL_WORKSPACE,
        });
      const affectedTabs = tabsRef.current.filter(
        (tab) => tab.spaceId === workspaceId,
      );
      state.deleteViewSpace(viewSpaceId);
      for (const tab of affectedTabs) {
        moveTabToSpace(tab.id, fallback.id);
      }
      state.remove(workspaceId);
      state.setActive(fallback.id);
      setActiveSpaceForNewTabs(fallback.id);
    },
    [localWorkspaceRoot, moveTabToSpace, setActiveSpaceForNewTabs, t],
  );

  const handleExtractTabFromSpace = useCallback((tabId: number) => {
    const tab = tabsRef.current.find((candidate) => candidate.id === tabId);
    if (!tab) return;
    useSpaces.getState().extractMemberFromViewSpace(tab.tabKey);
  }, []);

  const handleMoveTabToViewSpace = useCallback(
    (tabId: number, viewSpaceId: string) => {
      const tab = tabsRef.current.find((candidate) => candidate.id === tabId);
      if (!tab) return;
      const state = useSpaces.getState();
      const targetSpaceId = viewSpaceId.startsWith("view-")
        ? viewSpaceId.slice("view-".length)
        : null;
      const targetSpace = targetSpaceId
        ? state.spaces.find((space) => space.id === targetSpaceId)
        : null;
      const resolvedViewSpaceId =
        targetSpace &&
        !state.viewSpaces.some((space) => space.id === viewSpaceId)
          ? state.ensureViewSpace({
              workspaceId: targetSpace.id,
              name: targetSpace.name,
              color: targetSpace.color,
            })
          : viewSpaceId;
      const targetViewSpace = state.viewSpaces.find(
        (space) => space.id === resolvedViewSpaceId,
      );
      if (
        !targetViewSpace ||
        !tabAssignmentPaneBudget(
          tabsRef.current,
          targetViewSpace.memberOrder,
          tab.tabKey,
        ).allowed
      ) {
        toast.error(t("spaces.rendererCapacity"));
        return;
      }
      if (
        !state.addMemberToViewSpace(
          resolvedViewSpaceId,
          tab.tabKey,
          spaceViewLimit,
        )
      ) {
        toast.error(t("spaces.noFreeSlots"));
        return;
      }
      if (targetSpaceId && targetSpaceId !== tab.spaceId) {
        moveTabToSpace(tab.id, targetSpaceId);
      }
      state.openViewSpace(resolvedViewSpaceId);
      state.setActive(targetSpaceId ?? tab.spaceId);
      setActiveId(tab.id);
    },
    [moveTabToSpace, setActiveId, spaceViewLimit, t],
  );

  const handleCreateSpaceFromTab = useCallback(
    (tab: Tab) => {
      const state = useSpaces.getState();
      const sourceSpace = state.spaces.find(
        (space) => space.id === tab.spaceId,
      );
      if (!sourceSpace) return;
      state.extractMemberFromViewSpace(tab.tabKey);
      const created = state.create({
        name: `${sourceSpace.name} · ${labelFor(tab)}`,
        root: sourceSpace.root,
        env: sourceSpace.env,
      });
      moveTabToSpace(tab.id, created.id);
      state.ensureViewSpace({
        workspaceId: created.id,
        name: created.name,
        initialMember: tab.tabKey,
      });
      state.openViewSpace(`view-${created.id}`);
      state.setActive(created.id);
      setActiveId(tab.id);
    },
    [moveTabToSpace, setActiveId],
  );

  const handleSplitIntoNewSpace = useCallback(
    (host: Tab, dragged: Tab, limit: number): boolean => {
      const state = useSpaces.getState();
      const sourceSpace = state.spaces.find((space) => space.id === host.spaceId);
      if (!sourceSpace) return false;
      state.extractMemberFromViewSpace(dragged.tabKey);
      const created = state.create({
        name: `${sourceSpace.name} · ${labelFor(host)}`,
        root: sourceSpace.root,
        env: sourceSpace.env,
      });
      moveTabToSpace(host.id, created.id);
      moveTabToSpace(dragged.id, created.id);
      const viewSpaceId = state.ensureViewSpace({
        workspaceId: created.id,
        name: created.name,
        initialMember: host.tabKey,
      });
      if (!state.addMemberToViewSpace(viewSpaceId, dragged.tabKey, limit)) {
        return false;
      }
      state.openViewSpace(viewSpaceId);
      state.focusVisualMember(dragged.tabKey);
      state.setActive(created.id);
      setActiveId(dragged.id);
      return true;
    },
    [moveTabToSpace, setActiveId],
  );

  const handleWorkspaceDrop = useCallback(
    async (source: WorkspaceDragSource, target: WorkspaceDropTarget, isCurrent: () => boolean = () => true) => {
      if (!isCurrent()) return;
      const viewState = useSpaces.getState();
      const targetWorkspaceId =
        target.kind === "space" || target.kind === "slot"
          ? target.viewSpaceId.startsWith("view-")
            ? target.viewSpaceId.slice("view-".length)
            : null
          : null;
      const targetSpace = targetWorkspaceId
        ? viewState.spaces.find((space) => space.id === targetWorkspaceId)
        : null;
      const resolvedTarget =
        target.kind === "space" &&
        targetSpace &&
        !viewState.viewSpaces.some(
          (viewSpace) => viewSpace.id === target.viewSpaceId,
        )
          ? {
              ...target,
              viewSpaceId: viewState.ensureViewSpace({
                workspaceId: targetSpace.id,
                name: targetSpace.name,
                color: targetSpace.color,
              }),
            }
          : target;
      const plan = planWorkspaceDrop({
        source,
        target: resolvedTarget,
        viewSpaces: viewState.viewSpaces,
        tabs: tabsRef.current,
        maxSlots: spaceViewLimit,
      });
      if (!plan.accepted) {
        toast.error(
          plan.reason === "max-slots"
            ? t("spaces.maxSlots")
            : plan.reason === "renderer-capacity"
              ? t("spaces.rendererCapacity")
              : plan.reason === "slot-occupied"
                ? t("spaces.slotOccupied")
                : t("spaces.invalidDrop"),
        );
        return;
      }

      if (plan.operation === "reference-resource") {
        const filesystem = plan.source.workspaceEnv;
        if (!filesystem) {
          toast.error(t("spaces.resourceUnavailable"));
          return;
        }
        const captured = structuredClone(filesystem);
        viewState.openViewSpace(plan.viewSpaceId);
        viewState.focusViewSpaceSlot(plan.viewSpaceId, plan.slotId);
        handleAttachFileToAgent(plan.source.path, captured, isCurrent);
        return;
      }

      if (!source || !("tabId" in source)) return;
      const tab = tabsRef.current.find(
        (candidate) => candidate.id === source.tabId,
      );
      if (!tab) return;

      if (plan.operation === "extract") {
        viewState.extractMemberFromViewSpace(tab.tabKey);
        return;
      }
      if (plan.operation === "new-space") {
        handleCreateSpaceFromTab(tab);
        return;
      }
      if (plan.operation === "adopt-terminal") {
        if (tab.kind !== "terminal") return;
        const adopted = requestHarnessTerminalAdoption(plan.hostTabKey, {
          tabKey: tab.tabKey,
          cwd: tab.cwd ?? "",
          title: tab.customTitle ?? tab.title,
          assignProject: (projectCwd) =>
            assignTerminalProject(tab.tabKey, projectCwd),
        });
        if (!adopted) toast.error(t("spaces.harnessTerminalRejected"));
        return;
      }
            if (plan.operation === "split-new-space") {
        const host = tabsRef.current.find(
          (candidate) => candidate.tabKey === plan.hostTabKey,
        );
        if (!host || !handleSplitIntoNewSpace(host, tab, spaceViewLimit)) {
          toast.error(t("spaces.invalidDrop"));
        }
        return;
      }

      const targetSpaceId = plan.viewSpaceId.slice("view-".length);
      if (plan.operation === "assign" || plan.operation === "append") {
        if (
          !viewState.addMemberToViewSpace(
            plan.viewSpaceId,
            tab.tabKey,
            spaceViewLimit,
          )
        ) {
          toast.error(t("spaces.maxSlots"));
          return;
        }
        if (tab.spaceId !== targetSpaceId) {
          moveTabToSpace(tab.id, targetSpaceId);
        }
        viewState.openViewSpace(plan.viewSpaceId);
        viewState.focusVisualMember(tab.tabKey);
      } else if (plan.operation === "swap") {
        viewState.swapViewSpaceSlots(
          plan.viewSpaceId,
          plan.sourceSlotId,
          plan.targetSlotId,
        );
        viewState.focusViewSpaceSlot(plan.viewSpaceId, plan.targetSlotId);
      }
      viewState.setActive(targetSpaceId);
      setActiveId(tab.id);
    },
    [
      activeSpaceId,
      handleAttachFileToAgent,
      handleCreateSpaceFromTab,
      handleSplitIntoNewSpace,
      handleOpenFile,
      moveTabToSpace,
      newTab,
      newTabInSpace,
      setActiveId,
      setWorkspaceEnv,
      spaceViewLimit,
      t,
      workspaceEnv,
    ],
  );

  const handleMoveTab = useCallback(
    (tabId: number, targetSpaceId: string) => {
      handleMoveTabToViewSpace(tabId, `view-${targetSpaceId}`);
    },
    [handleMoveTabToViewSpace],
  );

  const handleReorderTab = useCallback(
    (tabId: number, targetTabId: number, edge: "top" | "bottom") => {
      const currentTabs = tabsRef.current;
      const source = currentTabs.find((tab) => tab.id === tabId);
      const target = currentTabs.find((tab) => tab.id === targetTabId);
      if (!source || !target || source.id === target.id) return;
      const state = useSpaces.getState();
      const sourceOwner = state.viewSpaces.find((space) =>
        space.memberOrder.includes(source.tabKey),
      );
      const targetOwner = state.viewSpaces.find((space) =>
        space.memberOrder.includes(target.tabKey),
      );

      if (sourceOwner && sourceOwner.id === targetOwner?.id) {
        const nextOrder = sourceOwner.memberOrder.filter(
          (tabKey) => tabKey !== source.tabKey,
        );
        const targetIndex = nextOrder.indexOf(target.tabKey);
        if (targetIndex === -1) return;
        nextOrder.splice(
          targetIndex + (edge === "bottom" ? 1 : 0),
          0,
          source.tabKey,
        );
        state.reorderViewSpaceMembers(sourceOwner.id, nextOrder);
        return;
      }

      if (!sourceOwner && !targetOwner) {
        const visibleTabKeys = projectStripEntries({
          tabs: currentTabs,
          viewSpaces: state.viewSpaces,
          stripEntries: state.stripEntries,
        }).flatMap((item) => (item.kind === "tab" ? [item.tabKey] : []));
        const targetIndex = visibleTabKeys.indexOf(target.tabKey);
        if (targetIndex === -1) return;
        state.reorderStandaloneTabByGap(
          source.tabKey,
          targetIndex + (edge === "bottom" ? 1 : 0),
          visibleTabKeys,
        );
        if (
          source.spaceId !== target.spaceId &&
          reorderTab(tabId, targetTabId, edge)
        ) {
          state.setActive(target.spaceId);
        }
        return;
      }
    },
    [reorderTab],
  );

  const handleNewTabInSpace = useCallback(
    (spaceId: string) => {
      const state = useSpaces.getState();
      const viewSpace = state.viewSpaces.find(
        (candidate) => candidate.id === `view-${spaceId}`,
      );
      if (viewSpace && viewSpace.memberOrder.length >= spaceViewLimit) {
        toast.error(t("spaces.maxSlots"));
        return;
      }
      const context = selectLocalTerminalSpawnContext(localHome);
      const id = newTabInSpace(spaceId, context.cwd, context.workspaceEnv);
      window.setTimeout(() => {
        const tab = tabsRef.current.find((candidate) => candidate.id === id);
        if (!tab) return;
        const state = useSpaces.getState();
        const meta = state.spaces.find((space) => space.id === spaceId);
        const viewSpaceId = state.ensureViewSpace({
          workspaceId: spaceId,
          name: meta?.name ?? spaceId,
        });
        if (
          !state.addMemberToViewSpace(viewSpaceId, tab.tabKey, spaceViewLimit)
        ) {
          toast.error(t("spaces.maxSlots"));
          return;
        }
        state.openViewSpace(viewSpaceId);
        state.setActive(spaceId);
        setActiveId(id);
      }, 0);
    },
    [localHome, newTabInSpace, setActiveId, spaceViewLimit, t],
  );

  const jumpToTab = useCallback(
    (tabId: number) => {
      const t = tabsRef.current.find((x) => x.id === tabId);
      if (!t) return;
      setActiveId(tabId);
      useSpaces.getState().setActive(t.spaceId);
      useSpaces.getState().focusVisualMember(t.tabKey);
      setSwitcherOpen(false);
    },
    [setActiveId],
  );

  const handleOpenAutomations = useCallback(() => {
    const harnessTab =
      tabsRef.current.find((tab) => tab.id === activeId && tab.kind === "harness") ??
      tabsRef.current.find((tab) => tab.kind === "harness");
    useAutomationsRequest.getState().request();
    if (harnessTab) {
      jumpToTab(harnessTab.id);
    } else {
      newHarnessTab();
    }
  }, [activeId, jumpToTab, newHarnessTab]);

  const handleSelectViewSpace = useCallback(
    (viewSpaceId: string) => {
      const state = useSpaces.getState();
      const viewSpace = state.viewSpaces.find(
        (space) => space.id === viewSpaceId,
      );
      if (
        viewSpace &&
        !viewSpacePaneBudget(tabsRef.current, viewSpace.memberOrder).allowed
      ) {
        toast.error(t("spaces.rendererCapacity"));
        return;
      }
      const focusedMember = state.openViewSpace(viewSpaceId);
      const memberKey = focusedMember ?? viewSpace?.memberOrder[0] ?? null;
      const tab = memberKey
        ? tabsRef.current.find((candidate) => candidate.tabKey === memberKey)
        : undefined;
      if (tab) {
        jumpToTab(tab.id);
      } else if (viewSpaceId.startsWith("view-")) {
        const spaceId = viewSpaceId.slice("view-".length);
        useSpaces.getState().setActive(spaceId);
        setActiveSpaceForNewTabs(spaceId);
      }
      setSwitcherOpen(false);
    },
    [jumpToTab, setActiveSpaceForNewTabs, t],
  );

  const handleOpenSpaceFromMenu = useCallback(
    (spaceId: string) => {
      const viewSpaceId = `view-${spaceId}`;
      if (viewSpaces.some((space) => space.id === viewSpaceId)) {
        handleSelectViewSpace(viewSpaceId);
        return;
      }
      useSpaces.getState().setActive(spaceId);
      setSwitcherOpen(false);
    },
    [handleSelectViewSpace, viewSpaces],
  );

  const handleToggleViewSpace = useCallback(
    (viewSpaceId: string) => {
      const viewSpace = useSpaces
        .getState()
        .viewSpaces.find((space) => space.id === viewSpaceId);
      if (!viewSpace) return;
      if (viewSpace.presentation === "composite") {
        if (
          !viewSpacePaneBudget(tabsRef.current, viewSpace.memberOrder).allowed
        ) {
          toast.error(t("spaces.rendererCapacity"));
          return;
        }
        useSpaces.getState().expandViewSpace(viewSpaceId);
      } else {
        handleSelectViewSpace(viewSpaceId);
      }
    },
    [handleSelectViewSpace, t],
  );

  const handleExpandViewSpace = useCallback(
    (viewSpaceId: string) => {
      const viewSpace = useSpaces
        .getState()
        .viewSpaces.find((space) => space.id === viewSpaceId);
      if (!viewSpace) return;
      if (
        !viewSpacePaneBudget(tabsRef.current, viewSpace.memberOrder).allowed
      ) {
        toast.error(t("spaces.rendererCapacity"));
        return;
      }
      useSpaces.getState().expandViewSpace(viewSpaceId);
    },
    [t],
  );

  const handleRenameViewSpace = useCallback(
    (viewSpaceId: string, name: string) => {
      if (!viewSpaceId.startsWith("view-")) return;
      const nextName = name.trim();
      if (!nextName) return;
      useSpaces.getState().rename(viewSpaceId.slice("view-".length), nextName);
    },
    [],
  );

  const handleSetViewSpaceColor = useCallback(
    (viewSpaceId: string, color: number | undefined) => {
      if (!viewSpaceId.startsWith("view-")) return;
      useSpaces.getState().setColor(viewSpaceId.slice("view-".length), color);
    },
    [],
  );

  const focusSpaceSlot = useCallback(
    (delta: 1 | -1) => {
      const viewSpace = activeContextViewSpace;
      if (!viewSpace || viewSpace.presentation !== "composite") return;
      const state = useSpaces.getState();
      const memberKey = state.focusNextViewSpaceSlot(viewSpace.id, delta);
      if (!memberKey) return;
      const tab = tabsRef.current.find(
        (candidate) => candidate.tabKey === memberKey,
      );
      if (!tab) return;
      state.setActive(tab.spaceId);
      setActiveId(tab.id);
    },
    [activeContextViewSpace, setActiveId],
  );

  const toggleFocusedSpaceView = useCallback(() => {
    const viewSpace = activeContextViewSpace;
    if (!viewSpace) return;
    if (viewSpace.presentation === "composite") {
      useSpaces.getState().expandViewSpace(viewSpace.id);
      return;
    }
    handleSelectViewSpace(viewSpace.id);
  }, [activeContextViewSpace, handleSelectViewSpace]);

  const extractFocusedSpaceMember = useCallback(() => {
    const tab = tabsRef.current.find(
      (candidate) => candidate.id === effectiveActiveId,
    );
    if (!tab || !activeContextViewSpace?.memberOrder.includes(tab.tabKey))
      return;
    useSpaces.getState().extractMemberFromViewSpace(tab.tabKey);
    setActiveId(tab.id);
  }, [activeContextViewSpace, effectiveActiveId, setActiveId]);

  const moveFocusedSpaceMember = useCallback(() => {
    if (!activeContextViewSpace) return;
    setSwitcherOpen(true);
  }, [activeContextViewSpace]);

  const closeFocusedSpaceMember = useCallback(() => {
    const tab = tabsRef.current.find(
      (candidate) => candidate.id === effectiveActiveId,
    );
    if (!tab || !activeContextViewSpace?.memberOrder.includes(tab.tabKey))
      return;
    void handleClose(tab.id);
  }, [activeContextViewSpace, effectiveActiveId, handleClose]);

  const assignTabToViewSlot = useCallback(
    (viewSpaceId: string, slotId: SlotId, tabId: number) => {
      const tab = tabsRef.current.find((candidate) => candidate.id === tabId);
      if (!tab) return;
      const state = useSpaces.getState();
      const viewSpace = state.viewSpaces.find(
        (candidate) => candidate.id === viewSpaceId,
      );
      if (
        !viewSpace ||
        !tabAssignmentPaneBudget(
          tabsRef.current,
          viewSpace.memberOrder,
          tab.tabKey,
        ).allowed
      ) {
        toast.error(t("spaces.rendererCapacity"));
        return;
      }
      if (
        !state.assignMemberToSlot(
          viewSpaceId,
          slotId,
          tab.tabKey,
          spaceViewLimit,
        )
      ) {
        toast.error(t("spaces.maxSlots"));
        return;
      }
      const targetSpaceId = viewSpaceId.startsWith("view-")
        ? viewSpaceId.slice("view-".length)
        : null;
      if (targetSpaceId && targetSpaceId !== tab.spaceId) {
        moveTabToSpace(tab.id, targetSpaceId);
      }
      state.openViewSpace(viewSpaceId);
      setActiveId(tab.id);
      state.setActive(targetSpaceId ?? tab.spaceId);
      state.focusVisualMember(tab.tabKey);
    },
    [moveTabToSpace, setActiveId, spaceViewLimit, t],
  );

  const handleFocusViewSlot = useCallback(
    (viewSpaceId: string, slotId: SlotId, tabId: number | null) => {
      const state = useSpaces.getState();
      state.focusViewSpaceSlot(viewSpaceId, slotId);
      if (tabId === null) return;
      const tab = tabsRef.current.find((candidate) => candidate.id === tabId);
      if (!tab) return;
      state.setActive(tab.spaceId);
      setActiveId(tab.id);
      if (tab.kind === "terminal" && tab.activeLeafId) {
        markLeafFocused(tab.activeLeafId);
      }
    },
    [setActiveId],
  );

  const handleResizeViewSplit = useCallback(
    (
      viewSpaceId: string,
      splitId: string,
      pointer: number,
      bounds: { x: number; y: number; width: number; height: number },
    ) => {
      const state = useSpaces.getState();
      const viewSpace = state.viewSpaces.find(
        (space) => space.id === viewSpaceId,
      );
      if (!viewSpace) return;
      const ratio = updateSpaceSplitRatio(
        viewSpace.layout,
        splitId,
        pointer,
        bounds,
      );
      if (ratio !== null)
        state.resizeViewSpaceSplit(viewSpaceId, splitId, ratio);
    },
    [],
  );

  const handleNewTerminalInSlot = useCallback(
    (slotId: SlotId) => {
      const viewSpace = activeViewSpace;
      if (!viewSpace) return;
      const current = viewSpacePaneBudget(
        tabsRef.current,
        viewSpace.memberOrder,
      );
      if (!projectPaneBudget(current.current, 1, current.max).allowed) {
        toast.error(t("spaces.rendererCapacity"));
        return;
      }
      const workspaceId = viewSpace.id.replace(/^view-/, "");
      useSpaces.getState().setActive(workspaceId);
      setActiveSpaceForNewTabs(workspaceId);
      const tabId = newTab(localHome ?? undefined, LOCAL_WORKSPACE);
      window.setTimeout(() => {
        assignTabToViewSlot(viewSpace.id, slotId, tabId);
      }, 0);
    },
    [
      activeViewSpace,
      assignTabToViewSlot,
      localHome,
      newTab,
      setActiveSpaceForNewTabs,
      t,
    ],
  );

  const handleNewFileInSlot = useCallback(
    (slotId: SlotId) => {
      if (!activeViewSpace) return;
      pendingAdaptiveViewSpaceRef.current = null;
      pendingSpaceSlotRef.current = {
        viewSpaceId: activeViewSpace.id,
        slotId,
      };
      setNewEditorOpen(true);
    },
    [activeViewSpace],
  );

  const handleSelectExistingTabInSlot = useCallback(
    (slotId: SlotId) => {
      if (!activeViewSpace) return;
      pendingAdaptiveViewSpaceRef.current = null;
      pendingSpaceSlotRef.current = {
        viewSpaceId: activeViewSpace.id,
        slotId,
      };
      setActiveTabsLaunchpadOpen(true);
    },
    [activeViewSpace],
  );

  const reportUnavailableResource = useCallback(() => toast.error(t("spaces.resourceUnavailable")), [t]);
  const handleDropInSlot = useNativeResourceDrop({
    viewSpaceId: activeViewSpace?.id,
    sourceKey: JSON.stringify([activeSpaceId, spaceViewLimit, activeViewSpace ? collectLayoutSlots(activeViewSpace.layout).map(({ id, memberTabKey }) => [id, memberTabKey]) : null]),
    drop: handleWorkspaceDrop,
    onUnavailable: reportUnavailableResource,
  });

  const handleReorderVisualTabs = useCallback(
    (fromId: number, toGapIndex: number, visibleIds: number[]) => {
      const currentTabs = tabsRef.current;
      const source = currentTabs.find((tab) => tab.id === fromId);
      if (!source) return;
      const state = useSpaces.getState();
      const owner = state.viewSpaces.find((space) =>
        space.memberOrder.includes(source.tabKey),
      );

      if (owner?.presentation === "expanded") {
        const memberIds = visibleIds.filter((id) => {
          const tab = currentTabs.find((candidate) => candidate.id === id);
          return tab ? owner.memberOrder.includes(tab.tabKey) : false;
        });
        const sourceIndex = memberIds.indexOf(fromId);
        const firstIndex = visibleIds.indexOf(memberIds[0]);
        const lastIndex = visibleIds.indexOf(memberIds[memberIds.length - 1]);
        if (
          sourceIndex < 0 ||
          firstIndex < 0 ||
          lastIndex < 0 ||
          toGapIndex < firstIndex ||
          toGapIndex > lastIndex + 1
        ) {
          return;
        }
        const nextMemberIds = [...memberIds];
        nextMemberIds.splice(sourceIndex, 1);
        const sourceVisualIndex = visibleIds.indexOf(fromId);
        const visualOffset = toGapIndex > sourceVisualIndex ? 1 : 0;
        const targetVisualIndex = toGapIndex - visualOffset;
        const targetMemberIndex = visibleIds
          .slice(0, targetVisualIndex)
          .filter((id) => memberIds.includes(id)).length;
        nextMemberIds.splice(targetMemberIndex, 0, fromId);
        state.reorderViewSpaceMembers(
          owner.id,
          nextMemberIds.flatMap((id) => {
            const tab = currentTabs.find((candidate) => candidate.id === id);
            return tab ? [tab.tabKey] : [];
          }),
        );
        return;
      }

      state.reorderStandaloneTabByGap(
        source.tabKey,
        toGapIndex,
        visibleIds.flatMap((id) => {
          const tab = currentTabs.find((candidate) => candidate.id === id);
          return tab ? [tab.tabKey] : [];
        }),
      );
    },
    [],
  );

  const spaceSwitcher = (
    <SpaceSwitcher
      open={switcherOpen}
      onOpenChange={setSwitcherOpen}
      tabs={tabs}
      onNewSpace={() => void handleNewSpace()}
      onOpenSpace={handleOpenSpaceFromMenu}
      onDeleteSpace={handleDeleteSpace}
      viewSpaces={viewSpaces}
      activeStripItem={activeStripItem}
      onDeleteViewSpace={handleDeleteSpace}
      onToggleViewSpace={handleToggleViewSpace}
      onExtractTabFromSpace={handleExtractTabFromSpace}
      onMoveTabToViewSpace={handleMoveTabToViewSpace}
      onNewTabInSpace={handleNewTabInSpace}
      onJumpTab={jumpToTab}
      onCloseTab={handleClose}
      onMoveTabToSpace={handleMoveTab}
      onReorderTab={handleReorderTab}
      onWorkspaceDrop={handleWorkspaceDrop}
      onReorderSpaces={(ids) => useSpaces.getState().reorder(ids)}
    />
  );

  const handleSelectTabFromLaunchpad = useCallback(
    (tab: Tab) => {
      const pending = pendingSpaceSlotRef.current;
      if (pending) {
        pendingSpaceSlotRef.current = null;
        assignTabToViewSlot(pending.viewSpaceId, pending.slotId, tab.id);
        setActiveTabsLaunchpadOpen(false);
        return;
      }
      jumpToTab(tab.id);
    },
    [assignTabToViewSlot, jumpToTab],
  );

  const captureEditorLocation =
    useCallback((): EditorNavigationLocation | null => {
      const id = activeIdRef.current;
      const tab = tabsRef.current.find((candidate) => candidate.id === id);
      if (tab?.kind !== "editor") return null;
      const position = editorRefs.current.get(id)?.getLocation();
      if (!position) return null;
      return {
        spaceId: tab.spaceId,
        path: tab.path,
        line: position.line,
        column: position.column,
      };
    }, []);

  const syncNavigationAvailability = useCallback(() => {
    const state = navigationHistoryRef.current;
    setNavigationAvailability((previous) =>
      previous.canGoBack === state.canGoBack &&
      previous.canGoForward === state.canGoForward
        ? previous
        : {
            canGoBack: state.canGoBack,
            canGoForward: state.canGoForward,
          },
    );
  }, []);

  useEffect(() => {
    let cancelled = false;
    void loadNavigationHistory()
      .then((state) => {
        if (cancelled) return;
        navigationHistoryRef.current = state;
        syncNavigationAvailability();
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [syncNavigationAvailability]);

  const applyEditorLocation = useCallback(
    (
      target: EditorNavigationLocation,
      options: { pin: boolean; matchLength: number; focus: boolean },
    ) => {
      if (useSpaces.getState().activeId !== target.spaceId) {
        useSpaces.getState().setActive(target.spaceId);
      }
      const id = openFileTab(target.path, options.pin, {
        spaceId: target.spaceId,
        activate: true,
      });
      const handle = editorRefs.current.get(id);
      if (handle) {
        handle.gotoLocation(target.line, target.column, options.matchLength, {
          focus: options.focus,
        });
      } else {
        pendingEditorNavigation.current.set(id, {
          line: target.line,
          column: target.column,
          matchLength: options.matchLength,
          focus: options.focus,
        });
      }
    },
    [openFileTab],
  );

  const openContentHit = useCallback(
    (path: string, line: number, column = 1, matchLength = 0, pin = true) => {
      const destination: EditorNavigationLocation = {
        spaceId: activeSpaceIdRef.current ?? DEFAULT_SPACE_ID,
        path,
        line,
        column,
      };
      const origin = captureEditorLocation();
      if (origin) {
        navigationHistoryRef.current = recordNavigation(
          navigationHistoryRef.current,
          origin,
          destination,
        );
        syncNavigationAvailability();
        void saveNavigationHistory(navigationHistoryRef.current).catch(
          () => {},
        );
      }
      applyEditorLocation(destination, { pin, matchLength, focus: true });
    },
    [applyEditorLocation, captureEditorLocation, syncNavigationAvailability],
  );

  const navigateEditorHistory = useCallback(
    (direction: "back" | "forward") => {
      const step = navigateHistory(navigationHistoryRef.current, direction);
      if (!step.target) return;
      navigationHistoryRef.current = step.state;
      syncNavigationAvailability();
      void saveNavigationHistory(navigationHistoryRef.current).catch(() => {});
      applyEditorLocation(step.target, {
        pin: true,
        matchLength: 0,
        focus: true,
      });
    },
    [applyEditorLocation, syncNavigationAvailability],
  );
  navigationActionRef.current = navigateEditorHistory;
  const navigateEditorBack = useCallback(
    () => navigateEditorHistory("back"),
    [navigateEditorHistory],
  );
  const navigateEditorForward = useCallback(
    () => navigateEditorHistory("forward"),
    [navigateEditorHistory],
  );

  const openOutlineSymbol = useCallback(
    (symbol: IdeSymbol) => {
      openContentHit(symbol.path, symbol.line, symbol.column, 0, true);
    },
    [openContentHit],
  );
  const openProblem = useCallback(
    (problem: IdeProblem) => {
      const matchLength =
        problem.line === problem.endLine
          ? Math.max(0, problem.endColumn - problem.column)
          : 0;
      openContentHit(
        problem.path,
        problem.line,
        problem.column,
        matchLength,
        true,
      );
    },
    [openContentHit],
  );
  const openDapLocation = useCallback(
    (path: string, line: number, column: number) => {
      openContentHit(path, line, column, 0, true);
    },
    [openContentHit],
  );
  const openQuickOpenFile = useCallback(
    (path: string, pin: boolean) => {
      if (isMarkdownPath(path)) newMarkdownTab(path);
      else openContentHit(path, 1, 1, 0, pin);
    },
    [newMarkdownTab, openContentHit],
  );
  const openWorkspaceSearchHit = useCallback(
    (hit: WorkspaceSearchHit, pin: boolean) => {
      openContentHit(hit.path, hit.line, hit.column, hit.matchLength, pin);
    },
    [openContentHit],
  );

  const openControlFile = useCallback(
    ({ paths, line, focus, spaceId }: LaunchRequest & { spaceId: string }) => {
      const path = paths[0];
      if (!path) return null;
      const shouldFocus = focus ?? true;
      const existing = tabsRef.current.find(
        (tab) =>
          (tab.kind === "editor" || tab.kind === "markdown") &&
          launchPathKey(tab.path) === launchPathKey(path),
      );
      if (existing) {
        if (shouldFocus) {
          useSpaces.getState().setActive(existing.spaceId);
          useSpaces.getState().focusVisualMember(existing.tabKey);
          setActiveId(existing.id);
        }
        return existing.id;
      }
      if (shouldFocus && useSpaces.getState().activeId !== spaceId) {
        useSpaces.getState().setActive(spaceId);
      }
      const id = openFileTab(path, true, {
        spaceId,
        activate: shouldFocus,
      });
      const editor = editorRefs.current.get(id);
      if (line !== undefined) {
        if (editor) editor.gotoLine(line, { focus: shouldFocus });
        else
          pendingEditorNavigation.current.set(id, {
            line,
            focus: shouldFocus,
          });
      } else if (shouldFocus) {
        if (editor) editor.focus();
        else pendingEditorNavigation.current.set(id, { focus: true });
      }
      return id;
    },
    [openFileTab, setActiveId],
  );

  const handleNewHarness = useCallback(
    async (params: {
      harness?: string;
      cwd?: string;
      prompt?: string;
      model?: string;
      runtimeMode?: string;
      spaceId?: string;
    }) => {
      const { HARNESSES, RUNTIME_MODES, DEFAULT_RUNTIME_MODE, newSession } =
        await import("@/modules/harness/lib/session");
      const { cacheSession } = await import(
        "@/modules/harness/lib/sessionStore"
      );
      const harnessId =
        params.harness &&
        (HARNESSES as readonly string[]).includes(params.harness)
          ? (params.harness as import("@/modules/harness/lib/session").HarnessId)
          : "claude";
      const resolvedCwd =
        params.cwd || launchCwd || activeTerminalTab?.cwd || "~";
      const runtimeMode =
        params.runtimeMode &&
        (RUNTIME_MODES as readonly string[]).includes(params.runtimeMode)
          ? (params.runtimeMode as import("@/modules/harness/lib/session").RuntimeMode)
          : DEFAULT_RUNTIME_MODE;
      const session = newSession(
        harnessId,
        resolvedCwd,
        params.model,
        runtimeMode,
      );
      if (params.prompt) {
        session.composerSeed = params.prompt;
      }
      cacheSession(session);
      const targetSpace =
        params.spaceId || activeSpaceIdRef.current || DEFAULT_SPACE_ID;
      const tabId = newHarnessTab(targetSpace, resolvedCwd, session.id);
      return { sessionId: session.id, tabId };
    },
    [launchCwd, activeTerminalTab?.cwd, newHarnessTab, activeSpaceIdRef],
  );

  useControlBridge({
    ready: spacesHydrated && launchCwdResolved,
    tabsRef,
    activeTabIdRef: activeIdRef,
    activeSpaceIdRef,
    onOpen: openControlFile,
    onNewHarness: handleNewHarness,
    onNewHarnessTab: newHarnessTab,
    onCloseTab: closeTab,
  });

  useCompanionPairingPrompt();

  useEffect(() => {
    setLspNavigator({ openFile: openContentHit });
    return () => setLspNavigator(null);
  }, [openContentHit]);

  useAiLiveBridge({
    setLive,
    activeId: effectiveActiveId,
    tabs,
    explorerRoot,
    explorerWorkspace: activeExplorerWorkspaceEnv,
    launchCwd,
    home,
    openPreviewTab,
    newAgentTab,
    terminalRefs,
    editorRefs,
  });

  const terminalCommand = useSurfaceTerminalCommand(activeTab);
  const toolkitTarget = activeTab
    ? tabDirectoryTarget(activeTab, { root: activeCwd, env: activeTabWorkspaceEnv })
    : null;
  const openToolkitFile = useCallback((path: string, workspace: WorkspaceEnv) =>
    openFileTab(path, true, { workspaceEnv: workspace }), [openFileTab]);
  const handleRunTerminalCommand = terminalCommand.run;
  const terminalCommandDisabledReason = terminalCommand.disabledReason
    ? t(terminalCommand.disabledReason) : undefined;

  const launcherContext = useMemo<LauncherActionContext>(
    () =>
      ({
        aiAvailable: hasComposer,
        tabs,
        activeId: effectiveActiveId,
        searchTarget,
        explorerRoot,
        home,
        openNewTab,
        openNewBlock: openNewBlockTab,
        openNewPrivate: openNewPrivateTab,
        openSerialConnect: () => setSerialDialogOpen(true),
        openConnections: openConnectionsLaunchpad,
        openSshConnect: () => setNewSshDialogOpen(true),
        openRdpConnect: () => newRdpTab(),
        openGuestConnect: () => setGuestConnectOpen(true),
        openNewEditor,
        openFileFromDisk: pickAndOpenFile,
        openQuickOpen,
        openWorkspaceSearch,
        openOutline,
        openProblems,
        revealActiveFileInExplorer,
        openRunDebug,
        navigateBack: navigateEditorBack,
        navigateForward: navigateEditorForward,
        canNavigateBack: navigationAvailability.canGoBack,
        canNavigateForward: navigationAvailability.canGoForward,
        openNewPreview: previewCommand.run,
        previewDisabledReason,
        openNewApiClient: () => newApiClientTab(),
        openNewHarness,
        openNewHarnessInWorktree: () => void openNewHarnessInWorktree(),
        openTeamBoard: () => handleOpenTeamBoard(),
        openBroadcastToAgents: () => setBroadcastToAgentsOpen(true),
        openAgentFeed: () => openTeamFor("communications"),
        openActiveTabs: openActiveTabsLaunchpad,
        openGitGraph: openGitGraphFromContext,
        openGitClone: () => setGitCloneModalOpen(true),
        toggleSourceControl,
        closeActiveTabOrPane: handleCloseTabOrPane,
        reopenClosedEditor,
        toggleLockTab: handleToggleLockTab,
        splitPaneRight: () => splitActivePaneInActiveTab("row"),
        splitPaneDown: () => splitActivePaneInActiveTab("col"),
        focusSearch: () => {
          if (activeEditorHandle) activeEditorHandle.openSearch();
          else searchInlineRef.current?.focus();
        },
        focusExplorerSearch: () => {
          openSidebarView("explorer");
          requestAnimationFrame(() => explorerRef.current?.focusSearch());
        },
        toggleSidebar,
        toggleHiddenFiles,
        zoomIn,
        zoomOut,
        zoomReset,
        toggleAi: togglePanelAndFocus,
        askAiSelection: onAskFromSelection,
        openSettings: () => void openSettingsWindow(),
        openKeyboardShortcuts: () => void openSettingsWindow("shortcuts"),
        openOnboarding: () => setOnboardingOpen(true),
        spaces,
        activeSpaceId,
        activeViewSpacePresentation:
          activeContextViewSpace?.presentation ?? null,
        openSpacesOverview: () => setSwitcherOpen(true),
        newSpace: handleNewSpace,
        switchSpace: (id) => useSpaces.getState().setActive(id),
        focusNextSpaceSlot: () => focusSpaceSlot(1),
        focusPreviousSpaceSlot: () => focusSpaceSlot(-1),
        toggleFocusedSpaceView,
        extractFocusedSpaceMember,
        moveFocusedSpaceMember,
        closeFocusedSpaceMember,
        editorActions: activeEditorHandle
          ? {
              openSearch: activeEditorHandle.openSearch,
              openGotoLine: activeEditorHandle.openGotoLine,
              formatDocument: activeEditorHandle.formatDocument,
              triggerInlineAi: activeEditorHandle.triggerInlineAi,
              triggerQuickFix: activeEditorHandle.triggerQuickFix,
              triggerSignatureHelp: activeEditorHandle.triggerSignatureHelp,
              triggerLspNavigation: activeEditorHandle.triggerLspNavigation,
              triggerLspPeek: activeEditorHandle.triggerLspPeek,
              triggerAiComplete: activeEditorHandle.triggerAiComplete,
              triggerCodeComplete: activeEditorHandle.triggerCodeComplete,
              runEditCommand: activeEditorHandle.runEditCommand,
              runInlineSuggestionCommand:
                activeEditorHandle.runInlineSuggestionCommand,
              splitGroup: (direction) =>
                editorGroupHandleRef.current?.split(direction),
              closeGroup: () => editorGroupHandleRef.current?.closeActive(),
              focusGroup: (delta) =>
                editorGroupHandleRef.current?.focusNext(delta),
            }
          : null,
      }) satisfies LauncherActionContext,
    [
      tabs,
      hasComposer,
      effectiveActiveId,
      searchTarget,
      explorerRoot,
      home,
      openNewTab,
      openNewBlockTab,
      openNewPrivateTab,
      openConnectionsLaunchpad,
      openNewEditor,
      openNewHarness,
      openNewHarnessInWorktree,
      handleOpenTeamBoard,
      pickAndOpenFile,
      openQuickOpen,
      openWorkspaceSearch,
      openOutline,
      openProblems,
      revealActiveFileInExplorer,
      openRunDebug,
      navigateEditorBack,
      navigateEditorForward,
      navigationAvailability,
      previewCommand.run,
      previewDisabledReason,
      openActiveTabsLaunchpad,
      openGitGraphFromContext,
      toggleSourceControl,
      handleCloseTabOrPane,
      reopenClosedEditor,
      handleToggleLockTab,
      splitActivePaneInActiveTab,
      activeEditorHandle,
      openSidebarView,
      toggleSidebar,
      toggleHiddenFiles,
      togglePanelAndFocus,
      onAskFromSelection,
      spaces,
      activeSpaceId,
      activeContextViewSpace,
      handleNewSpace,
      focusSpaceSlot,
      toggleFocusedSpaceView,
      extractFocusedSpaceMember,
      moveFocusedSpaceMember,
      closeFocusedSpaceMember,
      newRdpTab,
    ],
  );

  const commandItems = useMemo(
    () => createCommandItems(launcherContext),
    [launcherContext],
  );

  const launcherItems = useMemo(
    () => createLauncherItems(launcherContext),
    [launcherContext],
  );

  const gitReviewConfig = useMemo(
    () => ({
      sourceControl,
      dirtyPaths: workspaceSearchDirtyPaths,
      onOpenDiff: openGitDiffTab,
    }),
    [sourceControl, workspaceSearchDirtyPaths, openGitDiffTab],
  );

  const renderedProjectPicker = projectPickerRef.current;
  const shell = (
    <ThemeProvider>
      <TooltipProvider>
        <div className="relative flex h-full w-full flex-col overflow-hidden bg-frame text-foreground">
          {!zenMode && (
            <Header
              tabs={tabs}
              activeId={effectiveActiveId}
              onSelect={jumpToTab}
              onNew={openNewTab}
              onNewShell={openNewShellTab}
              onNewWsl={openNewWslTab}
              onNewBlock={openNewBlockTab}
              onNewPrivate={openNewPrivateTab}
              onNewPreview={previewCommand.run}
              previewDisabledReason={previewDisabledReason}
              onNewBrowser={openNewBrowser}
              onOpenPreviewSplit={openPreviewSplit}
              onOpenGitGraphSplit={openGitGraphSplit}
              onOpenEditorSplit={openEditorSplit}
              onNewEditor={openNewEditor}
              onNewApiClient={() => newApiClientTab()}
              onNewHarness={openNewHarness}
              hideHarnessControl
              onNewRdp={(opts) => newRdpTab(opts)}
              onConnectRemote={() => setGuestConnectOpen(true)}
              onShareTerminal={handleShareTerminal}
              onOpenFile={pickAndOpenFile}
              onOpenFolder={pickAndOpenFolder}
              onNewGitGraph={openGitGraphFromContext}
              onLaunchAgents={launchAgentGroup}
              onClose={handleClose}
              onCloseTabsToRight={handleCloseTabsToRight}
              onCloseOtherTabs={handleCloseOtherTabs}
              onDuplicate={handleDuplicateTab}
              onSplitRight={(id) => splitActivePaneInActiveTab("row", id)}
              onSplitDown={(id) => splitActivePaneInActiveTab("col", id)}
              onReconnectTab={handleReconnectTab}
              onRename={handleRenameTab}
              onReorder={reorderTabByGap}
              onToggleTabStyle={toggleTabStyle}
              tabStyle={tabStyle}
              hideTabStyleToggle={panelOpen}
              onOpenCommandPalette={openCommandPalette}
              onActivateAgent={onActivateAgent}
              onActivateLocalAgent={onActivateLocalAgent}
              onOpenDiff={openGitDiffTab}
              spaceSwitcher={spaceSwitcher}
              onOverrideLanguage={setOverrideLanguage}
              onSetColor={handleSetTabColor}
              onSetIcon={handleSetTabIcon}
              onToggleLock={handleToggleLockTab}
              onToggleBlocks={handleToggleTabBlocks}
              stripEntries={stripEntries}
              viewSpaces={viewSpaces}
              activeStripItem={activeStripItem}
              onSelectSpace={handleSelectViewSpace}
              onExpandSpace={handleExpandViewSpace}
              onRenameSpace={handleRenameViewSpace}
              onSetSpaceColor={handleSetViewSpaceColor}
              onReorderVisual={handleReorderVisualTabs}
              onWorkspaceDrop={handleWorkspaceDrop}
              onRevealInExplorer={handleRevealInExplorer}
              onPin={(id) => {
                const tab = tabs.find((t) => t.id === id);
                if (tab && (tab.kind === "editor" || tab.kind === "git-diff")) {
                  pinTab(id);
                }
              }}
              onCardDrop={handleCardDropOnTab}
              onOpenTeamBoard={handleOpenTeamBoard}
            />
          )}

          <main className="zoom-content flex min-h-0 flex-1 flex-col">
            <WorkspaceDragLiveRegion viewSpaces={viewSpaces} tabs={tabs} />
            <div className="flex min-h-0 min-w-0 flex-1">
              <SidebarRail
                activeView={sidebarCollapsed || focusMode ? null : sidebarView}
                harnessActive={activeTab?.kind === "harness"}
                onSelectView={handleSidebarViewSelect}
                changedCount={sourceControl.changedCount}
                workspaceRoot={quickOpenRoot}
                header={
                  <HarnessRailButton
                    active={activeTab?.kind === "harness"}
                    onOpen={openNewHarness}
                    onPreload={preloadHarnessApp}
                  />
                }
                footer={<ConsoleUptimeWidget cwd={activeCwd} variant="rail" />}
              />
            <ResizablePanelGroup
              orientation="horizontal"
              className="min-h-0 flex-1"
              onLayoutChanged={(_, { isUserInteraction }) => {
                try {
                  const leftWidth =
                    sidebarRef.current?.getSize()?.inPixels ?? 0;
                  if (leftWidth > 0) {
                    persistSidebarWidth(leftWidth, isUserInteraction);
                  }
                  const rightWidth =
                    verticalTabsPanelRef.current?.getSize()?.inPixels ?? 0;
                  if (rightWidth > 0 && isUserInteraction) {
                    persistRightPanelWidth(rightWidth);
                  }
                } catch {
                  // Ignore layout calculation jitter during rapid panel unmount/mount
                }
              }}
            >
              <ResizablePanel
                id="sidebar"
                panelRef={sidebarRef}
                groupResizeBehavior="preserve-pixel-size"
                defaultSize={
                  initialSidebarCollapsed
                    ? "0px"
                    : `${sidebarWidthRef.current}px`
                }
                minSize={`${SIDEBAR_MIN_WIDTH}px`}
                maxSize={`${SIDEBAR_MAX_WIDTH}px`}
                collapsible
                collapsedSize={0}
                onResize={(size) => {
                  persistSidebarCollapsed(size.inPixels <= 0);
                }}
              >
                <div className="h-full min-h-0 border-r border-border/30" inert={focusMode || undefined} aria-hidden={focusMode || undefined}>
                  <div className="voktty-pane flex h-full min-h-0 flex-col">
                    <div className="min-h-0 flex-1 voktty-panel-in">
                      {sidebarView === "explorer" ? (
                        <FileExplorer
                          ref={explorerRef}
                          rootPath={effectiveExplorerRoot}
                          navigationKey={`${activeSpaceId ?? DEFAULT_SPACE_ID}:${explorerNavigationScopeKey(activeExplorerWorkspaceEnv)}`}
                          workspaceKey={workspaceScopeKey(
                            activeExplorerWorkspaceEnv,
                          )}
                          workspaceId={activeSpaceId ?? DEFAULT_SPACE_ID}
                          workspaceEnv={activeExplorerWorkspaceEnv}
                          onPrepareNavigationRoot={
                            handlePrepareExplorerNavigationRoot
                          }
                          onSyncToTerminal={handleSyncActiveTerminal}
                          gitStatus={
                            explorerGitDecorations ? sourceControl.status : null
                          }
                          gitWorkspaceEnv={workspaceEnv}
                          activeFilePath={explorerActiveFilePath}
                          onOpenFile={(path, pin) => {
                            const currentTab = tabsRef.current.find(
                              (t) => t.id === effectiveActiveId,
                            );
                            if (currentTab?.kind === "preview") {
                              void navigateFileInPreview(currentTab.id, path);
                              return;
                            }
                            handleOpenFile(path, pin, {
                              workspaceEnv: activeExplorerWorkspaceEnv,
                            });
                          }}
                          onOpenFileInEditor={(path, pin) =>
                            handleOpenFile(path, pin, {
                              workspaceEnv: activeExplorerWorkspaceEnv,
                            })
                          }
                          isPreviewActive={
                            tabs.find((t) => t.id === effectiveActiveId)
                              ?.kind === "preview"
                          }
                          onOpenPreview={(path) =>
                            openPreviewTab(path, {
                              filesystem: {
                                root: effectiveExplorerRoot,
                                workspace: activeExplorerWorkspaceEnv,
                              },
                            })
                          }
                          onPathRenamed={handlePathRenamed}
                          onPathDeleted={handlePathDeleted}
                          onRevealInTerminal={revealExplorerDirectoryInTerminal}
                          onOpenInSourceControl={
                            handleOpenRepositoryInSourceControl
                          }
                          onOpenGitHistory={handleOpenGitHistoryForPath}
                          onOpenBlame={setBlameTarget}
                          onAttachToAgent={handleAttachFileToAgent}
                          onWorkspaceDrop={(source, target) => {
                            void handleWorkspaceDrop(source, target);
                          }}
                          pathDropTarget={terminalPathDropTarget}
                        />
                      ) : sidebarView === "source-control" ? (
                        <SourceControlPanel
                          open
                          sourceControl={sourceControl}
                          onOpenDiff={openGitDiffTab}
                          onOpenGitGraph={openGitGraphFromContext}
                          onOpenFile={handleOpenFile}
                          onOpenProjectFile={
                            sourceControl.contextPath?.startsWith("remote://voktty-ssh-")
                              ? (path) => { handleOpenFile(path, true, { workspaceEnv: LOCAL_WORKSPACE }); }
                              : undefined
                          }
                          onNavigateToPath={revealRepositoryDirectoryInTerminal}
                          repositoryTarget={sourceControlRepositoryTarget}
                          onFollowRepositoryContext={
                            handleFollowRepositoryContext
                          }
                          dirtyPaths={workspaceSearchDirtyPaths}
                        />
                      ) : sidebarView === "outline" ? (
                        <OutlinePanel
                          active
                          editorId={
                            activeTab?.kind === "editor" ? activeTab.id : null
                          }
                          path={
                            activeTab?.kind === "editor" ? activeTab.path : null
                          }
                          handle={activeEditorHandle}
                          onNavigate={openOutlineSymbol}
                        />
                      ) : sidebarView === "problems" ? (
                        <ProblemsPanel
                          active
                          root={quickOpenRoot}
                          onNavigate={openProblem}
                        />
                      ) : sidebarView === "run-debug" ? (
                        <WorkbenchPanel
                          active
                          root={quickOpenRoot}
                          workspaceKey={workspaceScopeKey(
                            activeTabWorkspaceEnv,
                          )}
                          activeFilePath={activeFilePath}
                          onNavigate={openDapLocation}
                          initialTab={runDebugInitialTab ?? undefined}
                        />
                      ) : null}
                      {workspaceSearchMounted ? (
                        <div
                          className={cn(
                            "h-full min-h-0",
                            sidebarView !== "search" && "hidden",
                          )}
                        >
                          <WorkspaceSearchPanel
                            active={sidebarView === "search"}
                            root={quickOpenRoot}
                            workspace={activeTabWorkspaceEnv}
                            focusRequest={workspaceSearchFocusRequest}
                            dirtyPaths={workspaceSearchDirtyPaths}
                            onOpenHit={openWorkspaceSearchHit}
                          />
                        </div>
                      ) : null}
                    </div>
                  </div>
                </div>
              </ResizablePanel>
              <ResizableHandle disabled={focusMode} className={cn("w-1 rounded-full bg-transparent transition-colors duration-[var(--dur-fast)] after:w-4 hover:bg-border", focusMode && "hidden")} />
              <ResizablePanel
                id="workspace"
                groupResizeBehavior="preserve-relative-size"
                defaultSize="78%"
                minSize="30%"
              >
                <div className="h-full min-h-0">
                  <div className="voktty-pane flex h-full min-h-0 flex-col">
                    <div className="relative min-h-0 flex-1">
                      {bootError ? (
                        <div
                          className="flex h-full flex-col items-center justify-center gap-3"
                          role="alert"
                        >
                          <p>{t("feedback.somethingWentWrong")}</p>
                          <button
                            type="button"
                            className="rounded border px-3 py-1"
                            onClick={retryBoot}
                          >
                            {t("feedback.tryAgain")}
                          </button>
                        </div>
                      ) : (
                        <WorkspaceContent
                          overlay={spaceTabs.length === 0 && !activeViewSpace ? (
                            <EmptyWorkspace
                              projectName={activeSpace?.name}
                              onOpenFile={pickAndOpenFile}
                              onOpenFolder={pickAndOpenFolder}
                              onNewFile={openNewEditor}
                              onNewTerminal={openNewTab}
                              onOpenHarness={pickAndOpenProjectInHarness}
                              onDropPath={handleDroppedPath}
                            />
                          ) : null}
                        >
                          <ErrorBoundary name="Workspace">
                            <SpaceWorkspace
                              tabs={tabs}
                              activeId={effectiveActiveId}
                              activeTab={activeTab}
                              viewSpace={activeViewSpace}
                              onFocusSlot={handleFocusViewSlot}
                              onResizeSplit={handleResizeViewSplit}
                              onNewTerminalInSlot={handleNewTerminalInSlot}
                              onNewFileInSlot={handleNewFileInSlot}
                              onSelectExistingTabInSlot={
                                handleSelectExistingTabInSlot
                              }
                              onDropInSlot={handleDropInSlot}
                              viewSpaces={viewSpaces}
                              onExtractSlot={handleExtractTabFromSpace}
                              onMoveSlotToViewSpace={handleMoveTabToViewSpace}
                              onCloseSlot={handleClose}
                              onWarmTerminalTabs={booted ? warmTabs : undefined}
                              onWorkspaceDrop={handleWorkspaceDrop}
                              registerTerminalHandle={registerTerminalHandle}
                              onSearchReady={handleSearchReady}
                              onCwd={handleTerminalCwd}
                              onTitle={handleTerminalTitle}
                              onExit={handleLeafExit}
                              onFocusLeaf={handleFocusLeaf}
                              registerEditorHandle={registerEditorHandle}
                              registerEditorGroupHandle={
                                registerEditorGroupHandle
                              }
                              onActivateEditorTab={setActiveId}
                              onCreateHarnessTab={newHarnessTab}
                              onActivateHarnessTab={jumpToTab}
                              onEditorDirtyChange={handleEditorDirty}
                              onEditorCloseTab={disposeTab}
                              registerPreviewHandle={registerPreviewHandle}
                              onPreviewUrlChange={handlePreviewUrl}
                              onAiDiffAccept={(id, sessionId) =>
                                respondToApproval(id, true, sessionId)
                              }
                              onAiDiffReject={(id, sessionId) =>
                                respondToApproval(id, false, sessionId)
                              }
                              onOpenCommitFile={handleOpenCommitFileWithSplit}
                              onOpenCommitDiff={handleOpenCommitDiffWithSplit}
                              onGitHistorySearchHandle={setGitHistoryHandle}
                              onOpenCommitHistory={openCommitHistoryTab}
                              onOpenFile={(path) => handleOpenFile(path, true)}
                              onSetMarkdownView={setMarkdownView}
                              registerMarkdownHandle={registerMarkdownHandle}
                              onOpenPreview={openPreviewTab}
                              onWorkspaceEdit={handleWorkspaceEditRequest}
                              canNavigateBack={navigationAvailability.canGoBack}
                              canNavigateForward={
                                navigationAvailability.canGoForward
                              }
                              onNavigateBack={navigateEditorBack}
                              onNavigateForward={navigateEditorForward}
                              gitReview={gitReviewConfig}
                            />
                          </ErrorBoundary>
                        </WorkspaceContent>
                      )}
                    </div>

                    <WorkspaceInputBar
                      isBlockTab={isBlockTab}
                      isTerminalTab={isTerminalTab}
                      activeLeafId={activeLeafId}
                      cwd={activeCwd}
                      home={home}
                      hasComposer={hasComposer}
                      panelOpen={panelOpen}
                      miniOpen={miniOpen && !miniCollapsed}
                      keysLoaded={keysLoaded}
                      onConnect={() => void openSettingsWindow("models")}
                    />
                  </div>
                </div>
              </ResizablePanel>
              <ResizableHandle className="w-1 rounded-full bg-transparent transition-colors duration-[var(--dur-fast)] after:w-4 hover:bg-border" />
              <ResizablePanel
                id="verticalTabs"
                panelRef={verticalTabsPanelRef}
                groupResizeBehavior="preserve-pixel-size"
                defaultSize={
                  panelOpen ||
                  (tabStyle === "vertical" && !verticalTabsCollapsed)
                    ? `${rightPanelWidthRef.current}px`
                    : "0px"
                }
                minSize={`${RIGHT_PANEL_MIN_WIDTH}px`}
                maxSize={`${RIGHT_PANEL_MAX_WIDTH}px`}
                collapsible
                collapsedSize={0}
                onResize={(size) => {
                  setVerticalTabsCollapsed(size.inPixels <= 0);
                }}
              >
                <div className="h-full min-h-0 border-l border-border/30">
                  <div className="voktty-pane flex h-full min-h-0 flex-col">
                    <div className="relative h-full min-h-0">
                      <div
                        className={cn(
                          "h-full min-h-0",
                          panelOpen ? "hidden" : "block",
                        )}
                      >
                        <VerticalTabBar
                          tabs={tabs}
                          activeId={effectiveActiveId}
                          onSelect={jumpToTab}
                          onClose={handleClose}
                          onCloseTabsToRight={handleCloseTabsToRight}
                          onCloseOtherTabs={handleCloseOtherTabs}
                          onDuplicate={handleDuplicateTab}
                          onSplitRight={(id) =>
                            splitActivePaneInActiveTab("row", id)
                          }
                          onSplitDown={(id) =>
                            splitActivePaneInActiveTab("col", id)
                          }
                          onOpenPreviewSplit={openPreviewSplit}
                          onOpenGitGraphSplit={openGitGraphSplit}
                          onOpenEditorSplit={openEditorSplit}
                          onReconnectTab={handleReconnectTab}
                          onPin={(id) => {
                            const tab = tabs.find((t) => t.id === id);
                            if (
                              tab &&
                              (tab.kind === "editor" || tab.kind === "git-diff")
                            ) {
                              pinTab(id);
                            }
                          }}
                          onRename={handleRenameTab}
                          onReorder={reorderTabByGap}
                          onSetColor={handleSetTabColor}
                          onToggleLock={handleToggleLockTab}
                          onToggleBlocks={handleToggleTabBlocks}
                          stripEntries={stripEntries}
                          viewSpaces={viewSpaces}
                          activeStripItem={activeStripItem}
                          onSelectSpace={handleSelectViewSpace}
                          onExpandSpace={handleExpandViewSpace}
                          onRenameSpace={handleRenameViewSpace}
                          onSetSpaceColor={handleSetViewSpaceColor}
                          onReorderVisual={handleReorderVisualTabs}
                          onWorkspaceDrop={handleWorkspaceDrop}
                          onNew={openNewTab}
                          onNewShell={openNewShellTab}
                          onNewWsl={openNewWslTab}
                          onNewBlock={openNewBlockTab}
                          onNewPrivate={openNewPrivateTab}
                          onNewPreview={previewCommand.run}
                          previewDisabledReason={previewDisabledReason}
                          onNewBrowser={openNewBrowser}
                          onNewEditor={openNewEditor}
                          onNewRdp={(opts) => newRdpTab(opts)}
                          onConnectRemote={() => setGuestConnectOpen(true)}
                          onShareTerminal={handleShareTerminal}
                          onOpenFile={pickAndOpenFile}
                          onOpenFolder={pickAndOpenFolder}
                          onNewGitGraph={openGitGraphFromContext}
                          onLaunchAgents={launchAgentGroup}
                          onRevealInExplorer={handleRevealInExplorer}
                          onCardDrop={handleCardDropOnTab}
                          onOpenTeamBoard={handleOpenTeamBoard}
                        />
                      </div>
                      {aiSidebarMounted && hasComposer && (
                        <div
                          className={cn(
                            "h-full min-h-0",
                            panelOpen ? "block" : "hidden",
                          )}
                        >
                          <ErrorBoundary name="AI Panel">
                            <AiSidebarPanel
                              onClose={closePanel}
                              composer={
                                <WorkspaceInputBar
                                  isBlockTab={isBlockTab}
                                  isTerminalTab={isTerminalTab}
                                  activeLeafId={activeLeafId}
                                  cwd={activeCwd}
                                  home={home}
                                  hasComposer={hasComposer}
                                  panelOpen
                                  miniOpen={miniOpen}
                                  keysLoaded={keysLoaded}
                                  onConnect={() =>
                                    void openSettingsWindow("models")
                                  }
                                  placement="sidebar"
                                />
                              }
                            />
                          </ErrorBoundary>
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              </ResizablePanel>
            </ResizablePanelGroup>
            </div>
          </main>

          {!zenMode && (
            <StatusBar
              cwd={activeCwd}
              filePath={activeFilePath}
              home={home}
              onCd={handleStatusBarCd}
              onWorkspaceChange={handleWorkspaceChange}
              onConnectSsh={handleConnectSsh}
              onConnectDocker={handleConnectDocker}
              onConnectRdp={(conn) =>
                newRdpTab({
                  host: conn.host,
                  port: conn.port,
                  username: conn.username,
                  domain: conn.domain,
                  autoConnect: true,
                })
              }
              onNewSsh={() => setNewSshDialogOpen(true)}
              onNewRdp={() => newRdpTab()}
              onNewSerial={() => setSerialDialogOpen(true)}
              activeWorkspaceEnv={activeTabWorkspaceEnv}
              activeLeafId={activeTerminalTab?.activeLeafId}
              activeEditorId={
                activeTab?.kind === "editor" ? activeTab.id : null
              }
              onEditorGotoLine={() => activeEditorHandle?.openGotoLine()}
              onToggleAi={togglePanelAndFocus}
              onOpenAi={togglePanelAndFocus}
              onOpenSettings={() => void openSettingsWindow()}
              onOpenAutomations={handleOpenAutomations}
              onOpenAgentFeed={(origin, item) =>
                openTeamFor(item ? "communications" : "board", origin, item)
              }
              onRunCommand={handleRunTerminalCommand}
              runCommandDisabledReason={terminalCommandDisabledReason}
              toolkitTarget={toolkitTarget}
              toolkitSourceKey={activeTab?.tabKey}
              onOpenToolkitFile={openToolkitFile}
              onOpenFile={(path) => openFileTab(path, true)}
              onOpenDevServer={openDevServerPreview}
              onOpenPreview={openPreviewTab}
              searchTarget={searchTarget}
              searchRef={searchInlineRef}
              hasComposer={hasComposer}
              privateActive={
                activeTab?.kind === "terminal" && activeTab.private === true
              }
              tabs={tabs}
              onActivateAgent={onActivateAgent}
            />
          )}

          <Suspense fallback={null}>
            <LazyHarnessNotch />
          </Suspense>
          <WindowVibrancyBridge />
          <KanbanAgentBridge />

          {hasComposer ? (
            <AgentNotificationsBridge
              tabs={tabs}
              activeId={effectiveActiveId}
              onActivate={onActivateAgent}
            />
          ) : null}
          <Toaster position="bottom-right" />
          <CompanionPairingModal />
          <TransferQueuePanel onDecide={decideTransferConflict} />

          {hasComposer && activeAgentSessionId ? (
            <>
              <AgentRunBridge
                openAiDiffTab={openAiDiffTab}
                closeAiDiffTab={closeAiDiffTab}
              />
              <LocalAgentNotificationsBridge />
            </>
          ) : null}

          {hasComposer && miniPresence.mounted ? (
            <AiMiniWindow
              state={miniPresence.state}
              composer={
                <WorkspaceInputBar
                  isBlockTab={isBlockTab}
                  isTerminalTab={isTerminalTab}
                  activeLeafId={activeLeafId}
                  cwd={activeCwd}
                  home={home}
                  hasComposer={hasComposer}
                  panelOpen={false}
                  miniOpen={miniOpen}
                  keysLoaded={keysLoaded}
                  onConnect={() => void openSettingsWindow("models")}
                  placement="mini"
                />
              }
            />
          ) : null}

          {hasComposer && askPresence.mounted ? (
            <SelectionAskAi
              state={askPresence.state}
              x={askPopup?.x ?? 0}
              y={askPopup?.y ?? 0}
              top={askPopup?.top}
              bottom={askPopup?.bottom}
              onAsk={onAskFromSelection}
              onEdit={
                activeTab?.kind === "editor" ? editFromSelection : undefined
              }
              onDismiss={() => setAskPopup(null)}
            />
          ) : null}

          {switcherState && (
            <TabSwitcherHud tabs={tabs} state={switcherState} />
          )}

          <ToolLauncher items={launcherItems} />

          <CommandPalette
            open={commandPaletteOpen}
            onOpenChange={setCommandPaletteOpen}
            initialMode={commandPaletteMode}
            commandItems={commandItems}
            workspaceRoot={explorerRoot}
            onOpenContentHit={openContentHit}
            insertCommand={isTerminalTab ? handleRunTerminalCommand : null}
          />

          <QuickOpenDialog
            open={quickOpenOpen}
            onOpenChange={setQuickOpenOpen}
            workspaceRoot={quickOpenRoot}
            workspace={activeTabWorkspaceEnv}
            onOpenFile={openQuickOpenFile}
          />

          <WorkspaceTextEditDialog
            request={workspaceEditContext?.request ?? null}
            workspace={workspaceEditContext?.workspace ?? LOCAL_WORKSPACE}
            dirtyPaths={workspaceSearchDirtyPaths}
            onClose={() => setWorkspaceEditContext(null)}
          />

          <ActiveTabsLaunchpad
            open={activeTabsLaunchpadOpen}
            onOpenChange={(open) => {
              setActiveTabsLaunchpadOpen(open);
              if (!open) pendingSpaceSlotRef.current = null;
            }}
            tabs={tabs}
            activeTabId={effectiveActiveId}
            activeSpaceId={activeSpaceId}
            spaces={spaces}
            onSelectTab={handleSelectTabFromLaunchpad}
            onCloseTab={handleClose}
          />

          <ConnectionsLaunchpad
            open={connectionsLaunchpadOpen}
            onOpenChange={setConnectionsLaunchpadOpen}
            tabs={tabs}
            activeTabId={effectiveActiveId}
            onSelectTab={(tab) => jumpToTab(tab.id)}
            onConnectSsh={(connection) => void handleConnectSsh(connection)}
            onNewSsh={() => setNewSshDialogOpen(true)}
            onNewWsl={openNewWslTab}
            onConnectDocker={(connection) =>
              void handleConnectDocker(connection)
            }
            onConnectRdp={(connection) =>
              newRdpTab({
                host: connection.host,
                port: connection.port,
                username: connection.username,
                domain: connection.domain,
                autoConnect: true,
              })
            }
            onNewRdp={() => newRdpTab()}
            onNewSerial={() => setSerialDialogOpen(true)}
            onConnectGuest={() => setGuestConnectOpen(true)}
          />

          <NewEditorDialog
            open={editorSplit.request !== null}
            rootPath={editorSplit.request?.target.path ?? null}
            workspace={editorSplit.request?.target.workspace}
            requestKey={editorSplit.request}
            isCurrent={() => editorSplit.request?.current() ?? false}
            onCreated={(path) => editorSplit.request?.complete(path)}
            onOpenChange={(open) => {
              if (!open && editorSplit.request) editorSplit.close(editorSplit.request);
            }}
          />

          <NewEditorDialog
            open={newEditorOpen}
            onOpenChange={(open) => {
              setNewEditorOpen(open);
              if (!open) {
                pendingSpaceSlotRef.current = null;
                pendingAdaptiveViewSpaceRef.current = null;
              }
            }}
            rootPath={explorerRoot ?? home}
            workspace={activeExplorerWorkspaceEnv}
            onCreated={(path, createdWorkspace) => {
              const id = openFileTab(path, true, { workspaceEnv: createdWorkspace });
              const pending = pendingSpaceSlotRef.current;
              const adaptiveTarget = pendingAdaptiveViewSpaceRef.current;
              pendingSpaceSlotRef.current = null;
              pendingAdaptiveViewSpaceRef.current = null;
              if (pending) {
                window.setTimeout(() => {
                  assignTabToViewSlot(pending.viewSpaceId, pending.slotId, id);
                }, 0);
              } else if (adaptiveTarget) {
                appendCreatedTabToViewSpace(adaptiveTarget, id);
              }
            }}
          />

          <SshPromptDialog />
          <SshConnectionDialog
            open={newSshDialogOpen}
            onOpenChange={setNewSshDialogOpen}
            onSaved={(conn, autoConnect) => {
              if (autoConnect) handleConnectSsh(conn);
            }}
          />

          <SshSessionPickerModal
            open={sessionPickerOpen}
            onOpenChange={setSessionPickerOpen}
            connection={sessionPickerConn}
            probe={sessionPickerProbe}
            onCancel={() => {
              if (renderedProjectPicker)
                cancelProjectPicker(renderedProjectPicker.owner);
            }}
            onSelect={(action, sessionName) => {
              if (projectPickerRef.current !== renderedProjectPicker) return;
              if (renderedProjectPicker) {
                projectPickerRef.current = null;
                renderedProjectPicker.resolve({ action, sessionName });
                return;
              }
              if (!sessionPickerConn) return;
              const modifiedConn: SshConnection = {
                ...sessionPickerConn,
                multiplexerMode:
                  action === "none"
                    ? "none"
                    : sessionPickerConn.multiplexerMode || "auto",
                activeMultiplexerSession: sessionName,
                multiplexerAction: action === "none" ? undefined : action,
              };
              void startSshConnection(modifiedConn);
            }}
          />

          <SerialConnectModal
            open={serialDialogOpen}
            onOpenChange={setSerialDialogOpen}
            onConnect={handleConnectSerial}
          />
          <GuestConnectDialog
            open={guestConnectOpen}
            onOpenChange={setGuestConnectOpen}
            onConnect={handleConnectGuest}
          />
          <HostShareDialog
            open={hostShareOpen}
            target={hostShareTarget}
            onOpenChange={setHostShareOpen}
          />

          <UpdaterDialog />
          <Suspense fallback={null}>
            {settingsMounted && <LazySettingsModal />}
          </Suspense>
          <Suspense fallback={null}>
            {historyMounted && <LazyCommandHistoryModal />}
          </Suspense>
          <Suspense fallback={null}>
            {agentHistoryMounted && <LazyAgentHistoryModal />}
          </Suspense>
          <Suspense fallback={null}>
            {onboardingOpen && (
              <LazyOnboardingWizard open onOpenChange={setOnboardingOpen} />
            )}
          </Suspense>

          <GitCloneModal
            open={gitCloneModalOpen}
            onOpenChange={setGitCloneModalOpen}
            defaultParentDir={sourceControl.contextPath}
            onCloned={(clonedPath) => {
              openLocalDirectoryTerminal(clonedPath);
            }}
          />

          <BroadcastToAgentsDialog
            open={broadcastToAgentsOpen}
            onOpenChange={setBroadcastToAgentsOpen}
          />

          <Suspense fallback={null}>
            <LazyAgentFeedWatcher
              getTabs={() => tabsRef.current}
              onOpen={(origin, item) => openTeamFor("communications", origin, item)}
            />
          </Suspense>

          {blameTarget ? (
            <BlameDialog
              open={blameTarget !== null}
              onOpenChange={(open) => {
                if (!open) setBlameTarget((current) => current === blameTarget ? null : current);
              }}
              repoRoot={blameTarget.repoRoot}
              path={blameTarget.path}
              workspace={blameTarget.workspace}
            />
          ) : null}

          <CloseDialogs
            tabs={tabs}
            pendingCloseTab={pendingCloseTab}
            onCancelClose={cancelClose}
            onConfirmClose={confirmClose}
            pendingTerminalCloseTab={pendingTerminalCloseTab}
            onCancelTerminalClose={cancelTerminalClose}
            onConfirmTerminalClose={confirmTerminalClose}
            pendingDeleteTabs={pendingDeleteTabs}
            onCancelDeleteClose={cancelDeleteClose}
            onConfirmDeleteClose={confirmDeleteClose}
            pendingCloseMany={pendingCloseMany}
            closeManyConfirming={closeManyConfirming}
            onCancelCloseMany={cancelCloseMany}
            onConfirmCloseMany={confirmCloseMany}
            pendingAppClose={pendingAppClose}
            onCancelAppClose={cancelAppClose}
            onConfirmAppClose={confirmAppClose}
          />

          {!androidBootstrapped && (
            <BootstrapLoader onComplete={() => setAndroidBootstrapped(true)} />
          )}
        </div>
      </TooltipProvider>
    </ThemeProvider>
  );

  return (
    <ErrorBoundary name="Voktty Application">
      <AiComposerProvider>{shell}</AiComposerProvider>
    </ErrorBoundary>
  );
}
