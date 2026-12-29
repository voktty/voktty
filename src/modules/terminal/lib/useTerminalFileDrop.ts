import { getCurrentWebview } from "@tauri-apps/api/webview";
import { requestPathOpening } from "@/modules/surfaces/lib/pathOpeningRequest";
import { requestFileAttachment } from "@/modules/ai/lib/fileAttachmentRequest";
import { LOCAL_WORKSPACE, type WorkspaceEnv } from "@/modules/workspace";
import { useEffect } from "react";
import { useTerminalDropStore } from "./dropStore";
import { formatDroppedPaths } from "./quoteShellPath";
import { captureLeafAttachment, pasteIntoLeaf } from "./rendererPool";
import { attachmentRoute } from "./attachmentRoute";
import { toast } from "sonner";
import { t } from "@/modules/i18n";

export type TerminalPathDropTarget = {
  dropTerminalBatch?: (
    paths: string[], x: number, y: number,
    source: { workspace: WorkspaceEnv; isCurrent: () => boolean },
  ) => boolean;
  updateTarget: (clientX: number, clientY: number) => boolean;
  dropPath: (path: string, clientX: number, clientY: number) => boolean;
  /** Handles paths dragged from Voktty's explorer. Unlike native drops, a
   * miss does not open a new editor: only a terminal or AI chat is a target. */
  dropExplorerPath: (path: string, clientX: number, clientY: number, workspace: WorkspaceEnv, isCurrent?: () => boolean) => boolean;
  clearTarget: () => void;
};

export type TerminalPathDropDeps = {
  leafIdAtPoint: (clientX: number, clientY: number) => number | null;
  paste: (leafId: number, text: string) => boolean;
  attach?: (leafId: number, paths: string[], source: WorkspaceEnv, valid?: () => boolean) => void;
  setTarget: (leafId: number | null) => void;
  isAiChatAtPoint?: (clientX: number, clientY: number) => boolean;
  isExplorerAtPoint?: (clientX: number, clientY: number) => boolean;
  attachToAi?: (path: string, workspace: WorkspaceEnv, isCurrent?: () => boolean) => boolean;
  openDroppedPath?: (path: string) => boolean;
};

function isAiChatAt(x: number, y: number): boolean {
  if (typeof document === "undefined" || typeof window === "undefined")
    return false;
  let lx = x;
  let ly = y;
  if (x > window.innerWidth || y > window.innerHeight) {
    const dpr = window.devicePixelRatio || 1;
    lx = x / dpr;
    ly = y / dpr;
  }
  const el = document.elementFromPoint(lx, ly);
  return Boolean(el?.closest("[data-ai-chat-drop]"));
}

function isExplorerAt(x: number, y: number): boolean {
  if (typeof document === "undefined" || typeof window === "undefined")
    return false;
  let lx = x;
  let ly = y;
  if (x > window.innerWidth || y > window.innerHeight) {
    const dpr = window.devicePixelRatio || 1;
    lx = x / dpr;
    ly = y / dpr;
  }
  const el = document.elementFromPoint(lx, ly);
  return Boolean(
    el?.closest("[data-fs-path]") ||
      el?.closest("[data-explorer-drop]") ||
      el?.closest("[data-sidebar-panel='explorer']"),
  );
}

function isWorkspaceAt(x: number, y: number): boolean {
  if (typeof document === "undefined" || typeof window === "undefined")
    return false;
  let lx = x;
  let ly = y;
  if (x > window.innerWidth || y > window.innerHeight) {
    const dpr = window.devicePixelRatio || 1;
    lx = x / dpr;
    ly = y / dpr;
  }
  const el = document.elementFromPoint(lx, ly);
  if (
    el?.closest("[data-fs-path]") ||
    el?.closest("[data-explorer-drop]") ||
    el?.closest("[data-sidebar-panel='explorer']")
  ) {
    return false;
  }
  return Boolean(
    el?.closest("[data-empty-workspace]") ||
      el?.closest("#workspace") ||
      el?.closest(".voktty-pane") ||
      el?.closest("[data-tabs-header]") ||
      el?.closest("#header"),
  );
}

// Tauri reports the drop point in physical pixels on some platforms and logical
// on others; only scale down when it overflows the logical viewport.
function leafIdAt(x: number, y: number): number | null {
  if (typeof document === "undefined" || typeof window === "undefined")
    return null;
  let lx = x;
  let ly = y;
  if (x > window.innerWidth || y > window.innerHeight) {
    const dpr = window.devicePixelRatio || 1;
    lx = x / dpr;
    ly = y / dpr;
  }
  const el = document.elementFromPoint(lx, ly);
  const leafEl = el?.closest<HTMLElement>("[data-pane-leaf]");
  if (!leafEl) return null;
  const id = Number(leafEl.dataset.paneLeaf);
  return Number.isFinite(id) ? id : null;
}

