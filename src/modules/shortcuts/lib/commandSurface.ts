import type { ActiveSurface, SurfaceKind } from "@/modules/surfaces/lib/activeSurface";
import type { ShortcutId } from "@/modules/shortcuts/shortcuts";
import { supportsDocumentFormatting } from "@/modules/surfaces/lib/documentFormatting";

export type CommandSurfaceRule = {
  appliesTo: readonly SurfaceKind[];
  unavailableReason:
    | "editor-required"
    | "terminal-required"
    | "format-filesystem-unsupported"
    | null;
  requires?: "preview-project" | "document-format";
};

const EDITOR: CommandSurfaceRule = {
  appliesTo: ["editor"], unavailableReason: "editor-required",
};
const TERMINAL: CommandSurfaceRule = {
  appliesTo: ["terminal"], unavailableReason: "terminal-required",
};
const SPLIT: CommandSurfaceRule = {
  appliesTo: ["terminal", "editor"], unavailableReason: "terminal-required",
};
const GLOBAL: CommandSurfaceRule = {
  appliesTo: ["terminal", "harness", "editor", "other"], unavailableReason: null,
};

const PREVIEW: CommandSurfaceRule = { ...GLOBAL, requires: "preview-project" };
const FORMAT: CommandSurfaceRule = { ...EDITOR, requires: "document-format" };

const RULES: Readonly<Record<ShortcutId, CommandSurfaceRule>> = {
  "agent.focusAttention": GLOBAL,
  "agentHistory.open": GLOBAL,
  "ai.askSelection": GLOBAL,
  "ai.broadcastToAgents": GLOBAL,
  "ai.toggle": GLOBAL,
  "ai.toggleMini": GLOBAL,
  "commandPalette.content": GLOBAL,
  "commandPalette.open": GLOBAL,
  "connections.launchpad": GLOBAL,
  "editor.openFile": GLOBAL,
  "editor.openFolder": GLOBAL,
  "explorer.focus": GLOBAL,
  "explorer.search": GLOBAL,
  "explorer.toggleHidden": GLOBAL,
  "file.quickOpen": GLOBAL,
  "pane.source": GLOBAL,
  "preview.toggleInspector": GLOBAL,
  "search.focus": GLOBAL,
  "settings.open": GLOBAL,
  "sidebar.toggle": GLOBAL,
  "harness.sessionsToggle": GLOBAL,
  "view.focusMode": GLOBAL,
  "sourceControl.toggle": GLOBAL,
  "space.next": GLOBAL,
  "space.overview": GLOBAL,
  "space.prev": GLOBAL,
  "tab.close": GLOBAL,
  "tab.closeAll": GLOBAL,
  "tab.closeOthers": GLOBAL,
  "tab.new": GLOBAL,
  "tab.newApiClient": GLOBAL,
  "tab.newBlock": GLOBAL,
  "tab.newEditor": GLOBAL,
  "tab.newHarness": GLOBAL,
  "tab.newPreview": PREVIEW,
  "tab.newPrivate": GLOBAL,
  "tab.next": GLOBAL,
  "tab.prev": GLOBAL,
  "tab.selectByIndex": GLOBAL,
  "tabs.launchpad": GLOBAL,
  // Real terminal focus can belong to a slot inside a Harness view.
  "terminal.clear": GLOBAL,
  "terminal.copilot": GLOBAL,
  "terminal.history": GLOBAL,
  "view.zenMode": GLOBAL,
  "view.zoomIn": GLOBAL,
  "view.zoomOut": GLOBAL,
  "view.zoomReset": GLOBAL,
  "editor.undo": EDITOR,
  "editor.redo": EDITOR,
  "editor.aiComplete": EDITOR,
  "editor.codeComplete": EDITOR,
  "editor.gotoLine": EDITOR,
  "editor.formatDocument": FORMAT,
  "editor.quickFix": EDITOR,
  "editor.signatureHelp": EDITOR,
  "editor.goToDefinition": EDITOR,
  "editor.peekDefinition": EDITOR,
  "editor.goToTypeDefinition": EDITOR,
  "editor.goToImplementation": EDITOR,
  "editor.findReferences": EDITOR,
  "editor.navigateBack": EDITOR,
  "editor.navigateForward": EDITOR,
  "editor.outline": EDITOR,
  "pane.splitRight": SPLIT,
  "pane.splitDown": SPLIT,
  "pane.focusNext": TERMINAL,
  "pane.focusPrev": TERMINAL,
  "pane.swapLeft": TERMINAL,
  "pane.swapRight": TERMINAL,
  "pane.swapUp": TERMINAL,
  "pane.swapDown": TERMINAL,
  "terminal.dictate": TERMINAL,
  "terminal.toggleInput": TERMINAL,
  "blocks.prev": TERMINAL,
  "blocks.next": TERMINAL,
};

