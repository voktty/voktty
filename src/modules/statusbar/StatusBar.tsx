import { Button } from "@/components/ui/button";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { useChatStore } from "@/modules/ai";
import { AgentStatusPill } from "@/modules/ai/components/AgentStatusPill";
import { AiOpenButton } from "@/modules/ai/components/AiStatusBarControls";
import {
  SearchInline,
  type SearchInlineHandle,
  type SearchTarget,
} from "@/modules/header";
import { useTranslation } from "@/modules/i18n";
import { usePreferencesStore } from "@/modules/settings/preferences";
import { LspStatusPill } from "@/modules/lsp";
import { DevServerPill, type DevServerCapture } from "@/modules/preview";
import { SerialControlPill } from "@/modules/serial";
import type { SshConnection } from "@/modules/ssh";
import type { Tab } from "@/modules/tabs";
import type {
  DockerWorkspaceConnection,
  WorkspaceEnv,
} from "@/modules/workspace";
import {
  IncognitoIcon,
  Settings01Icon,
} from "@hugeicons/core-free-icons";
import { HugeiconsIcon } from "@hugeicons/react";
import { lazy, Suspense, useEffect, useSyncExternalStore, type RefObject } from "react";
import { cn } from "@/lib/utils";
import { CwdBreadcrumb } from "./CwdBreadcrumb";
import { DiagnosticsBadge } from "./DiagnosticsBadge";
import { EditorStatus } from "./EditorStatus";
import { WorkspaceEnvSelector } from "./WorkspaceEnvSelector";

import { ProjectToolkitPopover } from "./components/ProjectToolkitPopover";
import { useArcadeStore } from "./arcadeStore";
import { PacmanIcon } from "./components/PacmanIcon";
import Note01Icon from "@hugeicons/core-free-icons/Note01Icon";
import { useNotesBoardStore } from "@/modules/notes-board/store/notesBoardStore";
import { isReviewShortcut } from "@/modules/notes-board/lib/reviewShortcut";
import { AutomationsPopover } from "@/modules/statusbar/components/AutomationsPopover";
import { ProjectMemoryButton } from "@/modules/workspace-kit/components/ProjectMemoryButton";
import type { AttentionItem } from "@/modules/agent-feed/lib/attention";
import type { AttentionOrigin } from "@/modules/agent-feed/lib/attentionStore";
import { memorySurfaceRegistry } from "@/modules/workspace-kit/lib/memorySurface";
import { useActiveSurfaceStore } from "@/modules/surfaces/lib/activeSurfaceStore";
import {
  harnessProjectEnvironmentFor,
  useHarnessProjectEnvStore,
} from "@/modules/harness/lib/harnessEnvStore";

const LazyDockerControlPill = lazy(() =>
  import("@/modules/docker/DockerControlPill").then(({ DockerControlPill }) => ({
    default: DockerControlPill,
  })),
);

const LazyDictationButton = lazy(() =>
  import("@/modules/terminal/dictation/DictationButton").then(({ DictationButton }) => ({
    default: DictationButton,
  })),
);

const LazyFloatingArcadeWidget = lazy(() =>
  import("./components/FloatingArcadeWidget").then((m) => ({
    default: m.FloatingArcadeWidget,
  })),
);

const LazyFloatingWorkspaceWidget = lazy(() =>
  import("@/modules/notes-board/components/FloatingWorkspaceWidget").then((m) => ({
    default: m.FloatingWorkspaceWidget,
  })),
);

// Lazy: its badge store and labels load after first paint.
const LazyAgentFeedButton = lazy(
  () => import("@/modules/agent-feed/components/AgentFeedButton"),
);

