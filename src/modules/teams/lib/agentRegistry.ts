import { useSyncExternalStore } from "react";
import type { LiveAgentSession } from "../types";

const sessionsById = new Map<string, LiveAgentSession>();
const sessionsByToken = new Map<string, LiveAgentSession>();
const listeners = new Set<() => void>();

function changed(): void {
  for (const listener of listeners) listener();
}

export const subscribeTeamRegistry = subscribe;

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** What a Harness session shows about the team agent it runs, if any. */
export type TeamSessionBadge = {
  agentName: string;
  isOrchestrator: boolean;
  projectPath: string;
};

/**
 * The team agent a Harness session belongs to, while the board that
 * launched or resumed it keeps it registered. Never exposes the token.
 */
export function useTeamSession(sessionId: string): TeamSessionBadge | null {
  const read = () => sessionsById.get(sessionId);
  const session = useSyncExternalStore(subscribe, read, read);
  if (!session) return null;
  return {
    agentName: session.agentName,
    isOrchestrator: session.isOrchestrator,
    projectPath: session.projectPath,
  };
}

export function generateAgentToken(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join(
    "",
  );
}

export function registerLiveAgent(session: LiveAgentSession): void {
  const owner = sessionsByToken.get(session.agentToken);
  if (owner && (
    owner.sessionId !== session.sessionId ||
    owner.projectPath !== session.projectPath ||
    owner.agentName !== session.agentName ||
    owner.remoteConnectionId !== session.remoteConnectionId ||
    owner.host !== session.host ||
    owner.isOrchestrator !== session.isOrchestrator ||
    owner.permissions.canManageAgents !== session.permissions.canManageAgents
  )) {
    throw new Error("Agent token already belongs to a different identity");
  }
  const previous = sessionsById.get(session.sessionId);
  if (previous) sessionsByToken.delete(previous.agentToken);
  sessionsById.set(session.sessionId, session);
  sessionsByToken.set(session.agentToken, session);
  changed();
}

export function getLiveAgentBySessionId(
  sessionId: string,
): LiveAgentSession | undefined {
  return sessionsById.get(sessionId);
}

export function isLiveAgentSession(sessionId: string): boolean {
  return sessionsById.has(sessionId);
}

export function getLiveAgentByToken(
  token: string,
): LiveAgentSession | undefined {
  return sessionsByToken.get(token);
}

export function listLiveAgents(projectPath?: string): LiveAgentSession[] {
  const all = Array.from(sessionsById.values());
  if (!projectPath) return all;
  return all.filter((session) => session.projectPath === projectPath);
}

export function removeLiveAgent(sessionId: string): void {
  const session = sessionsById.get(sessionId);
  if (session) {
    sessionsByToken.delete(session.agentToken);
    sessionsById.delete(sessionId);
    changed();
  }
}

export async function registerLiveAgentWithControl(
  session: LiveAgentSession,
): Promise<boolean> {
  try {
    registerLiveAgent(session);
    const { invoke } = await import("@tauri-apps/api/core");
    if (sessionsById.get(session.sessionId) !== session) return false;
    const ok = await invoke<boolean>("control_register_agent_token", {
      sessionId: session.sessionId,
      token: session.agentToken,
      ...(!session.isRemote && !session.remoteConnectionId &&
        (!session.host || session.host === "local") &&
        !session.projectPath.startsWith("remote://")
        ? { project: session.projectPath, agentName: session.agentName }
        : {}),
    });
    if (sessionsById.get(session.sessionId) !== session) return false;
    if (ok === false) {
      removeLiveAgent(session.sessionId);
      return false;
    }
    return true;
  } catch {
    if (sessionsById.get(session.sessionId) === session) {
      removeLiveAgent(session.sessionId);
    }
    return false;
  }
}

export async function revokeLiveAgent(sessionId: string): Promise<void> {
  removeLiveAgent(sessionId);
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("control_revoke_agent_token", { sessionId });
  } catch {
    // In unit tests or non-Tauri environments, ignore invoke errors
  }
}

export function clearLiveAgentRegistry(): void {
  sessionsById.clear();
  sessionsByToken.clear();
  changed();
}

export type TeamHistoryReader = Readonly<{
  project: string;
  name: string;
  isCurrent: () => boolean;
  subscribe: typeof subscribe;
}>;

const historyReaders = new WeakMap<TeamHistoryReader, LiveAgentSession>();

export function captureTeamHistoryReader(
  sessionId: string,
  project: string,
  focused: () => boolean,
  subscribeFocus: typeof subscribe,
): TeamHistoryReader | undefined {
  const owner = sessionsById.get(sessionId);
  if (!owner || owner.projectPath !== project || owner.isRemote ||
      owner.remoteConnectionId || (owner.host && owner.host !== "local") ||
      project.startsWith("remote://")) return;
  const isCurrent = () =>
    focused() && sessionsById.get(sessionId) === owner &&
    sessionsByToken.get(owner.agentToken) === owner &&
    !listLiveAgents(project).some((other) =>
      other !== owner && other.agentName === owner.agentName,
    );
  if (!isCurrent()) return;
  const reader: TeamHistoryReader = Object.freeze({
    project,
    name: owner.agentName,
    isCurrent,
    subscribe(listener: () => void) {
      const releaseFocus = subscribeFocus(listener);
      const releaseRegistry = subscribe(listener);
      return () => {
        releaseFocus();
        releaseRegistry();
      };
    },
  });
  historyReaders.set(reader, owner);
  return reader;
}

export function teamHistoryCredentials(reader: TeamHistoryReader, root: string) {
  const owner = historyReaders.get(reader);
  if (!owner || reader.project !== root || !reader.isCurrent())
    throw new Error("Team history reader retired");
  return { sessionId: owner.sessionId, agentToken: owner.agentToken };
}
