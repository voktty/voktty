import { getLiveAgentBySessionId, listLiveAgents } from "@/modules/teams/lib/agentRegistry";
import type { LiveAgentSession, TeamBusMessage } from "@/modules/teams/types";

type Pending = {
  messages: Map<string, TeamBusMessage & { revision: string }>;
  readers: WeakMap<LiveAgentSession, { ids: string; revision: string }>;
};

const pending = new WeakMap<LiveAgentSession, Pending>();
const maxTracked = 64;

export function recordPending(sender: LiveAgentSession, message: TeamBusMessage) {
  if (sender.isRemote || sender.remoteConnectionId || message.delivered) return;
  const queue = pending.get(sender) ?? {
    messages: new Map<string, TeamBusMessage & { revision: string }>(),
    readers: new WeakMap(),
  };
  queue.messages.set(message.id, { ...message, revision: crypto.randomUUID() });
  if (queue.messages.size > maxTracked) {
    const oldest = queue.messages.keys().next().value;
    if (oldest !== undefined) queue.messages.delete(oldest);
  }
  pending.set(sender, queue);
}

function matches(original: TeamBusMessage, current: TeamBusMessage | undefined) {
  return current?.delivered === false && original.projectPath === current.projectPath &&
    original.from === current.from && original.to === current.to && original.kind === current.kind &&
    original.text === current.text && original.timestamp === current.timestamp &&
    original.replyTo === current.replyTo && original.hop === current.hop;
}

export function reconcilePending(project: string, messages: TeamBusMessage[]) {
  const senders = listLiveAgents(project).filter((sender) => pending.has(sender));
  if (!senders.length) return;
  const current = new Map<string, TeamBusMessage | undefined>();
  for (const message of messages) {
    if (typeof message?.id === "string") {
      current.set(message.id, current.has(message.id) ? undefined : message);
    }
  }
  for (const sender of senders) {
    const queue = pending.get(sender);
    if (!queue) continue;
    for (const [id, original] of queue.messages) {
      if (!matches(original, current.get(id))) {
        queue.messages.delete(id);
      }
    }
    if (!queue.messages.size) pending.delete(sender);
  }
}

export function observePending(reader: LiveAgentSession, agent: string, sessionId?: string) {
  const sender = sessionId && getLiveAgentBySessionId(sessionId);
  if (!sender || sender.agentName !== agent || sender.projectPath !== reader.projectPath) return;
  const queue = pending.get(sender);
  if (!queue) return;
  const ids = [...queue.messages.values()]
    .filter((message) => message.to === reader.agentName)
    .map((message) => message.revision).join(",");
  if (!ids) return;
  const previous = queue.readers.get(reader);
  if (previous?.ids === ids) return previous.revision;
  const revision = crypto.randomUUID();
  queue.readers.set(reader, { ids, revision });
  return revision;
}
