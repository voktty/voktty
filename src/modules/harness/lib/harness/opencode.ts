import { parseRemotePath } from "@/modules/connections/model/remoteProjects";
import { modelContextWindow, nativeModelId } from "../models";
import type { RuntimeMode } from "../session";
import { taskListFromToolInput } from "../taskList";
import {
  questionPromptTitle,
  questionsFromUnknown,
  selectedAnswerLabels,
  type UserQuestion,
  type UserQuestionReply,
} from "../userQuestion";
import {
  execChild,
  freeHarnessPort,
  killChild,
  resolveOpenCodeBinary,
  spawnChild,
  unwatchChild,
  watchChild,
} from "./child";
import { refreshOpenCodeCatalog } from "./opencodeCatalog";
import { OpenCodeClient, OpenCodeHttpError } from "./opencodeClient";
import {
  appendOpenCodeAssistantTextDelta,
  asRecord,
  assertSupportedOpenCodeVersion,
  buildOpenCodePermissionRules,
  contextUsedFromMessageInfo,
  detailFromToolPart,
  eventSessionId,
  isOpenCodeNotFound,
  KNOWN_HIDDEN_AGENTS,
  mergeOpenCodeAssistantText,
  type OpenCodeApiGeneration,
  type OpenCodePart,
  openCodeChildSessionId,
  parseOpenCodeModelSlug,
  parseOpenCodeVersion,
  parseServerUrlFromOutput,
  permissionTitle,
  previewFromToolPart,
  sameDirectory,
  sessionErrorMessage,
  stringField,
  textDeltaEvent,
  toOpenCodeFileParts,
  toOpenCodePermissionReply,
  toolKindFromName,
} from "./opencodeProtocol";
import {
  type OpenCodeV2Service,
  resolveOpenCodeV2Service,
} from "./opencodeService";
import {
  type OpenCodeV2InboxOutcome,
  OpenCodeV2InboxTracker,
} from "./opencodeV2Events";
import {
  composeToolTitle,
  extractShellCommand,
  extractSkillName,
} from "./preview";
import {
  acquireRemoteOpenCodeService,
  invalidateRemoteOpenCodeService,
  captureRemoteOpenCodeServiceRelease,
} from "./remoteOpenCodeService";
import { streamTextDelta } from "./streamText";
import type {
  ApprovalDecision,
  CompactContextInput,
  HarnessEvent,
  HarnessSessionInput,
  RewindLastTurnInput,
  RewindLastTurnResult,
  SendTurnInput,
  SteerTurnInput,
} from "./types";

type PendingApproval = {
  id: string;
  resolve: (decision: ApprovalDecision) => void;
};

type PendingQuestion = {
  id: string;
  questions: UserQuestion[];
  resolve: (reply: UserQuestionReply) => void;
};

type Owner = {
  sessionId: string;
  nativeId: string;
  cwd: string;
  retired: boolean;
  ready: boolean;
  cancelledTurn: boolean;
  childOwned: boolean;
  remoteOwned: boolean;
  settled: Promise<void>;
  settle: () => void;
  startup?: Promise<Live>;
  cleanup?: Promise<void>;
  live?: Live;
  client?: OpenCodeClient;
  releaseRemote?: () => Promise<void>;
  retiringTurns?: Promise<void>;
  requests: Set<Promise<unknown>>;
  remoteInvalidation?: Promise<void>;
  abort?: Promise<void>;
  closeEvents?: Promise<void>;
  rejectReady?: () => void;
  parkedResume?: Resume;
};

type Live = {
  owner: Owner;
  client: OpenCodeClient;
  openCodeSessionId: string;
  cwd: string;
  runtimeMode: RuntimeMode;
  planning: boolean;
  onEvent: (event: HarnessEvent) => void;
  approvals: Map<number, PendingApproval>;
  questions: Map<number, PendingQuestion>;
  nextApprovalUiId: number;
  sessionParentById: Map<string, string | undefined>;
  subagentSessions: Map<string, string>;
  subagentModels: Map<string, string>;
  pendingSubagent: Map<string, OpenCodePart[]>;
  partById: Map<string, OpenCodePart>;
  emittedTextByPartId: Map<string, string>;
  messageRoleById: Map<string, "user" | "assistant" | "hidden">;
  cancelled: boolean;
  muteUpdates: boolean;
  turns: Promise<void>;
  turnDone: (() => void) | null;
  turnFailed: ((error: Error) => void) | null;
  turnEndPending: boolean;
  activeTurn: boolean;
  operation: object;
  inbox: OpenCodeV2InboxTracker;
  /**
   * The v2 prompt or compaction whose completion the current latch waits
   * for. `id` is unset until the server admits it; `uncorrelated` marks an
   * admission that returned no id, so the next completion has to count.
   */
  awaitedInbox: {
    kind: "turn" | "compaction";
    id?: string;
    uncorrelated?: boolean;
    early?: OpenCodeV2InboxOutcome;
  } | null;
};

type Resume = {
  sessionId: string;
  cwd: string;
  owner?: Owner;
  barrier?: () => Promise<void>;
  needsInterrupt?: boolean;
};

const SERVER_TIMEOUT_MS = 30_000;
// Matches the v1 summarize request timeout.
const COMPACTION_TIMEOUT_MS = 30 * 60_000;
const liveByThread = new Map<string, Live>();
const resumeByThread = new Map<string, Resume>();
const ownersByThread = new Map<string, Owner>();
const ownedResources = new Set<Owner>();
const MAX_OPEN_CODE_RESOURCES = 256;

function isCurrentOwner(owner: Owner): boolean {
  return !owner.retired && ownersByThread.get(owner.sessionId) === owner;
}

function assertCurrentOwner(owner: Owner): void {
  if (!isCurrentOwner(owner))
    throw new Error("OpenCode session startup was cancelled.");
}

function isCurrentLive(live: Live): boolean {
  return (
    isCurrentOwner(live.owner) &&
    liveByThread.get(live.owner.sessionId) === live
  );
}

function trackRequest<T>(owner: Owner, request: Promise<T>): Promise<T> {
  owner.requests.add(request);
  void request.then(
    () => owner.requests.delete(request),
    () => owner.requests.delete(request),
  );
  return request;
}

function emitLive(live: Live, event: HarnessEvent): void {
  if (isCurrentLive(live)) live.onEvent(event);
}

function requestGuard(live: Live): () => void {
  const operation = live.operation;
  return () => {
    if (!isCurrentLive(live) || live.operation !== operation || live.cancelled)
      throw new Error("OpenCode request was cancelled.");
  };
}

