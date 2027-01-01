import {
  harnessApprovalRevision,
  harnessSessionState,
} from "@/modules/harness/lib/harnessControlBridge";
import {
  hasPendingApproval,
  sessionWorkCwd,
  type Session,
} from "@/modules/harness/lib/session";
import {
  getLiveAgentBySessionId,
  listLiveAgents,
  subscribeTeamRegistry,
} from "@/modules/teams/lib/agentRegistry";
import type { LiveAgentSession } from "@/modules/teams/types";

type Binding = {
  context: object;
  read?: () => Session | undefined;
};
const bindings = new WeakMap<LiveAgentSession, Binding>();

export function observeTeamSessions(
  contextFor: (id: string) => object | undefined,
  read: (id: string) => Session | undefined,
) {
  const attached = new Map<LiveAgentSession, () => Session | undefined>();
  const release = () => {
    for (const [agent, reader] of attached) {
      const binding = bindings.get(agent);
      if (binding?.read === reader) delete binding.read;
    }
    attached.clear();
  };
  const sync = () => {
    release();
    for (const agent of listLiveAgents()) {
      const { sessionId, projectPath } = agent;
      if (
        agent.isRemote ||
        agent.remoteConnectionId ||
        (agent.host && agent.host !== "local") ||
        !/^(?:\/(?![/\\])|[A-Za-z]:[/\\])/.test(projectPath)
      )
        continue;
      const context = contextFor(sessionId);
      if (!context) continue;
      const binding = bindings.get(agent) ?? { context };
      if (binding.context !== context) continue;
      const reader = () => {
        if (contextFor(sessionId) !== context) return;
        const session = read(sessionId);
        if (
          session?.id === sessionId &&
          session.cwd === projectPath &&
          sessionWorkCwd(session) === projectPath &&
          !session.pendingSwitch
        )
          return session;
      };
      binding.read = reader;
      bindings.set(agent, binding);
      attached.set(agent, reader);
    }
  };
  const unsubscribe = subscribeTeamRegistry(sync);
  sync();
  return () => {
    unsubscribe();
    release();
  };
}

export function teamSessionSnapshot(
  project: string,
  name: string,
  sessionId: string,
  approvalScope?: object,
) {
  const owner = getLiveAgentBySessionId(sessionId);
  if (
    !owner ||
    owner.projectPath !== project ||
    owner.agentName !== name ||
    listLiveAgents(project).some(
      (entry) => entry !== owner && entry.agentName === name,
    )
  )
    return null;
  const session = bindings.get(owner)?.read?.();
  if (!session) return null;
  return {
    sessionId,
    model: session.model,
    state: harnessSessionState(session),
    pendingApproval: hasPendingApproval(session.blocks),
    approvalRevision: approvalScope
      ? harnessApprovalRevision(session, approvalScope)
      : undefined,
  };
}
