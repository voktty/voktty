import { IS_MAC } from "@/lib/platform";
import type { ShortcutId } from "@/modules/shortcuts/shortcuts";
import { commandSurfaceRule } from "@/modules/shortcuts/lib/commandSurface";

export function isTerminalFocused(
  target: EventTarget | null = typeof document !== "undefined"
    ? document.activeElement
    : null,
): boolean {
  if (!target) return false;
  const el = target as { closest?: (selector: string) => unknown };
  if (typeof el.closest !== "function") return false;
  return !!el.closest(
    ".xterm, .xterm-helper-textarea, .xterm-screen, .xterm-viewport, [data-voktty-slot], [data-terminal-container]",
  );
}

function isPaneSwapShortcut(id: ShortcutId): boolean {
  return (
    id === "pane.swapLeft" ||
    id === "pane.swapRight" ||
    id === "pane.swapUp" ||
    id === "pane.swapDown"
  );
}

export function shouldDisablePaneSwapShortcut(
  id: ShortcutId,
  terminalPaneCount: number | null,
): boolean {
  return (
    isPaneSwapShortcut(id) &&
    (terminalPaneCount === null || terminalPaneCount < 2)
  );
}

export type ShortcutContextOptions = {
  id: ShortcutId;
  event: KeyboardEvent;
  activeTabKind?: string | null;
  terminalPaneCount?: number | null;
  blocksMode?: boolean;
  hasSelection?: boolean;
  isMac?: boolean;
  previewDisabledReason?: string;
};

export function shouldDisableShortcut(
  options: ShortcutContextOptions,
): boolean {
  const {
    id,
    event,
    activeTabKind,
    terminalPaneCount = null,
    blocksMode = false,
    hasSelection = false,
    isMac = IS_MAC,
  } = options;

  if (commandSurfaceRule(id).requires === "preview-project" && options.previewDisabledReason) return true;

  const target =
    (event.target as HTMLElement | null) ??
    (typeof document !== "undefined"
      ? (document.activeElement as HTMLElement | null)
      : null);
  const inTerminal = isTerminalFocused(target);
  if (id === "view.focusMode" || id === "harness.sessionsToggle") {
    return inTerminal || (id === "harness.sessionsToggle" && activeTabKind !== "harness");
  }

  // 1. Pane swap shortcuts need >= 2 panes in terminal tab
  if (shouldDisablePaneSwapShortcut(id, terminalPaneCount)) {
    return true;
  }

  // 2. Editor-specific text manipulation shortcuts (undo, redo, AI complete, code complete):
  // Disabled outside editor tabs or when terminal is focused.
  if (commandSurfaceRule(id).unavailableReason === "editor-required") {
    return activeTabKind !== "editor" || inTerminal;
  }

  // 3. Editor file opening shortcuts (openFile -> Ctrl/Cmd+O, openFolder -> Ctrl/Cmd+Shift+O):
  // In terminal (local or remote SSH, nano, mc, bash, etc.), Ctrl+O is a critical
  // terminal command (e.g. WriteOut/Save in nano, toggle subshell in mc).
  // When inside a terminal, yield to the console. When clicked outside the console,
  // let Voktty handle pickAndOpenFile / pickAndOpenFolder.
  if (id === "editor.openFile" || id === "editor.openFolder") {
    return inTerminal;
  }

  // 4. Terminal copilot: enabled when inside a terminal or terminal/space tab
  if (id === "terminal.copilot") {
    if (inTerminal || activeTabKind === "terminal" || activeTabKind === "space") {
      return false;
    }
    return true;
  }

  if (id === "terminal.dictate") {
    return !inTerminal || activeTabKind !== "terminal" || !!event.getModifierState?.("AltGraph");
  }

  // 5. Terminal clear (⌘K on Mac): only when focused inside a terminal
  if (id === "terminal.clear") {
    return !inTerminal;
  }

  // 6. Ask AI selection: only when there is active selection if in terminal
  if (id === "ai.askSelection") {
    if (!inTerminal) return false;
    return !hasSelection;
  }

  // 7. Block navigation / input toggle: requires active terminal in blocks mode
  if (
    id === "terminal.toggleInput" ||
    id === "blocks.prev" ||
    id === "blocks.next"
  ) {
    return !(activeTabKind === "terminal" && blocksMode);
  }

  // 8. Terminal priority for single-key control shortcuts when focused in console:
  if (inTerminal) {
    // Plain Ctrl/Cmd+B: background in Claude Code / terminal \x02.
    // Ctrl/Cmd+Shift+B always toggles the sidebar from anywhere.
    if (id === "sidebar.toggle" && !event.shiftKey) {
      return true;
    }

    // On non-Mac platforms (Windows/Linux) where Mod is Ctrl, single-key Mod shortcuts
    // directly clash with core interactive terminal sequences:
    if (!isMac) {
      // Ctrl+R: Reverse History Search in Bash/Zsh/Fish/Readline/FZF/Nano.
      if (id === "tab.newPrivate" && !event.shiftKey && !event.altKey) {
        return true;
      }

      // Ctrl+E: End-of-line navigation in Readline/Nano/Emacs (\x05).
      if (id === "tab.newEditor" && !event.shiftKey && !event.altKey) {
        return true;
      }

      // Ctrl+G: Cancel / Get Help in Nano / Readline / Bash (\x07).
      if (id === "pane.source" && !event.shiftKey && !event.altKey) {
        return true;
      }
    }
  }

  return false;
}