function retireOwner(owner: Owner, cancel = true): Promise<void> {
  if (!owner.retired) {
    owner.retired = true;
    owner.rejectReady?.();
    if (ownersByThread.get(owner.sessionId) === owner)
      ownersByThread.delete(owner.sessionId);
    if (liveByThread.get(owner.sessionId) === owner.live)
      liveByThread.delete(owner.sessionId);
    const resume = resumeByThread.get(owner.sessionId);
    if (resume?.owner === owner) {
      const barrier = async () => {
        await resume.barrier?.();
        await retireOwner(owner);
        await owner.retiringTurns;
      };
      const parked = {
        sessionId: resume.sessionId,
        cwd: resume.cwd,
        barrier: owner.client ? barrier : resume.barrier,
        needsInterrupt: owner.client ? true : resume.needsInterrupt,
      };
      if (owner.client) owner.parkedResume = parked;
      resumeByThread.set(owner.sessionId, parked);
    }
    if (owner.remoteOwned)
      owner.releaseRemote = captureRemoteOpenCodeServiceRelease(
        owner.sessionId,
      );
    const live = owner.live;
    if (live) {
      live.cancelled = cancel;
      live.muteUpdates = true;
      for (const pending of live.approvals.values()) pending.resolve("deny");
      live.approvals.clear();
      for (const pending of live.questions.values())
        pending.resolve({ kind: "skipped" });
      live.questions.clear();
      live.activeTurn = false;
      owner.retiringTurns = Promise.allSettled([
        live.turns,
        ...owner.requests,
      ]).then(() => undefined);
      live.turnDone?.();
      live.turnDone = null;
      live.turnFailed = null;
      owner.abort = live.client.abortSession(live.openCodeSessionId);
      void owner.abort.catch(() => undefined);
    }
    owner.closeEvents = owner.client?.closeEvents(owner.nativeId);
    void owner.closeEvents?.catch(() => undefined);
  }
  if (owner.cleanup) return owner.cleanup;
  const cleanup = cleanupOwner(owner);
  owner.cleanup = cleanup;
  void cleanup.catch(() => {
    if (owner.cleanup === cleanup) owner.cleanup = undefined;
  });
  return cleanup;
}

async function cleanupOwner(owner: Owner): Promise<void> {
  await owner.settled;
  const abort = owner.abort ?? Promise.resolve();
  const release = owner.releaseRemote;
  const remoteCleanup = release
    ? abort.catch(() => undefined).then(release)
    : (owner.remoteInvalidation ?? Promise.resolve());
  const results = await Promise.allSettled([
    abort,
    owner.closeEvents ??
      owner.client?.closeEvents(owner.nativeId) ??
      Promise.resolve(),
    owner.childOwned ? killChild(owner.nativeId) : Promise.resolve(),
    remoteCleanup,
  ]);
  if (owner.childOwned) unwatchChild(owner.nativeId);
  const failures = results.filter(
    (result): result is PromiseRejectedResult => result.status === "rejected",
  );
  if (results.every((result) => result.status === "fulfilled")) {
    void (owner.retiringTurns ?? Promise.resolve()).then(() => {
      const parked = owner.parkedResume;
      const current = resumeByThread.get(owner.sessionId);
      if (
        parked &&
        current &&
        !current.owner &&
        current.barrier === parked.barrier &&
        current.sessionId === parked.sessionId &&
        current.cwd === parked.cwd
      ) {
        resumeByThread.set(owner.sessionId, {
          sessionId: parked.sessionId,
          cwd: parked.cwd,
          needsInterrupt: true,
        });
      }
      owner.live = undefined;
      owner.client = undefined;
      owner.startup = undefined;
      owner.releaseRemote = undefined;
      owner.remoteInvalidation = undefined;
      owner.abort = undefined;
      owner.closeEvents = undefined;
      owner.parkedResume = undefined;
      owner.requests.clear();
      ownedResources.delete(owner);
    });
  }
  if (results[0].status === "rejected") owner.abort = undefined;
  if (results[1].status === "rejected") owner.closeEvents = undefined;
  if (failures.length) throw failures[0].reason;
}

let resolveOpenCodeBinaryImpl: () => Promise<{ path: string }> =
  resolveOpenCodeBinary;

/** Test seam. */
export function setOpenCodeBinaryResolver(
  fn: () => Promise<{ path: string }>,
): void {
  resolveOpenCodeBinaryImpl = fn;
}

export async function sendOpenCodeTurn(input: SendTurnInput): Promise<void> {
  const live = await ensureLive(input);
  if (!isCurrentLive(live)) return;
  if (live.owner.cancelledTurn) {
    live.owner.cancelledTurn = false;
    return;
  }

  live.onEvent = input.onEvent;
  live.runtimeMode = input.runtimeMode;
  live.planning = input.intent === "plan";
  live.turns = live.turns
    .catch(() => undefined)
    .then(async () => {
      const operation = {};
      live.operation = operation;
      const requests = [...live.owner.requests];
      await Promise.allSettled(requests);
      if (!isCurrentLive(live) || live.operation !== operation) return;
      if (requests.length)
        live.client.invalidateConfiguration(live.openCodeSessionId);
      if (live.cancelled) {
        await trackRequest(
          live.owner,
          live.client.abortSession(live.openCodeSessionId, true),
        );
        if (!isCurrentLive(live) || live.operation !== operation) return;
      }
      live.cancelled = false;
      live.muteUpdates = false;
      try {
        await runTurn(live, input);
      } catch (error) {
        if (live.cancelled) return;
        throw error;
      }
    });
  await live.turns;
}

export async function compactOpenCodeContext(
  input: CompactContextInput,
): Promise<void> {
  const live = await ensureLive(input);
  if (!isCurrentLive(live)) return;
  if (live.owner.cancelledTurn) {
    live.owner.cancelledTurn = false;
    return;
  }

  const model = parseOpenCodeModelSlug(nativeModelId(input.model));
  if (!model) {
    throw new Error(
      "OpenCode models use provider/model ids. Wait for the catalog to load, then pick a model.",
    );
  }
  live.onEvent = input.onEvent;
  live.turns = live.turns
    .catch(() => undefined)
    .then(async () => {
      const operation = {};
      live.operation = operation;
      const requests = [...live.owner.requests];
      await Promise.allSettled(requests);
      if (!isCurrentLive(live) || live.operation !== operation) return;
      if (requests.length)
        live.client.invalidateConfiguration(live.openCodeSessionId);
      if (live.cancelled) {
        await trackRequest(
          live.owner,
          live.client.abortSession(live.openCodeSessionId, true),
        );
        if (!isCurrentLive(live) || live.operation !== operation) return;
      }
      live.cancelled = false;
      live.muteUpdates = false;
      try {
        await runCompaction(live, model);
      } catch (error) {
        if (live.cancelled) return;
        throw error;
      }
    });
  await live.turns;
}

export async function rewindOpenCodeLastTurn(
  input: RewindLastTurnInput,
): Promise<RewindLastTurnResult> {
  const live = await ensureLive(input);
  if (!isCurrentLive(live) || live.owner.cancelledTurn)
    return { submitted: false };

  live.onEvent = input.onEvent;
  await live.turns;
  assertCurrentOwner(live.owner);
  if (live.activeTurn) {
    throw new Error("Stop the current turn before editing the last message");
  }

  const operation = {};
  live.operation = operation;
  const requests = [...live.owner.requests];
  await Promise.allSettled(requests);
  if (!isCurrentLive(live) || live.operation !== operation)
    return { submitted: false };
  if (requests.length)
    live.client.invalidateConfiguration(live.openCodeSessionId);
  if (live.cancelled) {
    await trackRequest(
      live.owner,
      live.client.abortSession(live.openCodeSessionId, true),
    );
    if (!isCurrentLive(live) || live.operation !== operation)
      return { submitted: false };
  }
  live.cancelled = false;
  const guard = requestGuard(live);
  const messageID = await latestOpenCodeUserMessageId(live);
  guard();
  await trackRequest(
    live.owner,
    live.client.revertSession(live.openCodeSessionId, messageID, guard),
  );
  guard();
  return { submitted: false };
}

