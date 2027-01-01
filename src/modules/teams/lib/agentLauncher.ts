import { resolveAgentModel, rosterAdapter } from "@/modules/teams/lib/agentRuntime";
import { requiresAssignmentReview } from "@/modules/teams/lib/assignmentRecovery";
export { resolveAgentModel } from "@/modules/teams/lib/agentRuntime";
import type {
  AgentDefinition,
  AgentRoster,
} from "@/modules/workspace-kit/lib/configTypes";
import { HARNESSES, type HarnessId } from "@/modules/harness/lib/session";
import { sendHarnessSessionMessage } from "@/modules/harness/lib/harnessControlBridge";
import { modelEffortSetting, resolveModel } from "@/modules/harness/lib/models";
import type { SshConnection } from "@/modules/ssh/types";
import {
  generateAgentToken,
  getLiveAgentBySessionId,
  listLiveAgents,
  registerLiveAgentWithControl,
  revokeLiveAgent,
} from "./agentRegistry";
import {
  readRole,
  readRoster,
  readTeamState,
  runProjectExclusive,
  verifyGenericLaunch,
  writeTeamState,
} from "./teamFs";
import { isModelForbidden, isOrchestratorRole } from "./rosterValidation";
export { isModelForbidden, isOrchestratorRole } from "./rosterValidation";
import { resolveHostForAgent } from "./teamHosts";
import { writeRemoteMailboxMessage } from "./remoteMailbox";
import { prepareTeamProject } from "@/modules/teams/lib/teamProject";
import { assertRemoteAgentSupported } from "@/modules/harness/lib/harness/remoteAgents";
import type { LiveAgentSession, OpenAgentParams, OpenAgentResult, TeamAgentStatus } from "../types";

export const MAX_TEAM_AGENTS = 6;

export function parseAgentCopyName(name: string): {
  baseName: string;
  copyNumber?: number;
} {
  const match = /^(.*?)-(\d+)$/.exec(name);
  if (match && match[1] && match[2]) {
    const copyNum = parseInt(match[2], 10);
    if (!Number.isNaN(copyNum) && copyNum > 0) {
      return { baseName: match[1], copyNumber: copyNum };
    }
  }
  return { baseName: name, copyNumber: undefined };
}

export type AgentIdentityResolution =
  | {
      ok: true;
      effectiveAgentName: string;
      baseName: string;
      copyNumber?: number;
      isCopy: boolean;
      agentDef: AgentDefinition;
    }
  | {
      ok: false;
      error: "invalid_params" | "agent_not_found";
      reason: string;
    };

export function resolveAgentIdentity(
  agentName: string,
  roster: AgentRoster,
  requestedCopy?: number,
): AgentIdentityResolution {
  if (!agentName || typeof agentName !== "string") {
    return {
      ok: false,
      error: "invalid_params",
      reason: "Agent name is required",
    };
  }

  // If explicit copy requested
  if (requestedCopy !== undefined) {
    if (
      !Number.isInteger(requestedCopy) ||
      requestedCopy < 2 ||
      requestedCopy > MAX_TEAM_AGENTS
    ) {
      return {
        ok: false,
        error: "invalid_params",
        reason: `Copy number must be between 2 and ${MAX_TEAM_AGENTS}`,
      };
    }
    const agentDef = roster.agents.find((a) => a.name === agentName);
    if (!agentDef) {
      return {
        ok: false,
        error: "agent_not_found",
        reason: `Agent '${agentName}' was not found in team roster`,
      };
    }
    if (isOrchestratorRole(agentDef.role)) {
      return {
        ok: false,
        error: "invalid_params",
        reason: "Copies of the orchestrator agent are forbidden",
      };
    }
    return {
      ok: true,
      effectiveAgentName: `${agentName}-${requestedCopy}`,
      baseName: agentName,
      copyNumber: requestedCopy,
      isCopy: true,
      agentDef,
    };
  }

  // I2: exact name first
  const exactDef = roster.agents.find((a) => a.name === agentName);
  if (exactDef) {
    return {
      ok: true,
      effectiveAgentName: agentName,
      baseName: agentName,
      copyNumber: undefined,
      isCopy: false,
      agentDef: exactDef,
    };
  }

  // Not exact: check if it's a copy pattern (e.g. "nodo-2")
  const parsed = parseAgentCopyName(agentName);
  if (parsed.copyNumber !== undefined) {
    const copyNum = parsed.copyNumber;
    if (copyNum < 2 || copyNum > MAX_TEAM_AGENTS) {
      return {
        ok: false,
        error: "invalid_params",
        reason: `Copy number must be between 2 and ${MAX_TEAM_AGENTS}`,
      };
    }
    const baseDef = roster.agents.find((a) => a.name === parsed.baseName);
    if (!baseDef) {
      return {
        ok: false,
        error: "agent_not_found",
        reason: `Agent '${agentName}' was not found in team roster`,
      };
    }
    if (isOrchestratorRole(baseDef.role)) {
      return {
        ok: false,
        error: "invalid_params",
        reason: "Copies of the orchestrator agent are forbidden",
      };
    }
    return {
      ok: true,
      effectiveAgentName: agentName,
      baseName: parsed.baseName,
      copyNumber: copyNum,
      isCopy: true,
      agentDef: baseDef,
    };
  }

  return {
    ok: false,
    error: "agent_not_found",
    reason: `Agent '${agentName}' was not found in team roster`,
  };
}