const COMMAND_RULES: Readonly<Record<string, CommandSurfaceRule>> = {
  ...RULES,
  "ai.agentFeed": GLOBAL,
  "ai.openHarness": GLOBAL,
  "ai.openHarnessInWorktree": GLOBAL,
  "aliases.manage": GLOBAL,
  "diagnostics.copyPerf": GLOBAL,
  "editor.problems": GLOBAL,
  "editor.quickOpen": GLOBAL,
  "editor.reopenClosed": GLOBAL,
  "git.clone": GLOBAL,
  "git.graph": GLOBAL,
  "git.source": GLOBAL,
  "history.open": GLOBAL,
  "onboarding.open": GLOBAL,
  "preferences.export": GLOBAL,
  "preferences.import": GLOBAL,
  "search.content": GLOBAL,
  "shortcuts.open": GLOBAL,
  "spaces.closeFocusedMember": GLOBAL,
  "spaces.extractFocusedMember": GLOBAL,
  "spaces.focusNextSlot": GLOBAL,
  "spaces.focusPreviousSlot": GLOBAL,
  "spaces.moveFocusedMember": GLOBAL,
  "spaces.new": GLOBAL,
  "spaces.overview": GLOBAL,
  "spaces.toggleView": GLOBAL,
  "tab.serialConnect": GLOBAL,
  "tab.toggleLock": GLOBAL,
  "tab.revealInFileManager": GLOBAL,
  "tab.revealInExplorer": GLOBAL,
  "tab.splitPreview": GLOBAL,
  "teams.openBoard": GLOBAL,
  "theme.pick": GLOBAL,
  "vault.lock": GLOBAL,
  "workbench.openDebugger": GLOBAL,
  "workbench.openTasks": GLOBAL,
  "workbench.openTests": GLOBAL,
  "workbench.runDebug": GLOBAL,
  "launch.activeTabs": GLOBAL,
  "launch.agentHistory": GLOBAL,
  "launch.aiAgent": GLOBAL,
  "launch.apiClient": GLOBAL,
  "launch.arcade": GLOBAL,
  "launch.blockTerminal": GLOBAL,
  "launch.browser": PREVIEW,
  "launch.commandHistory": GLOBAL,
  "launch.connections": GLOBAL,
  "launch.editor": GLOBAL,
  "launch.gitClone": GLOBAL,
  "launch.gitGraph": GLOBAL,
  "launch.guestConnect": GLOBAL,
  "launch.harness": GLOBAL,
  "launch.onboarding": GLOBAL,
  "launch.openFile": GLOBAL,
  "launch.privateTerminal": GLOBAL,
  "launch.problems": GLOBAL,
  "launch.quickOpen": GLOBAL,
  "launch.rdp": GLOBAL,
  "launch.runDebug": GLOBAL,
  "launch.search": GLOBAL,
  "launch.serial": GLOBAL,
  "launch.sourceControl": GLOBAL,
  "launch.spaces": GLOBAL,
  "launch.ssh": GLOBAL,
  "launch.terminal": GLOBAL,
  "editor.find": EDITOR,
  "editor.revealInExplorer": EDITOR,
  "editor.inlineAi": EDITOR,
  "editor.acceptAiCompletion": EDITOR,
  "editor.acceptAiLine": EDITOR,
  "editor.acceptAiToken": EDITOR,
  "editor.dismissAiCompletion": EDITOR,
  "editor.addCursorAbove": EDITOR,
  "editor.addCursorBelow": EDITOR,
  "editor.clearMultipleCursors": EDITOR,
  "editor.moveLineUp": EDITOR,
  "editor.moveLineDown": EDITOR,
  "editor.copyLineUp": EDITOR,
  "editor.copyLineDown": EDITOR,
  "editor.expandSelection": EDITOR,
  "editor.splitGroupRight": EDITOR,
  "editor.splitGroupDown": EDITOR,
  "editor.focusNextGroup": EDITOR,
  "editor.closeGroup": EDITOR,
  "launch.outline": EDITOR,
};

export function commandSurfaceRule(id: string): CommandSurfaceRule {
  return declaredCommandSurfaceRule(id) ?? GLOBAL;
}

export function fixedCommandSurfaceIds(): readonly string[] {
  return Object.keys(COMMAND_RULES);
}

export function declaredCommandSurfaceRule(id: string): CommandSurfaceRule | undefined {
  if (id.startsWith("spaces.switch.") && id.length > "spaces.switch.".length) return GLOBAL;
  return Object.prototype.hasOwnProperty.call(COMMAND_RULES, id) ? COMMAND_RULES[id] : undefined;
}

export function commandSurfaceUnavailableReason(
  id: string,
  surface: Pick<ActiveSurface, "kind"> &
    Partial<Pick<ActiveSurface, "environment" | "folder">>,
): CommandSurfaceRule["unavailableReason"] {
  const rule = commandSurfaceRule(id);
  if (!rule.appliesTo.includes(surface.kind)) return rule.unavailableReason;
  if (
    rule.requires === "document-format" &&
    surface.environment &&
    !supportsDocumentFormatting(surface.folder, surface.environment)
  ) {
    return "format-filesystem-unsupported";
  }
  return null;
}