async function latestOpenCodeUserMessageId(live: Live): Promise<string> {
  const messages = await trackRequest(
    live.owner,
    live.client.getMessages(live.openCodeSessionId),
  );
  assertCurrentOwner(live.owner);
  const candidates: Array<{ id: string; created?: number }> = messages.flatMap(
    (message: { info?: Record<string, unknown>; parts?: unknown[] }) => {
      const info = asRecord(message.info);
      if (stringField(info, "role") !== "user") return [];
      const id = stringField(info, "id");
      if (!id) return [];
      const created = asRecord(info?.time)?.created;
      return [
        {
          id,
          created:
            typeof created === "number" && Number.isFinite(created)
              ? created
              : undefined,
        },
      ];
    },
  );
  const timestamped = candidates.filter(
    (candidate: {
      id: string;
      created?: number;
    }): candidate is { id: string; created: number } =>
      candidate.created !== undefined,
  );
  const latest =
    candidates.length > 0 && timestamped.length === candidates.length
      ? timestamped.reduce(
          (
            current: { id: string; created: number },
            candidate: { id: string; created: number },
          ) => (candidate.created >= current.created ? candidate : current),
        )
      : candidates[candidates.length - 1];
  if (!latest) {
    throw new Error("OpenCode did not expose the last user message");
  }
  return latest.id;
}

export async function steerOpenCodeTurn(input: SteerTurnInput): Promise<void> {
  const live = liveByThread.get(input.sessionId);
  if (!live?.activeTurn) throw new Error("No active turn to steer");

  const parsed = parseOpenCodeModelSlug(nativeModelId(input.model));
  if (!parsed) {
    throw new Error(
      "OpenCode models use provider/model ids. Wait for the catalog to load, then pick a model.",
    );
  }

  const parts = [
    ...(input.text.trim()
      ? [{ type: "text" as const, text: input.text.trim() }]
      : []),
    ...toOpenCodeFileParts(input.attachments),
  ];
  if (parts.length === 0) return;

  await trackRequest(
    live.owner,
    live.client.promptAsync({
      sessionID: live.openCodeSessionId,
      model: parsed,
      agent: input.modelSettings?.agent,
      variant: input.modelSettings?.variant,
      parts,
      delivery: "steer",
      guard: requestGuard(live),
    }),
  );
}

export function respondOpenCodeApproval(
  sessionId: string,
  requestId: number,
  decision: ApprovalDecision,
): void {
  const live = liveByThread.get(sessionId);
  const pending = live?.approvals.get(requestId);
  if (!pending) return;
  pending.resolve(decision);
}

export function respondOpenCodeQuestion(
  sessionId: string,
  requestId: number,
  reply: UserQuestionReply,
): void {
  const live = liveByThread.get(sessionId);
  const pending = live?.questions.get(requestId);
  if (!pending) return;
  pending.resolve(reply);
}

export async function cancelOpenCodeTurn(sessionId: string): Promise<void> {
  const owner = ownersByThread.get(sessionId);
  if (!owner?.ready) {
    if (owner) owner.cancelledTurn = true;
    return;
  }
  const live = liveByThread.get(sessionId);
  if (!live) return;
  live.operation = {};
  live.client.invalidateConfiguration(live.openCodeSessionId);
  live.cancelled = true;
  live.muteUpdates = true;
  for (const [, pending] of live.approvals) pending.resolve("deny");
  live.approvals.clear();
  for (const [, pending] of live.questions)
    pending.resolve({ kind: "skipped" });
  live.questions.clear();
  const turnDone = live.turnDone;
  await trackRequest(
    live.owner,
    live.client.abortSession(live.openCodeSessionId),
  );
  if (!isCurrentLive(live) || live.turnDone !== turnDone) return;
  finishActiveTurn(live, [
    { type: "message.completed" },
    { type: "reasoning.completed" },
  ]);
}

export async function stopOpenCodeSession(sessionId: string): Promise<void> {
  const captured = [...ownedResources].filter(
    (owner) => owner.sessionId === sessionId,
  );
  const cleanups = captured.map((owner) => {
    const cleanup = retireOwner(owner);
    return owner.ready ? cleanup : Promise.resolve();
  });
  await Promise.all(cleanups);
}

export async function forgetOpenCodeSession(sessionId: string): Promise<void> {
  resumeByThread.delete(sessionId);
  await stopOpenCodeSession(sessionId);
}

export function bindOpenCodeSession(
  threadId: string,
  providerSessionId: string,
  cwd: string,
): void {
  const sessionId = providerSessionId.trim();
  if (!threadId || !sessionId || !cwd.trim() || ownersByThread.has(threadId))
    return;
  const existing = resumeByThread.get(threadId);
  if (existing?.sessionId === sessionId && existing.cwd === cwd) return;
  resumeByThread.set(threadId, { sessionId, cwd });
}

async function ensureLive(input: HarnessSessionInput): Promise<Live> {
  const pending = ownersByThread.get(input.sessionId);
  if (pending && pending.cwd === input.cwd && !pending.ready) {
    const startup = pending.startup;
    if (!startup) throw new Error("OpenCode startup reservation is not ready.");
    const live = await startup;
    assertCurrentOwner(pending);
    assertNetworkSandbox(live.client.generation, input.networkAllowlist);
    return live;
  }
  const existing = liveByThread.get(input.sessionId);
  if (existing)
    assertNetworkSandbox(existing.client.generation, input.networkAllowlist);
  if (existing && existing.cwd === input.cwd) {
    existing.onEvent = input.onEvent;
    if (existing.runtimeMode !== input.runtimeMode) {
      await trackRequest(
        existing.owner,
        existing.client.updateSession(existing.openCodeSessionId, {
          permission: buildOpenCodePermissionRules(input.runtimeMode),
        }),
      );
    }
    assertCurrentOwner(existing.owner);
    existing.runtimeMode = input.runtimeMode;
    return existing;
  }
  if (ownedResources.size >= MAX_OPEN_CODE_RESOURCES)
    throw new Error("OPENCODE_NATIVE_CAPACITY");
  if (pending) {
    resumeByThread.delete(input.sessionId);
    void retireOwner(pending).catch(() => undefined);
  }
  let settle!: () => void;
  const settled = new Promise<void>((resolve) => {
    settle = resolve;
  });
  const owner: Owner = {
    sessionId: input.sessionId,
    nativeId: `opencode-${crypto.randomUUID()}`,
    cwd: input.cwd,
    retired: false,
    ready: false,
    cancelledTurn: false,
    childOwned: false,
    remoteOwned: false,
    settled,
    settle,
    requests: new Set(),
  };
  ownedResources.add(owner);
  ownersByThread.set(input.sessionId, owner);
  owner.startup = startLive(owner, input).catch(async (error) => {
    await retireOwner(owner).catch(() => undefined);
    throw error;
  });
  return owner.startup;
}