type Props = {
  cwd?: string | null;
  filePath?: string | null;
  home?: string | null;
  onCd: (path: string) => void;
  onWorkspaceChange: (env: WorkspaceEnv) => void;
  onConnectSsh?: (conn: SshConnection, forcePickSession?: boolean) => void;
  onConnectDocker?: (conn: DockerWorkspaceConnection) => void;
  onConnectRdp?: (conn: import("@/modules/rdp").RdpConnectionProfile) => void;
  onNewSsh?: () => void;
  onNewRdp?: () => void;
  onNewSerial?: () => void;
  activeWorkspaceEnv?: WorkspaceEnv;
  activeLeafId?: number;
  activeEditorId?: number | null;
  onEditorGotoLine?: () => void;
  onToggleAi: () => void;
  /** Opens the panel, or Settings > Models when no API key is loaded. */
  onOpenAi: () => void;
  onOpenSettings: () => void;
  onOpenAutomations?: () => void;
  /** Opens the team log, on the host of a waiting agent when there is one. */
  onOpenAgentFeed?: (origin: AttentionOrigin | null, item: AttentionItem | null) => void;
  onRunCommand?: (command: string) => boolean;
  runCommandDisabledReason?: string;
  toolkitTarget?: { path: string; workspace: WorkspaceEnv } | null;
  toolkitSourceKey?: string;
  onOpenToolkitFile?: (path: string, workspace: WorkspaceEnv) => void;
  onOpenFile?: (path: string) => void;
  onOpenDevServer: (capture: DevServerCapture) => void;
  onOpenPreview?: (url: string) => void;
  searchTarget: SearchTarget;
  searchRef: RefObject<SearchInlineHandle | null>;
  /** True only after AI is enabled and the current configuration is verified. */
  hasComposer: boolean;
  privateActive: boolean;
  tabs?: Tab[];
  onActivateAgent?: (tabId: number, leafId: number) => void;
};