export function resolveWorktreePath(
  projectPath: string,
  copyName: string,
): string {
  // Worktree path outside the repository and outside .voktty/
  const normalized = projectPath.replace(/[\/\\]+$/, "");
  const isSlash = normalized.includes("/");
  const sep = isSlash ? "/" : "\\";
  const lastSep = normalized.lastIndexOf(sep);
  const parentDir = lastSep > 0 ? normalized.slice(0, lastSep) : normalized;
  const projBase = lastSep > 0 ? normalized.slice(lastSep + 1) : "workspace";
  return `${parentDir}${sep}${projBase}-worktrees${sep}${copyName}`;
}

export function resolveAgentAdapter(
  agent: AgentDefinition,
  roster: AgentRoster,
): HarnessId {
  const adapter = rosterAdapter(agent, roster);
  // Map kit adapter names to HarnessId
  if (adapter === "claude-code" || adapter === "claude") return "claude";
  if (adapter === "antigravity" || adapter === "gemini") return "gemini";
  if (adapter === "codex") return "codex";
  if (adapter === "opencode") return "opencode";
  if (adapter === "cursor") return "cursor";
  if (adapter === "grok") return "grok";
  if (adapter === "pi") return "pi";
  if (adapter === "hermes") return "hermes";
  if (adapter === "generic") {
    throw new Error(
      "Generic adapter is not supported yet; please use an official adapter (claude-code, codex, antigravity, opencode, cursor, grok, pi, hermes)",
    );
  }
  if (HARNESSES.includes(adapter as HarnessId)) {
    return adapter as HarnessId;
  }
  throw new Error(`Unknown or unsupported adapter '${adapter}'`);
}

const EFFORT_LEVELS = ["low", "medium", "high", "xhigh", "max"] as const;

const HARNESS_SUPPORTED_EFFORTS: Partial<Record<HarnessId, readonly string[]>> = {
  claude: ["low", "medium", "high", "xhigh", "max"],
  codex: ["low", "medium", "high", "xhigh"],
  gemini: ["low", "medium", "high"],
  grok: ["low", "medium", "high", "xhigh"],
  cursor: ["low", "medium", "high"],
  hermes: ["low", "medium", "high"],
};

export type EffortResolution =
  | {
      ok: true;
      effectiveEffort?: string;
      degradedFrom?: string;
      ignoredInherited?: boolean;
      warning?: string;
    }
  | { ok: false; error: "unsupported_effort"; reason: string };