async function startLive(
  owner: Owner,
  input: HarnessSessionInput,
): Promise<Live> {
  try {
    const resume = resumeByThread.get(input.sessionId);
    const canResume = resume != null && resume.cwd === input.cwd;
    if (canResume) resumeByThread.set(input.sessionId, { ...resume, owner });
    if (resume && resume.cwd !== input.cwd) {
      resumeByThread.delete(input.sessionId);
    }

    const remote = parseRemotePath(input.cwd);
    let localPath: string | undefined;
    let generation: OpenCodeApiGeneration;
    let service: OpenCodeV2Service | undefined;
    if (remote) {
      assertNetworkSandbox("v2", input.networkAllowlist);
      owner.remoteOwned = true;
      service = await acquireRemoteOpenCodeService(input.sessionId, input.cwd);
      assertCurrentOwner(owner);
      if (!service)
        throw new Error("Remote OpenCode service could not be opened.");
      generation = "v2";
      await refreshOpenCodeCatalog(input.cwd);
      assertCurrentOwner(owner);
    } else {
      const binary = await resolveOpenCodeBinaryImpl();
      assertCurrentOwner(owner);
      localPath = binary.path;
      generation = await assertOpenCodeVersion(localPath, input.cwd);
      assertCurrentOwner(owner);
      assertNetworkSandbox(generation, input.networkAllowlist);
      service =
        generation === "v2"
          ? await resolveOpenCodeV2Service(localPath, input.cwd)
          : undefined;
      assertCurrentOwner(owner);
    }

    const liveRef: { current: Live | null } = { current: null };
    let serverUrl = service?.url ?? "";
    let serverExited: number | null | undefined;

    if (generation === "v1") {
      const path = localPath;
      if (!path)
        throw new Error("The local OpenCode executable is unavailable.");
      owner.childOwned = true;
      watchChild(
        owner.nativeId,
        (line) => {
          if (!isCurrentOwner(owner)) return;
          const parsed = parseServerUrlFromOutput(line);
          if (parsed) serverUrl = parsed;
        },
        (code) => {
          if (!isCurrentOwner(owner)) return;
          serverExited = code;
          const live = liveRef.current;
          const onEvent = live?.muteUpdates
            ? undefined
            : (live?.onEvent ?? input.onEvent);
          const failed = live?.turnFailed;
          if (live) {
            live.turnDone = null;
            live.turnFailed = null;
          }
          void retireOwner(owner, false).catch(() => undefined);
          failed?.(new Error("OpenCode server exited"));
          onEvent?.({ type: "session.ended", code });
        },
        (line) => {
          if (!isCurrentOwner(owner)) return;
          const parsed = parseServerUrlFromOutput(line);
          if (parsed) serverUrl = parsed;
        },
      );

      const port = await freeHarnessPort();
      assertCurrentOwner(owner);
      await spawnChild(
        owner.nativeId,
        path,
        ["serve", `--hostname=127.0.0.1`, `--port=${port}`],
        input.cwd,
        input.networkAllowlist,
        undefined,
        input.sessionId,
      );
      assertCurrentOwner(owner);
    }

    const url =
      generation === "v2"
        ? serverUrl
        : await waitForServerUrl(
            owner,
            () => serverUrl,
            () => serverExited,
            SERVER_TIMEOUT_MS,
          );
    assertCurrentOwner(owner);
    if (serverExited !== undefined)
      throw new Error("OpenCode server exited before startup completed.");
    const client = new OpenCodeClient(
      url,
      service?.directory ?? input.cwd,
      generation,
      service?.password,
    );
    owner.client = client;
    if (canResume && (resume.barrier || resume.needsInterrupt)) {
      await resume.barrier?.();
      assertCurrentOwner(owner);
      await client.abortSession(resume.sessionId, true).catch((error) => {
        assertCurrentOwner(owner);
        if (!isHttpNotFound(error) && !isOpenCodeNotFound(error)) throw error;
      });
      assertCurrentOwner(owner);
    }
    const openCodeSession = await resolveSession(client, {
      owner,
      resume: canResume ? resume : undefined,
      runtimeMode: input.runtimeMode,
      cwd: service?.directory ?? input.cwd,
    });

    assertCurrentOwner(owner);
    const live: Live = {
      owner,
      client,
      openCodeSessionId: openCodeSession.id,
      cwd: input.cwd,
      runtimeMode: input.runtimeMode,
      planning: input.intent === "plan",
      onEvent: input.onEvent,
      approvals: new Map(),
      questions: new Map(),
      nextApprovalUiId: 1,
      sessionParentById: new Map(),
      subagentSessions: new Map(),
      subagentModels: new Map(),
      pendingSubagent: new Map(),
      partById: new Map(),
      emittedTextByPartId: new Map(),
      messageRoleById: new Map(),
      cancelled: false,
      muteUpdates: false,
      turns: Promise.resolve(),
      turnDone: null,
      turnFailed: null,
      turnEndPending: false,
      activeTurn: false,
      operation: {},
      inbox: new OpenCodeV2InboxTracker(),
      awaitedInbox: null,
    };
    owner.live = live;
    liveRef.current = live;
    liveByThread.set(input.sessionId, live);
    resumeByThread.set(input.sessionId, {
      sessionId: openCodeSession.id,
      cwd: input.cwd,
      owner,
    });

    await client.subscribeEvents(
      owner.nativeId,
      (event) => {
        if (!isCurrentLive(live) || live.muteUpdates) return;
        handleEvent(live, event);
      },
      (error) => {
        if (!isCurrentLive(live) || live.muteUpdates || live.cancelled) return;
        if (live.client.generation === "v2") {
          const message = error || "OpenCode event stream ended";
          const onEvent = live.onEvent;
          const failed = live.turnFailed;
          live.turnDone = null;
          live.turnFailed = null;
          if (owner.remoteOwned) {
            owner.remoteOwned = false;
            owner.remoteInvalidation = invalidateRemoteOpenCodeService(
              owner.sessionId,
            );
            void owner.remoteInvalidation.catch(() => undefined);
          }
          void retireOwner(owner, false).catch(() => undefined);
          failed?.(new Error(message));
          onEvent({ type: "session.error", message });
          return;
        }
        if (error) {
          emitLive(live, { type: "session.error", message: error });
          live.turnFailed?.(new Error(error));
        }
      },
    );

    assertCurrentOwner(owner);
    owner.ready = true;
    emitLive(live, {
      type: "session.providerBound",
      providerSessionId: openCodeSession.id,
    });
    assertCurrentOwner(owner);
    emitLive(live, { type: "session.started" });
    return live;
  } finally {
    owner.settle();
  }
}

async function resolveSession(
  client: OpenCodeClient,
  input: {
    owner: Owner;
    resume?: Resume;
    runtimeMode: RuntimeMode;
    cwd: string;
  },
) {
  const permission = buildOpenCodePermissionRules(input.runtimeMode);
  if (input.resume) {
    try {
      const adopted = await client.getSession(input.resume.sessionId);
      assertCurrentOwner(input.owner);
      if (!adopted.directory || sameDirectory(adopted.directory, input.cwd)) {
        await client
          .updateSession(adopted.id, { permission })
          .catch(() => undefined);
        return adopted;
      }
      const forked = await client.forkSession(adopted.id, input.cwd, () =>
        assertCurrentOwner(input.owner),
      );
      assertCurrentOwner(input.owner);
      await client
        .updateSession(forked.id, { permission })
        .catch(() => undefined);
      return forked;
    } catch (error) {
      assertCurrentOwner(input.owner);
      if (
        !isOpenCodeNotFound(error) &&
        !isHttpNotFound(error) &&
        !isEmptySessionFork(error)
      )
        throw error;
    }
  }
  assertCurrentOwner(input.owner);
  return client.createSession({ permission });
}

