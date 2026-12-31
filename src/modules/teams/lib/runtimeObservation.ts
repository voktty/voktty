import type { HarnessEvent } from "@/modules/harness/lib/harness";
import { getLiveAgentBySessionId, listLiveAgents } from "@/modules/teams/lib/agentRegistry";
import type { LiveAgentSession } from "@/modules/teams/types";

type Signal = "wait_resolved" | "compacting";
type Receipt = { current: () => boolean; readers: WeakMap<LiveAgentSession, string> };
const receipts = new WeakMap<LiveAgentSession, Partial<Record<Signal, Receipt>>>();

function localSession(id: string) {
  const sender = getLiveAgentBySessionId(id);
  if (!sender || sender.isRemote || sender.remoteConnectionId ||
      sender.projectPath.startsWith("remote://")) return;
  return sender;
}

function publish(sender: LiveAgentSession, signal: Signal, current: () => boolean) {
  const state = receipts.get(sender) ?? {};
  const receipt: Receipt = { current, readers: new WeakMap() };
  state[signal] = receipt;
  receipts.set(sender, state);
  return () => {
    if (state[signal] === receipt) delete state[signal];
  };
}

export function captureTeamCompaction(id: string, current: () => boolean) {
  const sender = localSession(id);
  if (!sender) return;
  return () => {
    if (current() && getLiveAgentBySessionId(id) === sender) {
      return publish(sender, "compacting", current);
    }
  };
}

export function beginTeamCompaction(id: string, current: () => boolean) {
  return captureTeamCompaction(id, current)?.();
}

export function trackTeamWaits(id: string, current: () => boolean) {
  const sender = localSession(id);
  if (!sender) return;
  const prior = receipts.get(sender);
  if (prior) delete prior.wait_resolved;
  const pending = new Set<string>();
  return (event: HarnessEvent) => {
    if (event.type !== "approval.requested" && event.type !== "approval.resolved" &&
        event.type !== "question.asked" && event.type !== "question.resolved") return;
    if (!current() || getLiveAgentBySessionId(id) !== sender) return;
    const key = `${event.type.split(".")[0]}:${event.requestId}`;
    if (event.type === "approval.requested" || event.type === "question.asked") {
      const state = receipts.get(sender);
      if (state) delete state.wait_resolved;
      if (pending.size < 256) pending.add(key);
    } else if (pending.delete(key) && event.decision !== "cancelled") {
      publish(sender, "wait_resolved", current);
    }
  };
}

export function observeRuntime(reader: LiveAgentSession, name: string, signal: Signal) {
  const matches = listLiveAgents(reader.projectPath).filter((entry) => entry.agentName === name);
  if (matches.length !== 1) return;
  const receipt = receipts.get(matches[0])?.[signal];
  if (!receipt?.current()) return;
  const revision = receipt.readers.get(reader) ?? crypto.randomUUID();
  receipt.readers.set(reader, revision);
  return revision;
}