export function resolveEffectiveEffort(
  requestedEffort: string | undefined,
  harnessId: HarnessId,
  modelId?: string,
  source: "agent" | "defaults" | "none" = "agent",
): EffortResolution {
  if (!requestedEffort) {
    return { ok: true, effectiveEffort: undefined };
  }
  const model = resolveModel(harnessId, modelId);
  const setting = modelEffortSetting(model);
  let supportedValues: readonly string[] | undefined;

  if (setting && setting.options.length > 0) {
    supportedValues = setting.options.map((o) => o.value);
  } else {
    supportedValues = HARNESS_SUPPORTED_EFFORTS[harnessId];
  }

  if (!supportedValues || supportedValues.length === 0) {
    if (source === "defaults") {
      return {
        ok: true,
        effectiveEffort: undefined,
        ignoredInherited: true,
        warning: `Default effort '${requestedEffort}' ignored: harness '${harnessId}' does not support reasoning effort`,
      };
    }
    return {
      ok: false,
      error: "unsupported_effort",
      reason: `Harness '${harnessId}' with model '${model.id}' does not support reasoning effort`,
    };
  }

  if (supportedValues.includes(requestedEffort)) {
    return { ok: true, effectiveEffort: requestedEffort };
  }

  // Attempt degradation along EFFORT_LEVELS scale
  const reqIdx = EFFORT_LEVELS.indexOf(requestedEffort as any);
  if (reqIdx !== -1) {
    const supportedWithIndices = supportedValues
      .map((val) => ({ val, idx: EFFORT_LEVELS.indexOf(val as any) }))
      .filter((item) => item.idx !== -1);

    if (supportedWithIndices.length > 0) {
      supportedWithIndices.sort((a, b) => {
        const distA = Math.abs(a.idx - reqIdx);
        const distB = Math.abs(b.idx - reqIdx);
        if (distA !== distB) return distA - distB;
        return a.idx - b.idx;
      });
      const closest = supportedWithIndices[0];
      return {
        ok: true,
        effectiveEffort: closest.val,
        degradedFrom: requestedEffort,
      };
    }
  }

  if (source === "defaults") {
    return {
      ok: true,
      effectiveEffort: undefined,
      ignoredInherited: true,
      warning: `Default effort '${requestedEffort}' ignored: unsupported on harness '${harnessId}' and cannot be degraded`,
    };
  }

  return {
    ok: false,
    error: "unsupported_effort",
    reason: `Effort level '${requestedEffort}' is not supported by model '${model.id}' on harness '${harnessId}' and cannot be degraded`,
  };
}

export type ResolvedEffortSource = {
  effort?: string;
  source: "agent" | "defaults" | "none";
};

export function resolveAgentEffort(
  agent: AgentDefinition,
  roster: AgentRoster,
): string | undefined {
  return agent.runtime?.effort ?? roster.defaults?.runtime?.effort ?? undefined;
}

export function resolveAgentEffortWithSource(
  agent: AgentDefinition,
  roster: AgentRoster,
): ResolvedEffortSource {
  if (
    agent.runtime?.effort &&
    typeof agent.runtime.effort === "string" &&
    agent.runtime.effort.trim()
  ) {
    return { effort: agent.runtime.effort.trim(), source: "agent" };
  }
  if (
    roster.defaults?.runtime?.effort &&
    typeof roster.defaults.runtime.effort === "string" &&
    roster.defaults.runtime.effort.trim()
  ) {
    return { effort: roster.defaults.runtime.effort.trim(), source: "defaults" };
  }
  return { effort: undefined, source: "none" };
}

export function resolveAgentSupervised(
  agent: AgentDefinition,
  _roster: AgentRoster,
  requested?: boolean,
): boolean {
  // Decision 3: Supervised by default, unless roster entry declares automatic.
  // Rule 7: Supervised can only harden, never relax.
  const rosterSupervised = (agent as { supervised?: boolean }).supervised !== false;
  if (rosterSupervised) {
    return true;
  }
  return requested === true;
}

export type LauncherDependencies = {
  requesterCurrent?: () => boolean;
  onNewHarnessTab?: (spaceId?: string, cwd?: string, sessionId?: string) => number;
  newSession: (
    harnessId?: any,
    cwd?: string,
    model?: string,
    runtimeMode?: any,
    modelSettings?: Record<string, string>,
  ) => { id: string; composerSeed?: string; [key: string]: any };
  cacheSession: (session: any) => void;
  sendSessionMessage?: (sessionId: string, message: string) => Promise<boolean>;
  ensureWorktree?: (projectPath: string, copyName: string) => Promise<string>;
  sshConnections?: readonly SshConnection[] | null;
};