/** v2 refuses to fork a session without history; nothing is lost by starting fresh. */
function isEmptySessionFork(error: unknown): boolean {
  return (
    error instanceof OpenCodeHttpError &&
    error.status === 400 &&
    stringField(asRecord(error.body), "kind") === "empty_session"
  );
}

async function runTurn(live: Live, input: SendTurnInput): Promise<void> {
  const parsed = parseOpenCodeModelSlug(nativeModelId(input.model));
  if (!parsed) {
    throw new Error(
      "OpenCode models use provider/model ids. Wait for the catalog to load, then pick a model.",
    );
  }
  const parts = [
    ...(input.text.trim()
      ? [{ type: "text" as const, text: input.text.trim() }]
      : []),
    ...toOpenCodeFileParts(input.attachments),
  ];
  if (parts.length === 0) return;

  live.operation = {};
  const guard = requestGuard(live);
  const turnPromise = new Promise<void>((resolve, reject) => {
    live.turnDone = resolve;
    live.turnFailed = reject;
  });
  void turnPromise.catch(() => undefined);
  live.activeTurn = true;
  const v2 = live.client.generation === "v2";
  live.awaitedInbox = v2 ? { kind: "turn" } : null;
  settlePendingTurn(live);

  try {
    const inboxID = await live.client.promptAsync({
      sessionID: live.openCodeSessionId,
      model: parsed,
      agent: openCodeAgentForTurn(input),
      variant: input.modelSettings?.variant,
      parts,
      guard,
    });
    if (!isCurrentLive(live)) {
      if (!live.cancelled) await turnPromise;
      return;
    }
    if (live.cancelled) return;
    input.onAccepted?.();
    if (!isCurrentLive(live)) return;
    if (v2) {
      admitAwaitedInbox(live, inboxID);
    }
    settlePendingTurn(live);
    await turnPromise;
  } catch (error) {
    if (live.cancelled) return;
    if (!isCurrentLive(live)) throw error;
    emitLive(live, {
      type: "session.error",
      message: error instanceof Error ? error.message : String(error),
    });
    throw error;
  } finally {
    live.awaitedInbox = null;
    live.turnDone = null;
    live.turnFailed = null;
  }
}

async function runCompaction(
  live: Live,
  model: { providerID: string; modelID: string },
): Promise<void> {
  live.operation = {};
  const guard = requestGuard(live);
  if (live.client.generation !== "v2") {
    // Unlike prompt_async, summarize responds only after the compaction pass.
    // Keep this outside the normal turn latch: its eventual session.status=idle
    // must not become a pending completion for the next user turn.
    await live.client.summarizeSession(live.openCodeSessionId, model, guard);
    return;
  }
  // v2 only queues the compaction. Hold the turn chain until it actually
  // ends so the next prompt is not sent into a context being rewritten.
  const finished = new Promise<void>((resolve, reject) => {
    live.turnDone = resolve;
    live.turnFailed = reject;
  });
  // Rejections can land before the admission request returns.
  finished.catch(() => undefined);
  live.awaitedInbox = { kind: "compaction" };
  const timer = setTimeout(
    () => live.turnFailed?.(new Error("OpenCode compaction timed out")),
    COMPACTION_TIMEOUT_MS,
  );
  try {
    const inboxID = await live.client.summarizeSession(
      live.openCodeSessionId,
      model,
      guard,
    );
    admitAwaitedInbox(live, inboxID);
    await finished;
  } finally {
    clearTimeout(timer);
    live.awaitedInbox = null;
    live.turnDone = null;
    live.turnFailed = null;
  }
}

function admitAwaitedInbox(live: Live, inboxID: string | undefined): void {
  const awaited = live.awaitedInbox;
  if (!awaited) return;
  awaited.id = inboxID;
  awaited.uncorrelated = !inboxID;
  // Fast runs can finish before the admission response. Prefer the tracked
  // result; an early uncorrelated event might belong to a previously stopped
  // run, so only use it when inbox correlation is unavailable.
  finishAwaitedInbox(
    live,
    !inboxID || !live.inbox.reportsDelivery ? awaited.early : undefined,
  );
}

/**
 * Routes v2 completion events through the awaited inbox item. Returns true
 * when the event belongs to that gate, settling the waiter only when the
 * event finished the item it waits for; earlier runs' late events are dropped.
 */
function gateAwaitedInbox(
  live: Live,
  type: string,
  properties: Record<string, unknown>,
): boolean {
  const awaited = live.awaitedInbox;
  if (!awaited) return false;
  const terminal =
    type === "session.idle" ||
    stringField(properties, "execution") !== undefined ||
    (type === "session.status" &&
      stringField(asRecord(properties.status), "type") === "idle");
  const compactionEnd =
    type === "session.compaction.ended" || type === "session.compaction.failed";
  if (!terminal && !compactionEnd) return false;
  if (!awaited.id) {
    if (awaited.uncorrelated) {
      finishAwaitedInbox(live, inboxFallbackOutcome(type, properties, awaited));
    } else {
      awaited.early ??= inboxFallbackOutcome(type, properties, awaited);
    }
    return true;
  }
  if (live.inbox.outcome(awaited.id)) {
    finishAwaitedInbox(live);
  } else if (!live.inbox.reportsDelivery) {
    // Servers that never report inbox delivery cannot be correlated; keep the
    // uncorrelated completion so a turn cannot wait forever.
    finishAwaitedInbox(live, inboxFallbackOutcome(type, properties, awaited));
  }
  return true;
}

function inboxFallbackOutcome(
  type: string,
  properties: Record<string, unknown>,
  awaited: NonNullable<Live["awaitedInbox"]>,
): OpenCodeV2InboxOutcome | undefined {
  if (type === "session.compaction.ended") {
    return awaited.kind === "compaction" ? { kind: "succeeded" } : undefined;
  }
  if (type === "session.compaction.failed") {
    return awaited.kind === "compaction"
      ? { kind: "failed", error: properties.error }
      : undefined;
  }
  const execution = stringField(properties, "execution");
  if (execution === "failed")
    return { kind: "failed", error: properties.error };
  return { kind: execution === "interrupted" ? "interrupted" : "succeeded" };
}

function finishAwaitedInbox(
  live: Live,
  fallback?: OpenCodeV2InboxOutcome,
): void {
  const awaited = live.awaitedInbox;
  const outcome = (awaited?.id && live.inbox.outcome(awaited.id)) || fallback;
  if (!awaited || !outcome) return;
  live.awaitedInbox = null;
  if (awaited.kind === "compaction") {
    const done = live.turnDone;
    const failed = live.turnFailed;
    live.turnDone = null;
    live.turnFailed = null;
    if (outcome.kind === "succeeded") done?.();
    else
      failed?.(
        new Error(
          outcome.kind === "failed"
            ? sessionErrorMessage(outcome.error)
            : "OpenCode compaction was interrupted",
        ),
      );
    return;
  }
  if (outcome.kind === "failed") {
    emitLive(live, {
      type: "session.error",
      message: sessionErrorMessage(outcome.error),
    });
    finishActiveTurn(live);
    return;
  }
  finishActiveTurn(live, [
    { type: "message.completed" },
    { type: "reasoning.completed" },
  ]);
}