export function createTerminalPathDropTarget({
  leafIdAtPoint,
  paste,
  attach = (leafId, paths) => paste(leafId, formatDroppedPaths(paths)),
  setTarget,
  isAiChatAtPoint = isAiChatAt,
  isExplorerAtPoint = isExplorerAt,
  attachToAi = requestFileAttachment,
  openDroppedPath = (path: string) => {
    if (typeof window !== "undefined") {
      requestPathOpening(path, LOCAL_WORKSPACE, "unknown");
      return true;
    }
    return false;
  },
}: TerminalPathDropDeps): TerminalPathDropTarget {
  return {
    updateTarget(clientX, clientY) {
      if (isAiChatAtPoint(clientX, clientY) || isExplorerAtPoint(clientX, clientY)) {
        setTarget(null);
        useTerminalDropStore.getState().setWorkspaceHovered(false);
        return true;
      }
      const leafId = leafIdAtPoint(clientX, clientY);
      setTarget(leafId);
      useTerminalDropStore
        .getState()
        .setWorkspaceHovered(
          leafId === null && isWorkspaceAt(clientX, clientY),
        );
      return leafId !== null;
    },
    dropPath(path, clientX, clientY) {
      setTarget(null);
      useTerminalDropStore.getState().setWorkspaceHovered(false);
      if (isAiChatAtPoint(clientX, clientY)) {
        return attachToAi(path, LOCAL_WORKSPACE);
      }
      if (isExplorerAtPoint(clientX, clientY)) {
        return false;
      }
      const leafId = leafIdAtPoint(clientX, clientY);
      if (leafId !== null) {
        attach(leafId, [path], LOCAL_WORKSPACE);
        return true;
      }
      return openDroppedPath(path);
    },
    dropTerminalBatch(paths, x, y, source) {
      if (!source.isCurrent() || isAiChatAtPoint(x, y) || isExplorerAtPoint(x, y)) return false;
      const leaf = leafIdAtPoint(x, y);
      if (leaf === null) return false;
      attach(leaf, paths, source.workspace, source.isCurrent);
      return true;
    },
    dropExplorerPath(path, clientX, clientY, workspace, isCurrent) {
      if (!workspace || (isCurrent && !isCurrent())) return false;
      setTarget(null);
      useTerminalDropStore.getState().setWorkspaceHovered(false);
      if (isAiChatAtPoint(clientX, clientY)) {
        return attachToAi(path, workspace, isCurrent);
      }
      if (isExplorerAtPoint(clientX, clientY)) {
        return false;
      }
      const leafId = leafIdAtPoint(clientX, clientY);
      if (leafId === null) return false;
      if (isCurrent && !isCurrent()) return false;
      attach(leafId, [path], workspace, isCurrent);
      return true;
    },
    clearTarget() {
      setTarget(null);
      useTerminalDropStore.getState().setWorkspaceHovered(false);
    },
  };
}

function attachPaths(leafId: number, paths: string[], source: WorkspaceEnv, valid = () => true) {
  const target = captureLeafAttachment(leafId);
  const route = attachmentRoute(source, target?.env, paths);
  const fail = () => toast.error(t("harness.chrome.dropAttachmentFailed"));
  if (!target || route.kind === "blocked") {
    fail();
    return;
  }
  const current = () => valid() && target.current();
  const paste = (text: string) => current() && pasteIntoLeaf(leafId, text);
  if (route.kind === "paste") {
    paste(route.text);
    return;
  }
  const host = target.env.kind === "ssh" ? target.env.connection.host : "SSH";
  void import("./terminalAttachments")
    .then(({ uploadAttachments }) => uploadAttachments(route.sessionId, paths, current, paste, host))
    .catch(fail);
}

const terminalPathDropTarget = createTerminalPathDropTarget({
  leafIdAtPoint: leafIdAt,
  paste: pasteIntoLeaf,
  attach: attachPaths,
  setTarget: (leafId) => useTerminalDropStore.getState().setTarget(leafId),
});

/** Wires native OS file drops into the terminal pane under the cursor: shows a
 * drop overlay on that pane while dragging, and bracketed-pastes the
 * shell-quoted path(s) on drop. Drops on the tab bar/workspace open the file in the editor,
 * drops on the explorer copy/upload, and drops on AI chat attach to context. */
export function useTerminalFileDrop(): TerminalPathDropTarget {
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const setTarget = useTerminalDropStore.getState().setTarget;
    const setWorkspaceHovered =
      useTerminalDropStore.getState().setWorkspaceHovered;

    void getCurrentWebview()
      .onDragDropEvent((e) => {
        if (disposed) return;
        const p = e.payload;
        if (p.type === "enter" || p.type === "over") {
          const isExp = isExplorerAt(p.position.x, p.position.y);
          const leafId = isExp ? null : leafIdAt(p.position.x, p.position.y);
          const isAi = isAiChatAt(p.position.x, p.position.y);
          setTarget(leafId);
          setWorkspaceHovered(
            !isAi &&
              !isExp &&
              leafId === null &&
              isWorkspaceAt(p.position.x, p.position.y),
          );
          return;
        }
        if (p.type === "leave") {
          setTarget(null);
          setWorkspaceHovered(false);
          return;
        }
        if (p.type === "drop") {
          setTarget(null);
          setWorkspaceHovered(false);
          if (!p.paths.length) return;
          if (isAiChatAt(p.position.x, p.position.y)) {
            for (const path of p.paths) {
              requestFileAttachment(path, LOCAL_WORKSPACE, () => !disposed);
            }
            return;
          }
          if (isExplorerAt(p.position.x, p.position.y)) {
            return;
          }
          const leafId = leafIdAt(p.position.x, p.position.y);
          if (leafId !== null) {
            attachPaths(leafId, p.paths, LOCAL_WORKSPACE, () => !disposed);
          } else {
            for (const path of p.paths) {
              requestPathOpening(path, LOCAL_WORKSPACE, "unknown");
            }
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch((err) => console.error("[voktty] drag-drop listen failed:", err));

    return () => {
      disposed = true;
      setTarget(null);
      setWorkspaceHovered(false);
      unlisten?.();
    };
  }, []);

  return terminalPathDropTarget;
}
