/** Control-plane readers use the closures registered by a mounted session owner. */
import type { Attachment, HarnessId, RuntimeMode, Session } from "./session";
import { hasPendingApproval } from "./session";

export type HarnessSessionState = "idle" | "working" | "waiting" | "done";

export type HarnessSessionSnapshot = {
  sessionId: string;
  harness: HarnessId;
  cwd: string;
  title: string;
  state: HarnessSessionState;
  model?: string;
  runtimeMode?: RuntimeMode;
  activeTool?: string;
  toolsExecutedCount?: number;
  subagentsCount?: number;
  pendingApproval?: boolean;
  approvalRevision?: string;
  turnCount?: number;
};

export type HarnessSendOptions = {
  interrupt?: boolean;
  steering?: boolean;
  attachments?: Attachment[];
};

export type HarnessSessionHandle = {
  getSession: () => Session;
  submit: (text: string, attachments?: Attachment[]) => Promise<void>;
  interrupt?: () => void;
};

const handles = new Map<string, HarnessSessionHandle>();

export function registerHarnessSessionHandle(
  sessionId: string,
  handle: HarnessSessionHandle,
): () => void {
  handles.set(sessionId, handle);
  return () => {
    if (handles.get(sessionId) === handle) handles.delete(sessionId);
  };
}

export function harnessSessionState(session: Session): HarnessSessionState {
  if (session.busy) return "working";
  if (hasPendingApproval(session.blocks)) return "waiting";
  if (session.blocks.some((block) => block.role === "user")) return "done";
  return "idle";
}

function snapshotOf(session: Session): HarnessSessionSnapshot {
  const pending = hasPendingApproval(session.blocks);
  const toolBlocks = session.blocks.filter((b) => b.role === "tool");
  const userBlocks = session.blocks.filter((b) => b.role === "user");
  const subagents = session.blocks.filter(
    (b) => Boolean(b.agentRun) || Boolean(b.tool?.agentModel),
  ).length;
  const lastTool = toolBlocks[toolBlocks.length - 1];
  const activeTool =
    session.busy && lastTool
      ? lastTool.tool?.title || lastTool.text || lastTool.tool?.kind
      : undefined;

  return {
    sessionId: session.id,
    harness: session.harness,
    cwd: session.cwd,
    title: session.title,
    state: harnessSessionState(session),
    model: session.model,
    runtimeMode: session.runtimeMode,
    ...(activeTool ? { activeTool } : {}),
    toolsExecutedCount: toolBlocks.length,
    subagentsCount: subagents,
    pendingApproval: pending,
    turnCount: userBlocks.length,
  };
}

/** Sessions currently mounted in a visible/active view. Not every open tab is included. */
export function listHarnessSessionSnapshots(): HarnessSessionSnapshot[] {
  return [...handles.values()].map((handle) => snapshotOf(handle.getSession()));
}

const observations = new WeakMap<object, { requests: object[]; revision: string }>();

export function getHarnessSessionSnapshot(
  sessionId: string,
  approvalScope?: object,
): HarnessSessionSnapshot | null {
  const handle = handles.get(sessionId);
  if (!handle) return null;
  const session = handle.getSession();
  const snapshot = snapshotOf(session);
  if (approvalScope) {
    const revision = harnessApprovalRevision(session, approvalScope);
    if (revision) snapshot.approvalRevision = revision;
  }
  return snapshot;
}

export function harnessApprovalRevision(session: Session, approvalScope: object) {
  const requests = session.blocks.flatMap(({ approval }) =>
    approval && !approval.decided ? [approval] : [],
  );
  if (!requests.length) {
    observations.delete(approvalScope);
    return undefined;
  }
  const previous = observations.get(approvalScope);
  if (
    previous?.requests.length === requests.length &&
    requests.every((request, index) => previous.requests[index] === request)
  ) {
    return previous.revision;
  }
  const revision = crypto.randomUUID();
  observations.set(approvalScope, { requests, revision });
  return revision;
}

export function lastAssistantText(session: Session): string | null {
  for (let i = session.blocks.length - 1; i >= 0; i--) {
    const block = session.blocks[i];
    if (block.role === "assistant" && block.text.trim()) return block.text;
  }
  return null;
}

export type HarnessSessionResult = HarnessSessionSnapshot & {
  text: string | null;
};

export function getHarnessSessionResult(
  sessionId: string,
): HarnessSessionResult | null {
  const handle = handles.get(sessionId);
  if (!handle) return null;
  const session = handle.getSession();
  return { ...snapshotOf(session), text: lastAssistantText(session) };
}

export async function sendHarnessSessionMessage(
  sessionId: string,
  text: string,
  options?: HarnessSendOptions,
): Promise<void> {
  const handle = handles.get(sessionId);
  if (!handle) {
    throw new Error(`no mounted harness session "${sessionId}"`);
  }
  if (options?.interrupt) {
    handle.interrupt?.();
  }
  await handle.submit(text, options?.attachments);
}

export function interruptHarnessSession(sessionId: string): boolean {
  const handle = handles.get(sessionId);
  if (!handle?.interrupt) return false;
  handle.interrupt();
  return true;
}

export async function waitForHarnessSessionHandle(
  sessionId: string,
  timeoutMs = 5000,
): Promise<HarnessSessionHandle> {
  const deadline = Date.now() + Math.max(0, timeoutMs);
  while (Date.now() < deadline) {
    const handle = handles.get(sessionId);
    if (handle) return handle;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  const handle = handles.get(sessionId);
  if (!handle) {
    throw new Error(
      `harness session "${sessionId}" did not mount within ${timeoutMs}ms`,
    );
  }
  return handle;
}

const WAIT_POLL_MS = 150;

/**
 * Waits, within this single call, for the session to reach one of `states`.
 * Bounded by `timeoutMs` because the control-plane forwards every request
 * through a fixed-timeout Rust<->frontend round trip; a longer overall wait
 * is the caller's (voktty-cli's) job by calling this repeatedly.
 */
export async function waitForHarnessSession(
  sessionId: string,
  states: HarnessSessionState[],
  timeoutMs: number,
): Promise<{ reached: boolean; snapshot: HarnessSessionSnapshot }> {
  const targets =
    states.length > 0 ? states : (["done", "waiting"] as HarnessSessionState[]);
  const deadline = Date.now() + Math.max(0, timeoutMs);
  for (;;) {
    const snapshot = getHarnessSessionSnapshot(sessionId);
    if (!snapshot) {
      throw new Error(`no mounted harness session "${sessionId}"`);
    }
    if (targets.includes(snapshot.state)) {
      return { reached: true, snapshot };
    }
    if (Date.now() >= deadline) {
      return { reached: false, snapshot };
    }
    await new Promise((resolve) => setTimeout(resolve, WAIT_POLL_MS));
  }
}