function isDescendantSession(live: Live, sessionId: string): boolean {
  let cur: string | undefined = sessionId;
  const visited = new Set<string>();
  while (cur && !visited.has(cur)) {
    if (cur === live.openCodeSessionId) return true;
    visited.add(cur);
    cur = live.sessionParentById.get(cur);
  }
  return false;
}

function handleEvent(live: Live, event: Record<string, unknown>): void {
  const type = typeof event.type === "string" ? event.type : "";
  const properties = asRecord(event.properties) ?? {};

  if (type === "session.created" || type === "session.updated") {
    const info = asRecord(properties.info);
    const id = stringField(info, "id");
    if (id) {
      const parentId = stringField(info, "parentID");
      live.sessionParentById.set(id, parentId);
    }
    return;
  }

  const payloadSessionId = eventSessionId(event);
  if (payloadSessionId && payloadSessionId !== live.openCodeSessionId) {
    if (
      type === "message.updated" ||
      type === "message.part.updated" ||
      type === "message.part.delta"
    ) {
      handleSubagentEvent(live, payloadSessionId, type, properties);
      return;
    }
    // Only blocking interactions are forwarded otherwise. In particular, a
    // child's idle/error event must never finish the parent's active turn.
    if (type !== "permission.asked" && type !== "question.asked") return;
    const turn = live.turnDone;
    if (!isDescendantSession(live, payloadSessionId)) return;
    if (live.muteUpdates || live.turnDone !== turn) return;
  } else if (live.client.generation === "v2") {
    const awaited = live.awaitedInbox;
    if (live.activeTurn && !live.muteUpdates && payloadSessionId === live.openCodeSessionId &&
        awaited?.kind === "turn" && awaited.id && stringField(properties, "inputID") === awaited.id &&
        (type === "session.compaction.started" || type === "session.compaction.ended" ||
          type === "session.compaction.failed")) {
      emitLive(live, { type: "context.compaction", active: type === "session.compaction.started" });
    }
    live.inbox.observe(type, properties);
    if (gateAwaitedInbox(live, type, properties)) return;
  }

  switch (type) {
    case "message.updated": {
      const info = asRecord(properties.info);
      const id = stringField(info, "id");
      const role = stringField(info, "role");
      const agent = stringField(info, "agent");
      const hidden = agent != null && KNOWN_HIDDEN_AGENTS.has(agent);
      if (id && (role === "user" || role === "assistant")) {
        live.messageRoleById.set(id, hidden ? "hidden" : role);
      }
      // A compaction assistant's usage describes the summarization call, not
      // the rebuilt context. Keep the previous meter value until a real turn
      // reports the post-compaction window level.
      if (role === "assistant" && !hidden) emitContext(live, info);
      break;
    }
    case "message.removed": {
      const messageID = stringField(properties, "messageID");
      if (messageID) live.messageRoleById.delete(messageID);
      break;
    }
    case "message.part.delta": {
      const partID = stringField(properties, "partID");
      const delta = streamTextDelta(properties.delta);
      if (!partID || !delta) break;
      const existing = live.partById.get(partID);
      if (!existing || roleForPart(live, existing) !== "assistant") break;
      const previous =
        live.emittedTextByPartId.get(partID) ?? existing.text ?? "";
      const { nextText, deltaToEmit } = appendOpenCodeAssistantTextDelta(
        previous,
        delta,
      );
      live.emittedTextByPartId.set(partID, nextText);
      if (existing.type === "text" || existing.type === "reasoning") {
        live.partById.set(partID, { ...existing, text: nextText });
      }
      const mapped = textDeltaEvent(existing, deltaToEmit);
      if (mapped) emitLive(live, mapped);
      break;
    }
    case "message.part.updated": {
      const part = parsePart(properties.part);
      if (!part) break;
      live.partById.set(part.id, part);
      if (roleForPart(live, part) === "assistant") {
        emitAssistantText(live, part);
      }
      if (part.type === "tool") emitTool(live, part);
      break;
    }
    case "permission.asked": {
      const id =
        stringField(properties, "id") ?? stringField(properties, "requestID");
      if (!id) break;
      const permission = stringField(properties, "permission") ?? "tool";
      const patterns = Array.isArray(properties.patterns)
        ? properties.patterns.filter(
            (item): item is string => typeof item === "string",
          )
        : [];
      const metadata = asRecord(properties.metadata) ?? {};
      const tool = asRecord(properties.tool) ?? {};
      const callId =
        stringField(properties, "callID") ??
        stringField(properties, "toolCallId") ??
        stringField(tool, "callID") ??
        stringField(tool, "callId") ??
        stringField(metadata, "callID") ??
        stringField(metadata, "toolCallId");
      const kind = toolKindFromName(permission);
      const preview =
        previewFromToolPart({
          id,
          type: "tool",
          tool: permission,
          state: {
            ...metadata,
            input:
              metadata.input ??
              (patterns[0] ? { path: patterns[0] } : undefined),
          },
        }) ??
        (patterns[0]
          ? previewFromToolPart({
              id,
              type: "tool",
              tool: permission,
              state: { input: { path: patterns[0], pattern: patterns[0] } },
            })
          : undefined);
      const title =
        composeToolTitle({
          kind,
          title: permissionTitle(permission, patterns),
          command:
            extractShellCommand(metadata.input) ??
            (permission === "bash" ? patterns[0] : undefined),
          skill: extractSkillName(metadata.input),
          path: preview?.path,
          query: preview?.query,
          previewKind: preview?.kind,
        }) || permissionTitle(permission, patterns);
      if (live.planning) {
        const decision =
          kind === "read" || kind === "search" ? "allow" : "deny";
        void trackRequest(
          live.owner,
          live.client.replyPermission(id, toOpenCodePermissionReply(decision)),
        ).catch(() => undefined);
        break;
      }
      if (live.runtimeMode === "full-access") {
        void trackRequest(
          live.owner,
          live.client.replyPermission(id, "once"),
        ).catch(() => undefined);
        break;
      }
      const uiId = live.nextApprovalUiId++;
      if (callId) {
        emitLive(live, {
          type: "tool.updated",
          callId,
          title,
          kind,
          preview,
        });
      }
      emitLive(live, {
        type: "approval.requested",
        requestId: uiId,
        title,
        kind,
        callId,
        preview,
      });
      void waitApproval(live, uiId, id);
      break;
    }
    case "question.asked": {
      const id =
        stringField(properties, "id") ?? stringField(properties, "requestID");
      if (!id) break;
      const questions = questionsFromUnknown(properties);
      const uiId = live.nextApprovalUiId++;
      emitLive(live, {
        type: "question.asked",
        requestId: uiId,
        title: questionPromptTitle(questions) || "OpenCode question",
        questions,
      });
      void waitQuestion(live, uiId, id, questions);
      break;
    }
    case "session.status": {
      const status = asRecord(properties.status);
      const statusType = stringField(status, "type");
      if (statusType === "retry") {
        const message = stringField(status, "message");
        if (message) emitLive(live, { type: "status", text: message });
        break;
      }
      if (statusType === "idle" && live.activeTurn) {
        finishActiveTurn(live, [
          { type: "message.completed" },
          { type: "reasoning.completed" },
        ]);
      }
      break;
    }
    case "session.idle": {
      // v1 also emits this deprecated event; its turns end on session.status.
      if (live.client.generation === "v2" && live.activeTurn) {
        finishActiveTurn(live, [
          { type: "message.completed" },
          { type: "reasoning.completed" },
        ]);
      }
      break;
    }
    case "session.error": {
      const message = sessionErrorMessage(properties.error);
      emitLive(live, { type: "session.error", message });
      // A stale v2 failure with nothing waiting must not be saved as the next
      // turn's completion. v1 relies on that saved completion.
      if (live.client.generation !== "v2" || live.turnDone) {
        finishActiveTurn(live);
      }
      break;
    }
    default:
      break;
  }
}

