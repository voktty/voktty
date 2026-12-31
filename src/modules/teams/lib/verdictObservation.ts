import { getLiveAgentBySessionId, listLiveAgents } from "@/modules/teams/lib/agentRegistry";
import { currentVerdict } from "@/modules/teams/lib/currentVerdict";
import type { LiveAgentSession, TeamAgentState, TeamState } from "@/modules/teams/types";

type Publication = {
  recipient: string;
  start: string;
  task: string | undefined;
  messageId: string;
  timestamp: string;
  text: string;
  revisions: WeakMap<LiveAgentSession, string>;
};

const publications = new WeakMap<LiveAgentSession, Publication>();

export function recordVerdict(sender: LiveAgentSession, recipient: string, state: TeamAgentState) {
  publications.delete(sender);
  const verdict = currentVerdict(state);
  if (
    sender.isRemote || sender.remoteConnectionId || state.sessionId !== sender.sessionId ||
    !state.currentTaskStartedAt || !verdict?.messageId ||
    (state.task !== undefined && (typeof state.task !== "string" || state.task.length > 16384))
  ) return;
  publications.set(sender, {
    recipient,
    start: state.currentTaskStartedAt,
    task: state.task,
    messageId: verdict.messageId,
    timestamp: verdict.timestamp,
    text: verdict.text,
    revisions: new WeakMap(),
  });
}

function currentPublication(sender: LiveAgentSession, state?: TeamAgentState) {
  const receipt = publications.get(sender);
  if (!receipt) return;
  const verdict = currentVerdict(state);
  if (
    state?.sessionId !== sender.sessionId ||
    receipt.start !== state.currentTaskStartedAt || receipt.task !== state.task ||
    receipt.messageId !== verdict?.messageId || receipt.timestamp !== verdict.timestamp ||
    receipt.text !== verdict.text
  ) {
    publications.delete(sender);
    return;
  }
  return receipt;
}

export function retireSupersededVerdicts(project: string, state: TeamState) {
  for (const sender of listLiveAgents(project)) {
    currentPublication(sender, state.agents[sender.agentName]);
  }
}

export function observeVerdict(reader: LiveAgentSession, agent: string, state?: TeamAgentState) {
  const sender = state?.sessionId && getLiveAgentBySessionId(state.sessionId);
  if (!sender || sender.agentName !== agent || sender.projectPath !== reader.projectPath) return;
  const receipt = currentPublication(sender, state);
  if (!receipt || receipt.recipient !== reader.agentName) return;
  const revision = receipt.revisions.get(reader) ?? crypto.randomUUID();
  receipt.revisions.set(reader, revision);
  return revision;
}