async function openRegisteredTab(
  open: () => number,
  sessionId: string,
  registration: LiveAgentSession,
  kind: "new" | "resume" | "live",
  requesterCurrent: () => boolean,
): Promise<number | undefined> {
  if (getLiveAgentBySessionId(sessionId) !== registration) return undefined;
  try {
    const tabId = requesterCurrent() ? open() : -1;
    if (Number.isSafeInteger(tabId) && tabId >= 0) return tabId;
  } catch {
    // A throwing opener and an invalid tab ID both leave admission incomplete.
  }
  if (kind !== "live" && getLiveAgentBySessionId(sessionId) === registration) {
    await revokeLiveAgent(sessionId);
    if (kind === "new") {
      const { evictCachedSession } = await import("@/modules/harness/lib/sessionStore");
      if (!getLiveAgentBySessionId(sessionId)) evictCachedSession(sessionId);
    }
  }
  return undefined;
}

export async function openAgent(
  params: OpenAgentParams,
  deps: LauncherDependencies,
): Promise<OpenAgentResult> {
  type Admission = OpenAgentResult & {
    initialTurn?: () => Promise<boolean>;
    deliveryCurrent?: () => boolean;
  };
  const requesterCurrent = deps.requesterCurrent ?? (() => true);
  const retired: OpenAgentResult = {
    ok: false, agent: params.agentName, sessionId: "", mode: params.mode ?? "new",
    supervised: true, error: "request_failed", reason: "Requesting session retired",
  };
  const { initialTurn, deliveryCurrent, ...result } = await runProjectExclusive<Admission>(params.projectPath, async () => {
    if (!requesterCurrent()) return retired;
    const openTab = deps.onNewHarnessTab;
    if (typeof openTab !== "function") {
      return {
        ok: false,
        agent: params.agentName,
        sessionId: "",
        mode: params.mode ?? "new",
        supervised: true,
        error: "request_failed",
        reason: "No harness tab opener is available in the current window context",
      };
    }

    const { roster, error: rosterError } = await readRoster(params.projectPath);
    if (!roster) {
      return {
        ok: false,
        agent: params.agentName,
        sessionId: "",
        mode: params.mode ?? "new",
        supervised: true,
        error: "invalid_roster",
        reason: rosterError ?? "Roster could not be loaded or parsed",
      };
    }

    // I2 & I3: Resolve identity (exact name first, copy limits 2..MAX_TEAM_AGENTS, orchestrator copies forbidden)
    const identity = resolveAgentIdentity(params.agentName, roster, params.copy);
    if (!identity.ok) {
      return {
        ok: false,
        agent: params.agentName,
        sessionId: "",
        mode: params.mode ?? "new",
        supervised: true,
        error: identity.error,
        reason: identity.reason,
      };
    }

    const { effectiveAgentName, isCopy, agentDef } = identity;
    if (deps.requesterCurrent && isOrchestratorRole(agentDef.role)) {
      return {
        ok: false, agent: effectiveAgentName, sessionId: "",
        mode: params.mode ?? "new", supervised: true, error: "forbidden",
        reason: "Only the owner can launch an orchestrator",
      };
    }

    if (isCopy && params.projectPath.startsWith("remote://")) {
      return {
        ok: false, agent: effectiveAgentName, sessionId: "",
        mode: params.mode ?? "new", supervised: true, error: "invalid_params",
        reason: "Agent copies with worktrees are not supported on remote SSH hosts",
      };
    }

    const model = resolveAgentModel(agentDef, roster, params.model);
    if (model && isModelForbidden(model, roster)) {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode: params.mode ?? "new",
        supervised: true,
        error: "forbidden_model",
        reason: `Model '${model}' is in forbiddenModels policy and cannot be launched`,
      };
    }

    const rawAdapter = rosterAdapter(agentDef, roster);

    if (rawAdapter === "generic") {
      const command = agentDef.runtime?.command;
      if (!command || !command.trim()) {
        return {
          ok: false,
          agent: effectiveAgentName,
          sessionId: "",
          mode: params.mode ?? "new",
          supervised: true,
          error: "invalid_roster",
          reason: `Agent '${effectiveAgentName}' uses generic adapter but has no command specified`,
        };
      }
      try {
        await verifyGenericLaunch(
          params.projectPath,
          effectiveAgentName,
          command,
        );
      } catch (err: unknown) {
        const msg = err instanceof Error ? err.message : String(err);
        if (msg.includes("has not been approved")) {
          return {
            ok: false,
            agent: effectiveAgentName,
            sessionId: "",
            mode: params.mode ?? "new",
            supervised: true,
            error: "approval_required",
            reason: msg,
          };
        }
        return {
          ok: false,
          agent: effectiveAgentName,
          sessionId: "",
          mode: params.mode ?? "new",
          supervised: true,
          error: "not_supported",
          reason: msg,
        };
      }
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode: params.mode ?? "new",
        supervised: true,
        error: "not_supported",
        reason:
          "Generic adapter is not supported yet; please use an official adapter (claude-code, codex, antigravity, opencode, cursor, grok, pi, hermes)",
      };
    }

    const mode = params.mode ?? "new";
    const live = listLiveAgents(params.projectPath);
    const matches = live.filter((s) => s.agentName === effectiveAgentName);
    const active = matches[0];
    const state = await readTeamState(params.projectPath);
    const savedId = mode === "resume" ? state.agents[effectiveAgentName]?.sessionId : undefined;
    const savedOwner = savedId ? getLiveAgentBySessionId(savedId) : undefined;
    const saved = state.agents[effectiveAgentName];
    const ownerInspection = !deps.requesterCurrent && savedId && !params.task;
    if (!ownerInspection && (deps.requesterCurrent
      ? requiresAssignmentReview(saved, active?.sessionId)
      : saved?.status === "quota_paused")) {
      return {
        ok: false, agent: effectiveAgentName, sessionId: "", mode,
        supervised: true, error: "needs_input",
        reason: "Review the previous assignment and result before starting more work",
      };
    }

    if (matches.length > 1 || active !== savedOwner) {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: active?.sessionId ?? "",
        mode,
        supervised: true,
        error: "duplicate_session",
        reason: active
          ? `Agent '${effectiveAgentName}' already has an active running session (${active.sessionId})`
          : "Saved session belongs to another live agent",
      };
    }

    if (!active && live.length >= MAX_TEAM_AGENTS) {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode,
        supervised: true,
        error: "capacity_exceeded",
        reason: `Team has reached the maximum of ${MAX_TEAM_AGENTS} concurrent agents`,
      };
    }

    const supervised = resolveAgentSupervised(agentDef, roster, params.supervised);
    const isOrch = isOrchestratorRole(agentDef.role);

    // E6: Resolve host (local vs ssh:<alias>) and check configuration
    const hostResolution = await resolveHostForAgent(
      agentDef,
      roster,
      params.projectPath,
      deps.sshConnections,
    );

    if (hostResolution.kind === "unconfigured") {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode,
        supervised: true,
        error: "host_unconfigured",
        reason: hostResolution.reason,
      };
    }

    if (hostResolution.kind === "invalid") {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode,
        supervised: true,
        error: "invalid_params",
        reason: hostResolution.reason,
      };
    }

    if (isCopy && hostResolution.kind === "ssh") {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode,
        supervised: true,
        error: "invalid_params",
        reason: "Agent copies with worktrees are not supported on remote SSH hosts",
      };
    }

    // B1 & R2: If agent is a copy, ensure worktree exists and is authorized natively in Rust.
    // The path returned by ensure_agent_worktree is used as session cwd, as the value
    // persisted in team state, and for resume validation (R2).
    let copyWorktreePath: string | undefined;
    if (!requesterCurrent()) return retired;
    if (isCopy) {
      try {
        if (typeof deps.ensureWorktree === "function") {
          copyWorktreePath = await deps.ensureWorktree(
            params.projectPath,
            effectiveAgentName,
          );
        } else {
          const { invoke } = await import("@tauri-apps/api/core");
          if (!requesterCurrent()) return retired;
          const res = await invoke<string>("ensure_agent_worktree", {
            projectPath: params.projectPath,
            copyName: effectiveAgentName,
          });
          if (typeof res === "string" && res.trim()) {
            copyWorktreePath = res;
          } else {
            copyWorktreePath = resolveWorktreePath(
              params.projectPath,
              effectiveAgentName,
            );
          }
        }
      } catch (err: unknown) {
        return {
          ok: false,
          agent: effectiveAgentName,
          sessionId: "",
          mode,
          supervised,
          error: "request_failed",
          reason: `Failed to ensure worktree for agent copy: ${err instanceof Error ? err.message : String(err)}`,
        };
      }
    }

    const sessionCwd =
      hostResolution.kind === "ssh"
        ? hostResolution.sessionCwd
        : copyWorktreePath ?? params.projectPath;

    try {
      assertRemoteAgentSupported(resolveAgentAdapter(agentDef, roster), sessionCwd);
      if (!requesterCurrent()) return retired;
      await prepareTeamProject(sessionCwd);
    } catch (error) {
      return {
        ok: false, agent: effectiveAgentName, sessionId: "", mode,
        supervised, error: "not_supported",
        reason: error instanceof Error ? error.message : String(error),
      };
    }

    if (!requesterCurrent()) return retired;
    if (mode === "resume" && state.agents[effectiveAgentName]?.sessionId) {
      const existingSessionId = state.agents[effectiveAgentName].sessionId!;

      // I5 & R2: Validate saved worktree path matches canonical worktree returned by Rust
      if (isCopy) {
        const savedWorktree = state.agents[effectiveAgentName].worktree ?? null;
        if (savedWorktree !== copyWorktreePath) {
          return {
            ok: false,
            agent: effectiveAgentName,
            sessionId: existingSessionId,
            mode: "resume",
            supervised,
            error: "invalid_params",
            reason: `Saved worktree path '${savedWorktree}' does not match canonical worktree path '${copyWorktreePath}'`,
          };
        }
      }

      const existingLive = getLiveAgentBySessionId(existingSessionId);
      if (existingLive !== savedOwner) {
        return {
          ok: false, agent: effectiveAgentName, sessionId: existingSessionId,
          mode, supervised, error: "request_failed",
          reason: "Session registration changed during resume",
        };
      }
      const agentToken = existingLive?.agentToken ?? generateAgentToken();
      const isRemote = hostResolution.kind === "ssh";
      const remoteHostStr = isRemote ? `ssh:${hostResolution.alias}` : undefined;
      const remoteConnId = isRemote ? hostResolution.connectionId : undefined;

      const registration = {
        sessionId: existingSessionId,
        agentName: effectiveAgentName,
        projectPath: params.projectPath,
        role: agentDef.role,
        isOrchestrator: isOrch,
        permissions: {
          canManageAgents: isOrch,
        },
        launchedAt: existingLive?.launchedAt ?? new Date().toISOString(),
        agentToken,
        ...(isRemote
          ? {
              host: remoteHostStr,
              isRemote: true,
              remoteConnectionId: remoteConnId,
            }
          : {}),
      };

      if (!(await registerLiveAgentWithControl(registration))) {
        return {
          ok: false,
          agent: effectiveAgentName,
          sessionId: existingSessionId,
          mode: "resume",
          supervised,
          error: "request_failed",
          reason: "Failed to register agent token with native control plane",
        };
      }

      const tabId = await openRegisteredTab(
        () => openTab(params.spaceId, sessionCwd, existingSessionId),
        existingSessionId,
        registration,
        existingLive ? "live" : "resume",
        requesterCurrent,
      );

      if (typeof tabId !== "number") {
        return {
          ok: false,
          agent: effectiveAgentName,
          sessionId: existingSessionId,
          mode: "resume",
          supervised,
          error: "request_failed",
          reason: "Harness tab opener failed to create a tab",
        };
      }

      const now = new Date().toISOString();
      state.agents[effectiveAgentName] = {
        ...state.agents[effectiveAgentName],
        lastOpenedAt: now,
        supervised,
        ...(isRemote ? { host: remoteHostStr } : {}),
        ...(params.task
          ? {
              task: params.task,
              currentTaskStartedAt: now,
              lastVerdict: undefined,
              status: "working" as TeamAgentStatus,
            }
          : {}),
      };
      await writeTeamState(params.projectPath, state);

      if (isRemote && params.task && requesterCurrent()) {
        try {
          await writeRemoteMailboxMessage(sessionCwd, effectiveAgentName, {
            from: "owner",
            to: effectiveAgentName,
            kind: "task",
            text: params.task,
            sentAt: now,
          });
        } catch (err: unknown) {
          // I2: Record failure in agent state so the owner sees it
          const errMsg = `Failed to write initial task to remote mailbox: ${err instanceof Error ? err.message : String(err)}`;
          state.agents[effectiveAgentName] = {
            ...state.agents[effectiveAgentName],
            lastError: errMsg,
          };
          await writeTeamState(params.projectPath, state);
        }
      }

      return {
        ok: true,
        agent: effectiveAgentName,
        sessionId: existingSessionId,
        tabId,
        mode: "resume",
        supervised,
        deliveryCurrent: () => requesterCurrent() &&
          getLiveAgentBySessionId(existingSessionId) === registration,
      };
    }

    // Mode: "new"
    const roleContent = await readRole(params.projectPath, agentDef.role);
    if (!requesterCurrent()) return retired;
    const promptSeed = roleContent
      ? `Role (${agentDef.role}):\n${roleContent}\n\nTask:\n${params.task || "Await instructions from orchestrator or owner."}`
      : params.task || "Await instructions from orchestrator or owner.";

    let harnessId: HarnessId;
    try {
      harnessId = resolveAgentAdapter(agentDef, roster);
    } catch (err: unknown) {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode: "new",
        supervised,
        error: "not_supported",
        reason: err instanceof Error ? err.message : String(err),
      };
    }

    const effortInfo = resolveAgentEffortWithSource(agentDef, roster);
    const effortResolution = resolveEffectiveEffort(
      effortInfo.effort,
      harnessId,
      model,
      effortInfo.source,
    );
    if (!effortResolution.ok) {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: "",
        mode: "new",
        supervised,
        error: effortResolution.error,
        reason: effortResolution.reason,
      };
    }

    const modelSettings = effortResolution.effectiveEffort
      ? { effort: effortResolution.effectiveEffort }
      : undefined;
    const runtimeMode = supervised ? "supervised" : "auto";
    const session = modelSettings
      ? deps.newSession(harnessId, sessionCwd, model, runtimeMode, modelSettings)
      : deps.newSession(harnessId, sessionCwd, model, runtimeMode);

    if (supervised) {
      session.composerSeed = promptSeed;
    }
    const agentToken = generateAgentToken();
    const isRemote = hostResolution.kind === "ssh";
    const remoteHostStr = isRemote ? `ssh:${hostResolution.alias}` : undefined;
    const remoteConnId = isRemote ? hostResolution.connectionId : undefined;

    // 1. Register token with native control plane
    const registration = {
      sessionId: session.id,
      agentName: effectiveAgentName,
      projectPath: params.projectPath,
      role: agentDef.role,
      isOrchestrator: isOrch,
      permissions: {
        canManageAgents: isOrch,
      },
      launchedAt: new Date().toISOString(),
      agentToken,
      ...(isRemote
        ? {
            host: remoteHostStr,
            isRemote: true,
            remoteConnectionId: remoteConnId,
          }
        : {}),
    };

    if (!(await registerLiveAgentWithControl(registration))) {
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: session.id,
        mode: "new",
        supervised,
        error: "request_failed",
        reason: "Failed to register agent token with native control plane",
      };
    }

    if (!requesterCurrent()) {
      if (getLiveAgentBySessionId(session.id) === registration) {
        await revokeLiveAgent(session.id);
      }
      return retired;
    }
    const now = new Date().toISOString();
    const previous = state.agents[effectiveAgentName];
    state.agents[effectiveAgentName] = {
      ...state.agents[effectiveAgentName],
      sessionId: session.id,
      lastOpenedAt: now,
      status: supervised ? "awaiting_owner" : "working",
      task: params.task || "Await assignment.",
      currentTaskStartedAt: now,
      lastVerdict: undefined,
      supervised,
      worktree: copyWorktreePath ?? null,
      ...(isRemote ? { host: remoteHostStr } : {}),
    };
    try {
      await writeTeamState(params.projectPath, state);
    } catch {
      if (getLiveAgentBySessionId(session.id) === registration) {
        await revokeLiveAgent(session.id);
      }
      return {
        ok: false, agent: effectiveAgentName, sessionId: session.id,
        mode: "new", supervised, error: "request_failed",
        reason: "Failed to save team state before opening the agent",
      };
    }

    const tabId = await openRegisteredTab(
      () => {
        deps.cacheSession(session);
        return openTab(params.spaceId, sessionCwd, session.id);
      },
      session.id,
      registration,
      "new",
      requesterCurrent,
    );

    if (typeof tabId !== "number") {
      if (previous) state.agents[effectiveAgentName] = previous;
      else delete state.agents[effectiveAgentName];
      await writeTeamState(params.projectPath, state);
      return {
        ok: false,
        agent: effectiveAgentName,
        sessionId: session.id,
        mode: "new",
        supervised,
        error: "request_failed",
        reason: "Harness tab opener failed to create a tab",
      };
    }

    if (isRemote && params.task && requesterCurrent()) {
      try {
        await writeRemoteMailboxMessage(sessionCwd, effectiveAgentName, {
          from: "owner",
          to: effectiveAgentName,
          kind: "task",
          text: params.task,
          sentAt: now,
        });
      } catch (err: unknown) {
        // I2: Record failure in agent state so the owner sees it
        const errMsg = `Failed to write initial task to remote mailbox: ${err instanceof Error ? err.message : String(err)}`;
        state.agents[effectiveAgentName] = {
          ...state.agents[effectiveAgentName],
          lastError: errMsg,
        };
        await writeTeamState(params.projectPath, state);
      }
    }

    const current = () => getLiveAgentBySessionId(session.id) === registration;
    const initialTurn = async () => {
      if (!current()) return false;
      let sendSucceeded = false;
      let quotaPaused = false;
      try {
        if (requesterCurrent()) {
          if (deps.sendSessionMessage) {
            sendSucceeded = await deps.sendSessionMessage(session.id, promptSeed);
          } else {
            await sendHarnessSessionMessage(session.id, promptSeed);
            sendSucceeded = true;
          }
        }
      } catch (error) {
        quotaPaused = typeof error === "object" && error !== null &&
          "code" in error && error.code === "insufficient_quota";
      }

      if (sendSucceeded) return current();
      if (!current()) return false;
      await runProjectExclusive(params.projectPath, async () => {
        const latest = await readTeamState(params.projectPath);
        const agent = latest.agents[effectiveAgentName];
        if (!current() || agent?.sessionId !== session.id || agent.status !== "working" ||
            agent.currentTaskStartedAt !== now || agent.lastVerdict) return;
        if (!quotaPaused && requesterCurrent()) {
          session.composerSeed = promptSeed;
          deps.cacheSession(session);
        }
        agent.status = quotaPaused ? "quota_paused" : "awaiting_owner";
        await writeTeamState(params.projectPath, latest);
      });
      return false;
    };

    return {
      ok: true,
      agent: effectiveAgentName,
      sessionId: session.id,
      tabId,
      mode: "new",
      supervised,
      ...(effortResolution.warning ? { warning: effortResolution.warning } : {}),
      initialTurn: supervised ? undefined : initialTurn,
      deliveryCurrent: () => requesterCurrent() && current(),
    };
  });

  // The adapter may need another project operation to finish its turn.
  if (initialTurn && !(await initialTurn())) return result;

  // S1: Deliver any pending messages queued for this agent once session is active
  if (result.ok && (!result.supervised || result.mode === "resume")) {
    try {
      const { deliverPendingMessages } = await import("./teamBus");
      if (!deliveryCurrent?.()) return result;
      await deliverPendingMessages(params.projectPath, result.agent, {
        sessionId: result.sessionId,
        mode: result.mode,
        current: deliveryCurrent,
      });
    } catch {
      // Non-blocking
    }
  }

  return result;
}