export function openCodeAgentForTurn(input: {
  intent?: SendTurnInput["intent"];
  modelSettings?: Record<string, string>;
}): string | undefined {
  if (input.intent === "plan") return "plan";
  if (input.intent === "build") return "build";
  const configured = input.modelSettings?.agent?.trim();
  return configured && configured !== "plan" ? configured : "build";
}

/**
 * OpenCode reports tokens per assistant message but not the window, so the
 * window comes from the catalog entry for the model that produced it.
 */
function emitContext(live: Live, info: Record<string, unknown> | null): void {
  const used = contextUsedFromMessageInfo(info);
  if (used === undefined) return;
  const providerID = stringField(info, "providerID");
  const modelID = stringField(info, "modelID");
  const window =
    providerID && modelID
      ? modelContextWindow(`opencode:${providerID}/${modelID}`)
      : undefined;
  emitLive(live, { type: "context", used, ...(window ? { window } : {}) });
}

function emitAssistantText(live: Live, part: OpenCodePart): void {
  const text = part.text;
  if (text === undefined) return;
  const previous = live.emittedTextByPartId.get(part.id);
  const { latestText, deltaToEmit } = mergeOpenCodeAssistantText(
    previous,
    text,
  );
  live.emittedTextByPartId.set(part.id, latestText);
  const mapped = textDeltaEvent(part, deltaToEmit);
  if (mapped) emitLive(live, mapped);
}

function emitTool(live: Live, part: OpenCodePart): void {
  const callId = part.callID ?? part.id;
  const tool = part.tool ?? "tool";
  const state = part.state ?? {};
  const status = typeof state.status === "string" ? state.status : "pending";
  const kind = toolKindFromName(tool);
  const preview = previewFromToolPart(part);
  const title =
    composeToolTitle({
      kind,
      title: (typeof state.title === "string" && state.title) || tool,
      command: extractShellCommand(state.input),
      skill: extractSkillName(state.input),
      path: preview?.path,
      query: preview?.query,
      previewKind: preview?.kind,
    }) ||
    (typeof state.title === "string" && state.title) ||
    tool;
  const detail = detailFromToolPart(part);
  const tasks = taskListFromToolInput(tool, state.input);
  if (tasks) emitLive(live, { type: "tasks.updated", items: tasks });
  if (status === "pending") {
    emitLive(live, {
      type: "tool.started",
      callId,
      title,
      kind,
      status: "pending",
      preview,
    });
    if (kind === "agent") trackSubagentRow(live, callId, part);
    return;
  }
  emitLive(live, {
    type: status === "pending" ? "tool.started" : "tool.updated",
    callId,
    title,
    kind,
    status:
      status === "error"
        ? "failed"
        : status === "completed"
          ? "completed"
          : status,
    detail,
    preview,
  });
  // Bind after creating the parent block: replayed steps need an owner.
  if (kind === "agent") trackSubagentRow(live, callId, part);
}

/** How many parts an unidentified child may bank before its row is known. */
const MAX_PENDING_SUBAGENT = 64;

/**
 * Task metadata names the child session. Arrival order is not an identity:
 * concurrent tasks can create their sessions in any order.
 */
function trackSubagentRow(
  live: Live,
  callId: string,
  part: OpenCodePart,
): void {
  const named = openCodeChildSessionId(part);
  if (named && named !== live.openCodeSessionId) {
    bindSubagentSession(live, named, callId);
  }
}

function bindSubagentSession(
  live: Live,
  sessionId: string,
  callId: string,
): void {
  if (live.subagentSessions.get(sessionId) === callId) return;
  live.subagentSessions.set(sessionId, callId);
  const model = live.subagentModels.get(sessionId);
  if (model)
    emitLive(live, {
      type: "tool.updated",
      callId,
      kind: "agent",
      agentModel: model,
    });
  const backlog = live.pendingSubagent.get(sessionId);
  live.pendingSubagent.delete(sessionId);
  for (const part of backlog ?? [])
    emitSubagentStep(live, callId, sessionId, part);
}

function handleSubagentEvent(
  live: Live,
  sessionId: string,
  type: string,
  properties: Record<string, unknown>,
): void {
  // The server broadcasts other sessions too. Only retain known descendants.
  let ancestor: string | undefined = sessionId;
  const visited = new Set<string>();
  while (ancestor && !visited.has(ancestor)) {
    if (
      ancestor === live.openCodeSessionId ||
      live.subagentSessions.has(ancestor)
    )
      break;
    visited.add(ancestor);
    ancestor = live.sessionParentById.get(ancestor);
  }
  if (!ancestor || visited.has(ancestor)) return;
  if (type === "message.updated") {
    const info = asRecord(properties.info);
    const id = stringField(info, "id");
    const role = stringField(info, "role");
    const agent = stringField(info, "agent");
    const model = stringField(info, "modelID");
    // Nested agents share the outer trail, but have their own model.
    if (
      role === "assistant" &&
      model &&
      !(agent && KNOWN_HIDDEN_AGENTS.has(agent)) &&
      live.sessionParentById.get(sessionId) === live.openCodeSessionId
    ) {
      live.subagentModels.set(sessionId, model);
      const callId = live.subagentSessions.get(sessionId);
      if (callId)
        emitLive(live, {
          type: "tool.updated",
          callId,
          kind: "agent",
          agentModel: model,
        });
    }
    if (id && (role === "user" || role === "assistant")) {
      live.messageRoleById.set(
        id,
        agent && KNOWN_HIDDEN_AGENTS.has(agent) ? "hidden" : role,
      );
      // Message metadata may follow the first part on a resumed stream.
      for (const part of live.partById.values()) {
        if (part.messageID === id) mirrorSubagentPart(live, sessionId, part);
      }
    }
    return;
  }
  let part =
    type === "message.part.updated" ? parsePart(properties.part) : null;
  if (type === "message.part.delta") {
    const id = stringField(properties, "partID");
    const existing = id ? live.partById.get(id) : undefined;
    const delta = streamTextDelta(properties.delta);
    if (
      existing &&
      delta &&
      (existing.type === "text" || existing.type === "reasoning")
    ) {
      part = { ...existing, text: (existing.text ?? "") + delta };
    }
  }
  if (!part) return;
  live.partById.set(part.id, part);
  mirrorSubagentPart(live, sessionId, part);
}

/**
 * One thing a subagent did, mirrored onto its row. Until the child's session
 * is tied to a row the part is kept, because a task's opening moves arrive
 * before OpenCode reports the session it created for them.
 */