export function StatusBar({
  cwd,
  filePath,
  home,
  onCd,
  onWorkspaceChange,
  onConnectSsh,
  onConnectDocker,
  onConnectRdp,
  onNewSsh,
  onNewRdp,
  onNewSerial,
  activeWorkspaceEnv,
  activeLeafId,
  activeEditorId = null,
  onEditorGotoLine,
  onToggleAi,
  onOpenAi,
  onOpenSettings,
  onOpenAutomations,
  onOpenAgentFeed,
  onRunCommand,
  runCommandDisabledReason,
  toolkitTarget,
  toolkitSourceKey,
  onOpenToolkitFile,
  onOpenFile,
  onOpenDevServer,
  onOpenPreview,
  searchTarget,
  searchRef,
  hasComposer,
  privateActive,
  tabs,
  onActivateAgent,
}: Props) {
  const { t } = useTranslation();
  const dockerEnabled = usePreferencesStore((state) => state.dockerEnabled);
  const panelOpen = useChatStore((s) => s.panelOpen);
  const miniOpen = useChatStore((s) => s.mini.open);
  const miniCollapsed = useChatStore((s) => s.mini.collapsed);
  const chatUnreadCount = useChatStore((s) => s.unreadCount);
  const arcadeOpen = useArcadeStore((s) => s.isOpen);
  const toggleArcade = useArcadeStore((s) => s.toggleArcade);
  const closeArcade = useArcadeStore((s) => s.closeArcade);
  const notesBoardOpen = useNotesBoardStore((s) => s.isOpen);
  const toggleNotesBoard = useNotesBoardStore((s) => s.toggle);
  const closeNotesBoard = useNotesBoardStore((s) => s.close);
  const memoryTab = tabs?.find(tab => tab.tabKey === toolkitSourceKey);
  const activeSurface = useActiveSurfaceStore((state) => state.surface);
  const harnessTab = memoryTab?.kind === "harness" ? memoryTab : null;
  const harnessSelected =
    harnessTab !== null &&
    activeSurface.kind === "harness" &&
    activeSurface.ownerId === harnessTab.id;
  const harnessProject = harnessSelected
    ? activeSurface.project ?? harnessTab.cwd
    : null;
  const harnessEnvironment = useHarnessProjectEnvStore((state) =>
    harnessProjectEnvironmentFor(harnessProject ?? null, state.projects),
  );
  const harnessDirectory = harnessSelected
    ? activeSurface.folder ?? harnessProject
    : null;
  const harnessTarget =
    harnessTab &&
    harnessDirectory &&
    harnessDirectory !== "~" &&
    !harnessEnvironment.connecting &&
    !harnessEnvironment.error
      ? {
          path: harnessDirectory,
          environment: harnessEnvironment.env,
          source: `harness:${harnessTab.id}:${harnessTab.tabKey}`,
        }
      : null;
  const memorySurface = useSyncExternalStore(
    memorySurfaceRegistry.subscribe,
    memorySurfaceRegistry.getSnapshot,
  );
  const harnessMemory =
    memoryTab?.kind === "harness" &&
    memorySurface?.source === `harness:${memoryTab.id}:${memoryTab.tabKey}` &&
    memorySurface.isCurrent()
      ? memorySurface
      : null;
  const terminalMemoryTarget = memoryTab?.kind === "terminal" &&
        !memoryTab.collaboration &&
        memoryTab.activeLeafId === activeLeafId &&
        toolkitTarget && activeLeafId !== undefined && cwd && activeWorkspaceEnv
      ? {
          path: cwd,
          environment: activeWorkspaceEnv,
          source: `terminal:${toolkitSourceKey ?? ""}:${activeLeafId}`,
        }
      : null;
  const memoryTarget = harnessMemory
    ? harnessMemory.target
    : harnessTarget ?? terminalMemoryTarget;

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (
        (event.altKey && event.key.toLowerCase() === "n") ||
        (event.ctrlKey && event.altKey && event.key.toLowerCase() === "n")
      ) {
        event.preventDefault();
        event.stopPropagation();
        useNotesBoardStore.getState().requestNewNote();
        return;
      }
      if (isReviewShortcut(event)) {
        event.preventDefault();
        event.stopPropagation();
        useNotesBoardStore.getState().openReview();
        return;
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  return (
    <footer className="flex h-7.5 shrink-0 items-center justify-between gap-2 border-t border-border/30 px-2.5 text-[10.5px]">
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <WorkspaceEnvSelector
          onSelect={onWorkspaceChange}
          onConnectSsh={onConnectSsh}
          onConnectRdp={onConnectRdp}
          onNewSsh={onNewSsh}
          onNewRdp={onNewRdp}
          onNewSerial={onNewSerial}
        />
        <CwdBreadcrumb
          cwd={cwd}
          filePath={filePath}
          home={home}
          workspaceEnv={activeWorkspaceEnv}
          onCd={onCd}
        />
        <SerialControlPill
          workspaceEnv={activeWorkspaceEnv}
          activeLeafId={activeLeafId}
        />
        {dockerEnabled && (
          <Suspense fallback={null}>
            <LazyDockerControlPill
              onConnectDocker={onConnectDocker}
              onOpenSettings={onOpenSettings}
            />
          </Suspense>
        )}
        <LspStatusPill filePath={filePath ?? null} workspaceEnv={activeWorkspaceEnv} />
        <DiagnosticsBadge filePath={filePath ?? null} />
        <DevServerPill
          leafId={activeLeafId}
          filePath={filePath}
          cwd={cwd}
          projectRoot={cwd}
          projectEnv={activeWorkspaceEnv}
          onRunCommand={onRunCommand}
          onOpen={onOpenDevServer}
          onOpenUrl={onOpenPreview}
        />
        {privateActive ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="flex shrink-0 cursor-default items-center gap-1 rounded-full bg-amber-500/15 px-1.5 py-0.5 text-[10px] font-medium text-amber-700 dark:text-amber-400">
                <HugeiconsIcon icon={IncognitoIcon} size={10} strokeWidth={2} />
                <span>{t("statusbar.privateHidden")}</span>
              </span>
            </TooltipTrigger>
            <TooltipContent
              side="top"
              className="max-w-64 text-[10.5px] leading-relaxed"
            >
              {t("statusbar.privateHiddenTooltip")}
            </TooltipContent>
          </Tooltip>
        ) : null}
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <EditorStatus
          editorId={activeEditorId}
          onGotoLine={onEditorGotoLine ?? (() => {})}
        />
        <SearchInline ref={searchRef} target={searchTarget} />
        <ProjectMemoryButton
          key={harnessMemory ? `harness:${harnessMemory.revision}` : "terminal"}
          observe
          captureConversation={harnessMemory?.captureConversation}
          target={memoryTarget}
        />
        {onOpenAgentFeed ? (
          <Suspense fallback={null}>
            <LazyAgentFeedButton onOpen={onOpenAgentFeed} env={activeWorkspaceEnv} />
          </Suspense>
        ) : null}
        {onOpenAutomations ? (
          <AutomationsPopover onOpenAll={onOpenAutomations} />
        ) : null}
        <ProjectToolkitPopover
          cwd={toolkitTarget === undefined ? cwd : toolkitTarget?.path}
          workspace={toolkitTarget?.workspace}
          sourceKey={toolkitSourceKey}
          onRunCommand={onRunCommand}
          runCommandDisabledReason={runCommandDisabledReason}
          onOpenFile={onOpenToolkitFile ?? onOpenFile}
          onOpenSettings={onOpenSettings}
        />
        <Button
          variant="ghost"
          size="icon"
          className="size-6 shrink-0 rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
          onClick={onOpenSettings}
          title={t("header.settings")}
          aria-label={t("header.settings")}
        >
          <HugeiconsIcon icon={Settings01Icon} size={14} strokeWidth={1.75} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className={cn(
            "size-6 shrink-0 rounded-md text-muted-foreground hover:bg-accent hover:text-foreground",
            notesBoardOpen && "bg-accent text-primary font-semibold",
          )}
          onClick={toggleNotesBoard}
          onMouseEnter={() =>
            void import("@/modules/notes-board/components/FloatingWorkspaceWidget")
          }
          title={t("statusbar.notesBoard")}
          aria-label={t("statusbar.notesBoardLabel")}
        >
          <HugeiconsIcon icon={Note01Icon} size={14} strokeWidth={1.75} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className={cn(
            "size-6 shrink-0 rounded-md text-muted-foreground hover:bg-accent hover:text-foreground",
            arcadeOpen && "bg-accent text-yellow-400 hover:text-yellow-300",
          )}
          onClick={toggleArcade}
          onMouseEnter={() => void import("./components/FloatingArcadeWidget")}
          title={t("statusbar.arcade")}
          aria-label={t("statusbar.arcadeLabel")}
        >
          <PacmanIcon size={14} className={arcadeOpen ? "text-yellow-400" : undefined} />
        </Button>
        <span className="mx-0.5 h-3.5 w-px shrink-0 rounded-full bg-border" />
        {activeLeafId !== undefined && activeWorkspaceEnv?.kind !== "serial" && (
          <Suspense fallback={<span className="size-6" />}>
            <LazyDictationButton leafId={activeLeafId} />
          </Suspense>
        )}
        {hasComposer ? (
          <>
            <AgentStatusPill onClick={onToggleAi} />
            <AiOpenButton
              onOpen={onOpenAi}
              open={panelOpen || (miniOpen && !miniCollapsed)}
              unreadCount={chatUnreadCount}
            />
          </>
        ) : null}
      </div>
      {arcadeOpen ? (
        <Suspense fallback={null}>
          <LazyFloatingArcadeWidget onClose={closeArcade} />
        </Suspense>
      ) : null}
      {notesBoardOpen ? (
        <Suspense fallback={null}>
          <LazyFloatingWorkspaceWidget
            vaultTarget={toolkitTarget}
            sourceKey={toolkitSourceKey}
            onClose={closeNotesBoard}
            onRunCommand={onRunCommand}
            runCommandDisabledReason={runCommandDisabledReason}
            cwd={cwd}
            tabs={tabs}
            onActivateAgent={onActivateAgent}
          />
        </Suspense>
      ) : null}
    </footer>
  );
}