function mirrorSubagentPart(
  live: Live,
  sessionId: string,
  part: OpenCodePart,
): void {
  const callId = live.subagentSessions.get(sessionId);
  if (callId) {
    emitSubagentStep(live, callId, sessionId, part);
    return;
  }
  if (part.type !== "tool" && part.type !== "text" && part.type !== "reasoning")
    return;
  const backlog = live.pendingSubagent.get(sessionId) ?? [];
  const index = backlog.findIndex((entry) => entry.id === part.id);
  if (index >= 0) backlog[index] = part;
  else backlog.push(part);
  if (backlog.length > MAX_PENDING_SUBAGENT) backlog.shift();
  if (!live.pendingSubagent.has(sessionId) && live.pendingSubagent.size >= 32) {
    live.pendingSubagent.delete(live.pendingSubagent.keys().next().value!);
  }
  live.pendingSubagent.set(sessionId, backlog);
}

function emitSubagentStep(
  live: Live,
  callId: string,
  sessionId: string,
  part: OpenCodePart,
): void {
  if (part.messageID && !live.messageRoleById.has(part.messageID)) return;
  if (roleForPart(live, part) !== "assistant") return;
  if (part.type === "text" || part.type === "reasoning") {
    const text = part.text?.trim();
    if (!text) return;
    emitLive(live, {
      type: "agent.step",
      callId,
      stepId: `${sessionId}:${part.id}`,
      kind: part.type === "reasoning" ? "reasoning" : "message",
      text,
    });
    return;
  }
  if (part.type !== "tool") return;
  const tool = part.tool ?? "tool";
  const state = part.state ?? {};
  const status = typeof state.status === "string" ? state.status : "pending";
  const kind = toolKindFromName(tool);
  const preview = previewFromToolPart(part);
  const title =
    composeToolTitle({
      kind,
      title: (typeof state.title === "string" && state.title) || tool,
      command: extractShellCommand(state.input),
      skill: extractSkillName(state.input),
      path: preview?.path,
      query: preview?.query,
      previewKind: preview?.kind,
    }) ||
    (typeof state.title === "string" && state.title) ||
    tool;
  const failed = status === "error";
  emitLive(live, {
    type: "agent.step",
    callId,
    stepId: `${sessionId}:${part.callID ?? part.id}`,
    kind: "tool",
    text: title,
    toolKind: kind,
    status: failed
      ? "failed"
      : status === "completed"
        ? "completed"
        : "in_progress",
    // Only a failure earns detail; a preview's output is never shown here.
    ...(failed ? { detail: detailFromToolPart(part) } : {}),
    ...(preview ? { preview } : {}),
  });
  if (kind === "agent") trackSubagentRow(live, callId, part);
}

async function waitApproval(
  live: Live,
  uiId: number,
  id: string,
): Promise<void> {
  if (!isCurrentLive(live)) return;
  const decision = await new Promise<ApprovalDecision>((resolve) => {
    live.approvals.set(uiId, { id, resolve });
  });
  live.approvals.delete(uiId);
  if (!isCurrentLive(live)) return;
  emitLive(live, { type: "approval.resolved", requestId: uiId, decision });
  if (!isCurrentLive(live)) return;
  await trackRequest(
    live.owner,
    live.client.replyPermission(id, toOpenCodePermissionReply(decision)),
  ).catch(() => undefined);
}

async function waitQuestion(
  live: Live,
  uiId: number,
  id: string,
  questions: UserQuestion[],
): Promise<void> {
  if (!isCurrentLive(live)) return;
  const reply = await new Promise<UserQuestionReply>((resolve) => {
    live.questions.set(uiId, { id, questions, resolve });
  });
  live.questions.delete(uiId);
  if (!isCurrentLive(live)) return;
  emitLive(live, {
    type: "question.resolved",
    requestId: uiId,
    decision: reply.kind,
  });
  if (!isCurrentLive(live)) return;
  if (reply.kind !== "answered") {
    await trackRequest(live.owner, live.client.rejectQuestion(id)).catch(
      () => undefined,
    );
    return;
  }
  const answers = questions.map((question) =>
    selectedAnswerLabels(question, reply),
  );
  await trackRequest(live.owner, live.client.replyQuestion(id, answers)).catch(
    () => undefined,
  );
}

function finishActiveTurn(live: Live, extraEvents: HarnessEvent[] = []): void {
  live.turnEndPending = false;
  live.activeTurn = false;
  for (const event of extraEvents) emitLive(live, event);
  const done = live.turnDone;
  const failed = live.turnFailed;
  live.turnDone = null;
  live.turnFailed = null;
  if (done) {
    done();
    return;
  }
  if (!failed) live.turnEndPending = true;
}

function settlePendingTurn(live: Live): void {
  if (!live.turnEndPending || !live.turnDone) return;
  finishActiveTurn(live);
}

function parsePart(value: unknown): OpenCodePart | null {
  const rec = asRecord(value);
  const id = stringField(rec, "id");
  const type = stringField(rec, "type");
  if (!rec || !id || !type) return null;
  return {
    id,
    type,
    messageID: stringField(rec, "messageID"),
    callID: stringField(rec, "callID"),
    tool: stringField(rec, "tool"),
    text: typeof rec.text === "string" ? rec.text : undefined,
    time: asRecord(rec.time) as OpenCodePart["time"],
    state: asRecord(rec.state) ?? undefined,
  };
}

function roleForPart(
  live: Live,
  part: Pick<OpenCodePart, "messageID" | "type">,
): "assistant" | "user" | "hidden" | undefined {
  if (part.messageID) {
    const known = live.messageRoleById.get(part.messageID);
    if (known) return known;
  }
  return part.type === "tool" ||
    part.type === "text" ||
    part.type === "reasoning"
    ? "assistant"
    : undefined;
}

function isHttpNotFound(error: unknown): boolean {
  return error instanceof OpenCodeHttpError && error.status === 404;
}

async function assertOpenCodeVersion(
  path: string,
  cwd: string,
): Promise<OpenCodeApiGeneration> {
  const output = await execChild(path, ["--version"], cwd).catch(() => "");
  const version = parseOpenCodeVersion(output);
  return assertSupportedOpenCodeVersion(version);
}

function assertNetworkSandbox(
  generation: OpenCodeApiGeneration,
  allowlist: string[] | null | undefined,
): void {
  if (generation === "v2" && allowlist != null) {
    throw new Error(
      "OpenCode 2.x background services cannot enforce a per-session network sandbox.",
    );
  }
}

function waitForServerUrl(
  owner: Owner,
  read: () => string,
  exited: () => number | null | undefined,
  timeoutMs: number,
): Promise<string> {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = (error?: Error, url = "") => {
      clearTimeout(timer);
      owner.rejectReady = undefined;
      if (error) reject(error);
      else resolve(url);
    };
    owner.rejectReady = () =>
      finish(new Error("OpenCode session startup was cancelled."));
    const tick = () => {
      if (!isCurrentOwner(owner)) {
        owner.rejectReady?.();
        return;
      }
      const url = read();
      if (url) {
        finish(undefined, url);
        return;
      }
      if (exited() !== undefined) {
        finish(
          new Error(
            `OpenCode server exited before startup completed (code: ${String(exited())}).`,
          ),
        );
        return;
      }
      if (Date.now() - started >= timeoutMs) {
        finish(new Error("Timed out waiting for OpenCode server"));
        return;
      }
      timer = setTimeout(tick, 50);
    };
    tick();
  });
}

/** Exported for tests. */
export function __openCodeTestReset(): void {
  liveByThread.clear();
  resumeByThread.clear();
  ownersByThread.clear();
  ownedResources.clear();
}
