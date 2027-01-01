import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { getHarnessSessionSnapshot, sendHarnessSessionMessage } from "@/modules/harness/lib/harnessControlBridge";
import { deliverPendingMessages } from "@/modules/teams/lib/teamBus";
import { readTextFile, writeTextFile } from "@/modules/teams/lib/teamFileIo";
import { openAgent, MAX_TEAM_AGENTS } from "@/modules/teams/lib/agentLauncher";
import {
  clearLiveAgentRegistry,
  listLiveAgents,
  registerLiveAgent,
  removeLiveAgent,
} from "@/modules/teams/lib/agentRegistry";
import { dispatchAgentMethod } from "@/modules/teams/lib/agentControlBridge";
import * as teamFs from "@/modules/teams/lib/teamFs";
import * as teamHosts from "@/modules/teams/lib/teamHosts";
import type { TeamState } from "@/modules/teams/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => true) }));
vi.mock("@/modules/teams/lib/teamFileIo", () => ({
  readTextFile: vi.fn(async () => "{}"),
  writeTextFile: vi.fn(),
  ensureDirectory: vi.fn(),
}));
vi.mock("@/modules/harness/lib/harnessControlBridge", () => ({
  sendHarnessSessionMessage: vi.fn(),
  interruptHarnessSession: vi.fn(),
  getHarnessSessionSnapshot: vi.fn(),
}));

const projectPath = "/team";
const caller = { agent_token: "fixture-manager" };
let state: TeamState;

function register(name: string) {
  registerLiveAgent({
    projectPath,
    sessionId: name,
    agentName: name,
    agentToken: `fixture-${name}`,
    role: "roles/orchestrator.md",
    launchedAt: new Date().toISOString(),
    isOrchestrator: true,
    permissions: { canManageAgents: true },
  });
}

beforeEach(() => {
  const files = new Map<string, string>();
  vi.mocked(readTextFile).mockImplementation(
    async (path) => files.get(path) ?? "{}",
  );
  vi.mocked(writeTextFile).mockImplementation(async (path, content) => {
    files.set(path, content);
  });
  register("manager");
  state = {
    $schema: "urn:voktty:team-state:1",
    version: 1,
    updatedAt: "",
    agents: {},
  };
  const agents = [
    { name: "api", runtime: { adapter: "codex", model: "model-a" } },
    { name: "web", runtime: { adapter: "opencode", model: "model-b" } },
  ] as const;
  vi.spyOn(teamFs, "readRoster").mockResolvedValue({
    roster: {
      version: 1,
      agents: [
        { name: "manager", role: "roles/orchestrator.md", start: "always" },
        ...agents.map((agent) => ({
          ...agent,
          start: "on-demand" as const,
          role: "roles/dev.md",
          supervised: false,
        })),
      ],
    },
  });
  vi.spyOn(teamFs, "readRole").mockResolvedValue("Developer");
  vi.spyOn(teamFs, "readTeamState").mockImplementation(async () =>
    structuredClone(state),
  );
  vi.spyOn(teamFs, "writeTeamState").mockImplementation(async (_, next) => {
    state = structuredClone(next);
  });
});

afterEach(() => {
  vi.mocked(getHarnessSessionSnapshot).mockReset();
  teamFs.resetProjectLocks();
  clearLiveAgentRegistry();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

function fixture() {
  let finish!: (ok: boolean) => void;
  let entered!: () => void;
  const started = new Promise<void>((resolve) => {
    entered = resolve;
  });
  const pending = new Promise<boolean>((resolve) => {
    finish = resolve;
  });
  const deps = {
    newSession: vi.fn((adapter?: string, _cwd?: string, model?: string) => ({
      id: `${adapter}-${model}`,
    })),
    cacheSession: vi.fn(),
    onNewHarnessTab: vi.fn(() => 1),
    sendSessionMessage: vi.fn(async (id: string, _message: string) => {
      if (id === "codex-model-a") {
        entered();
        return pending;
      }
      return true;
    }),
  };
  const launch = (agentName: string) =>
    openAgent({ projectPath, agentName, task: `task-${agentName}` }, deps);
  return { deps, launch, started, finish };
}

it("admits another adapter while the first turn waits and preserves its result on late failure", async () => {
  const { launch, started, finish, deps } = fixture();
  const first = launch("api");
  await started;
  try {
    const second = await launch("web");
    expect(second).toMatchObject({
      ok: true,
      agent: "web",
      sessionId: "opencode-model-b",
    });
    expect(deps.sendSessionMessage.mock.calls).toEqual([
      ["codex-model-a", expect.stringContaining("task-api")],
      ["opencode-model-b", expect.stringContaining("task-web")],
    ]);
    state.agents.web.lastVerdict = {
      text: "web complete",
      timestamp: new Date().toISOString(),
    };
  } finally {
    finish(false);
  }
  expect(await first).toMatchObject({
    ok: true,
    agent: "api",
    sessionId: "codex-model-a",
  });
  expect(state.agents.api.status).toBe("awaiting_owner");
  await expect(
    dispatchAgentMethod("agent.result", { agent: "web" }, caller),
  ).resolves.toMatchObject({ verdict: "web complete" });
  await expect(
    dispatchAgentMethod("agent.result", { agent: "api" }, caller),
  ).rejects.toMatchObject({ code: "not_found" });
});

it.each([true, false])(
  "keeps a stopped session idle when dispatch settles with %s",
  async (sent) => {
    const { launch, started, finish, deps } = fixture();
    const first = launch("api");
    await started;
    try {
      await dispatchAgentMethod("agent.stop", { agent: "api" }, caller);
      vi.mocked(readTextFile).mockResolvedValue(
        JSON.stringify({
          messages: [{ to: "api", text: "pending", delivered: false }],
        }),
      );
    } finally {
      finish(sent);
    }
    await first;
    expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
    expect(state.agents.api.status).toBe("idle");
    expect(deps.cacheSession).toHaveBeenCalledTimes(1);
  },
);

it.each([undefined, "other-session", "manager"])(
  "rejects resume when saved session %s disagrees with the live worker",
  async (saved) => {
    const { launch, deps } = fixture();
    expect((await launch("web")).ok).toBe(true);
    if (saved) state.agents.web.sessionId = saved;
    else delete state.agents.web;
    const before = listLiveAgents(projectPath);
    vi.clearAllMocks();
    const result = await openAgent(
      { projectPath, agentName: "web", mode: "resume" },
      deps,
    );
    expect(result).toMatchObject({ ok: false, error: "duplicate_session" });
    expect(deps.newSession).not.toHaveBeenCalled();
    expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
    expect(deps.sendSessionMessage).not.toHaveBeenCalled();
    expect(teamFs.writeTeamState).not.toHaveBeenCalled();
    expect(listLiveAgents(projectPath)).toEqual(before);
  },
);

it("rejects a saved session owned by another agent even without a live worker", async () => {
  const { launch, deps } = fixture();
  expect((await launch("web")).ok).toBe(true);
  removeLiveAgent("opencode-model-b");
  state.agents.web.sessionId = "manager";
  vi.clearAllMocks();
  const result = await openAgent(
    { projectPath, agentName: "web", mode: "resume" },
    deps,
  );
  expect(result).toMatchObject({ ok: false, error: "duplicate_session" });
  expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
  expect(teamFs.writeTeamState).not.toHaveBeenCalled();
});

it.each(["revoke", "replace"])(
  "refuses resume after %s during host resolution",
  async (change) => {
    const { launch, deps } = fixture();
    expect((await launch("web")).ok).toBe(true);
    const worker = listLiveAgents(projectPath).find((s) => s.agentName === "web");
    if (!worker) throw new Error("Missing live worker");
    vi.spyOn(teamHosts, "resolveHostForAgent").mockImplementationOnce(async () => {
      if (change === "revoke") removeLiveAgent(worker.sessionId);
      else registerLiveAgent({ ...worker });
      return { kind: "local" as const };
    });
    vi.clearAllMocks();
    const result = await openAgent(
      { projectPath, agentName: "web", mode: "resume" },
      deps,
    );
    expect(result).toMatchObject({ ok: false, error: "request_failed" });
    expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
    expect(teamFs.writeTeamState).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalledWith(
      "control_register_agent_token",
      expect.anything(),
    );
  },
);

it.each(["revoke", "replace"])(
  "rejects a queued start after requester %s even with identical credentials",
  async (change) => {
    const { deps } = fixture();
    const exclusive = teamFs.runProjectExclusive;
    vi.spyOn(teamFs, "runProjectExclusive").mockImplementationOnce((path, operation) => {
      if (change === "revoke") removeLiveAgent("manager");
      else register("manager");
      return exclusive(path, operation);
    });
    await expect(
      dispatchAgentMethod("agent.start", { agent: "web" }, caller, deps),
    ).rejects.toMatchObject({ code: "forbidden" });
    expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
    expect(teamFs.writeTeamState).not.toHaveBeenCalled();
    expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  },
);

it("rolls back a new agent when the requester retires during persistence", async () => {
  const { deps } = fixture();
  vi.mocked(teamFs.writeTeamState).mockImplementationOnce(async (_, next) => {
    state = structuredClone(next);
    removeLiveAgent("manager");
  });
  await expect(
    dispatchAgentMethod("agent.start", { agent: "web" }, caller, deps),
  ).rejects.toMatchObject({ code: "forbidden" });
  expect(state.agents).toEqual({});
  expect(listLiveAgents(projectPath)).toEqual([]);
  expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
});

it.each(["manager", "web"])(
  "preserves only delivered messages when %s retires between submissions",
  async (name) => {
    const { deps } = fixture();
    const messages = ["one", "two"].map((id) => ({
      id, to: "web", from: "manager", kind: "task", text: id, delivered: false,
    }));
    vi.mocked(readTextFile).mockResolvedValue(JSON.stringify({ messages }));
    vi.mocked(sendHarnessSessionMessage)
      .mockResolvedValueOnce(undefined)
      .mockImplementationOnce(async () => {
        const owner = listLiveAgents(projectPath).find((s) => s.agentName === name);
        if (!owner) throw new Error("Missing participant");
        registerLiveAgent({ ...owner });
      });
    await dispatchAgentMethod("agent.start", { agent: "web" }, caller, deps);
    expect(sendHarnessSessionMessage).toHaveBeenCalledTimes(2);
    const writes = vi.mocked(writeTextFile).mock.calls;
    const saved = writes[writes.length - 1]?.[1];
    expect(JSON.parse(saved ?? "{}").messages).toMatchObject([
      { id: "one", delivered: true },
      { id: "two", delivered: false },
    ]);
  },
);

it("blocks recursive orchestration if the role changes while waiting for admission", async () => {
  const { deps } = fixture();
  const { roster } = await teamFs.readRoster(projectPath);
  if (!roster) throw new Error("Missing team roster");
  vi.mocked(teamFs.readRoster)
    .mockResolvedValueOnce({ roster })
    .mockResolvedValueOnce({
      roster: {
        ...roster,
        agents: [{ name: "web", role: "roles/orchestrator.md", start: "always" }],
      },
    });
  await expect(
    dispatchAgentMethod("agent.start", { agent: "web" }, caller, deps),
  ).rejects.toMatchObject({ code: "forbidden" });
  expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
  expect(teamFs.writeTeamState).not.toHaveBeenCalled();
});

it("isolates a structured quota rejection and recovers the other result without replay", async () => {
  const { launch, deps } = fixture();
  deps.sendSessionMessage.mockRejectedValueOnce({
    code: "insufficient_quota",
    message: "private diagnostic",
  });
  const [first, second] = await Promise.all([launch("api"), launch("web")]);
  expect(first.ok && second.ok).toBe(true);
  expect(state.agents.api.status).toBe("quota_paused");
  expect(state.agents.web.status).toBe("working");
  expect(JSON.stringify(state)).not.toContain("private diagnostic");
  expect(deps.cacheSession).toHaveBeenCalledTimes(2);
  state.agents.web.lastVerdict = {
    text: "web complete",
    timestamp: new Date().toISOString(),
  };
  clearLiveAgentRegistry();
  register("manager");
  await expect(dispatchAgentMethod("agent.result", { agent: "web" }, caller))
    .resolves.toMatchObject({ verdict: "web complete" });
  await expect(dispatchAgentMethod("agent.start", { agent: "api" }, caller, deps))
    .rejects.toMatchObject({ code: "needs_input" });
  expect(deps.sendSessionMessage).toHaveBeenCalledTimes(2);
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
});

it("rejects a request retired while waiting to send a task", async () => {
  const { launch } = fixture();
  await launch("web");
  vi.mocked(teamFs.readTeamState).mockImplementationOnce(async () => {
    register("manager");
    return structuredClone(state);
  });
  await expect(dispatchAgentMethod("agent.send", {
    to: "web", kind: "task", text: "replacement",
  }, caller)).rejects.toMatchObject({ code: "forbidden" });
  expect(state.agents.web.task).toBe("task-web");
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
});

it("keeps a quota pause across idle snapshots, stop and owner inspection", async () => {
  const { launch, deps } = fixture();
  await launch("web");
  state.agents.web.status = "quota_paused";
  vi.mocked(getHarnessSessionSnapshot).mockReturnValue({
    sessionId: "opencode-model-b", state: "idle", harness: "opencode",
    cwd: projectPath, title: "Worker",
  });
  vi.mocked(readTextFile).mockResolvedValue(JSON.stringify({
    messages: [{ to: "web", text: "pending", delivered: false }],
  }));
  vi.clearAllMocks();
  const agent = { agent: "web" };
  await expect(dispatchAgentMethod("agent.status", agent, caller)).resolves.toMatchObject({
    status: "quota_paused",
  });
  await expect(dispatchAgentMethod("agent.wait", { ...agent, until: "idle" }, caller))
    .resolves.toMatchObject({ status: "quota_paused", matched: false });
  await expect(dispatchAgentMethod("agent.list", {}, caller)).resolves.toMatchObject({
    agents: expect.arrayContaining([expect.objectContaining({ name: "web", status: "quota_paused" })]),
  });
  await dispatchAgentMethod("agent.stop", agent, caller);
  expect(state.agents.web.status).toBe("quota_paused");
  await expect(dispatchAgentMethod("agent.send", {
    to: "web", kind: "task", text: "retry",
  }, caller)).rejects.toMatchObject({ code: "needs_input" });
  expect(await deliverPendingMessages(projectPath, "web")).toBe(0);
  await expect(openAgent({ projectPath, agentName: "web", mode: "resume" }, deps))
    .resolves.toMatchObject({ ok: true, mode: "resume" });
  expect(state.agents.web.task).toBe("task-web");
  expect(deps.sendSessionMessage).not.toHaveBeenCalled();
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
});

it.each(["working", "quota_paused", "awaiting_owner", "waiting_approval"] as const)(
  "does not replay a %s assignment after losing the worker registration",
  async (status) => {
    const { launch, deps } = fixture();
    await launch("web");
    state.agents.web.status = status;
    clearLiveAgentRegistry();
    register("manager");
    vi.clearAllMocks();
    for (const mode of ["new", "resume"]) {
      await expect(dispatchAgentMethod("agent.start", {
        agent: "web", task: "task-web", mode,
      }, caller, deps)).rejects.toMatchObject({ code: "needs_input" });
    }
    await expect(dispatchAgentMethod("agent.send", {
      to: "web", kind: "task", text: "task-web",
    }, caller)).rejects.toMatchObject({ code: "needs_input" });
    expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
    expect(teamFs.writeTeamState).not.toHaveBeenCalled();
    expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  },
);

it("keeps the last team slot exclusive while a turn is pending", async () => {
  for (let i = 0; i < MAX_TEAM_AGENTS - 2; i++) register(`member-${i}`);
  const { launch, started, finish } = fixture();
  const first = launch("api");
  await started;
  try {
    expect(await launch("web")).toMatchObject({
      ok: false,
      error: "capacity_exceeded",
    });
    expect(await launch("api")).toMatchObject({
      ok: false,
      error: "duplicate_session",
    });
  } finally {
    finish(true);
  }
  await first;
  expect(listLiveAgents(projectPath)).toHaveLength(MAX_TEAM_AGENTS);
});

it("routes concurrent verdicts back to the matching agent and task", async () => {
  const { launch, started, finish } = fixture();
  const first = launch("api");
  await started;
  try {
    expect((await launch("web")).ok).toBe(true);
    await Promise.all(
      ["api", "web"].map(async (agent) => {
        const live = listLiveAgents(projectPath).find(
          (entry) => entry.agentName === agent,
        );
        if (!live) throw new Error("Missing live worker");
        const task = (await dispatchAgentMethod(
          "agent.send",
          {
            to: agent,
            kind: "task",
            text: `review ${agent}`,
          },
          caller,
        )) as { messageId: string };
        const reply = (await dispatchAgentMethod(
          "agent.send",
          {
            to: "manager",
            kind: "verdict",
            text: `done ${agent}`,
            reply_to: task.messageId,
          },
          { agent_token: live.agentToken, session_id: live.sessionId },
        )) as { messageId: string };
        await expect(
          dispatchAgentMethod("agent.result", { agent }, caller),
        ).resolves.toMatchObject({
          agent,
          verdict: `done ${agent}`,
          messageId: reply.messageId,
        });
      }),
    );
  } finally {
    finish(false);
  }
  await first;
  expect(state.agents.api.lastVerdict?.text).toBe("done api");
  expect(state.agents.web.lastVerdict?.text).toBe("done web");
});

it("revokes only the failed admission and allows retry", async () => {
  const { launch, deps } = fixture();
  deps.onNewHarnessTab.mockImplementationOnce(() => {
    throw new Error("tab unavailable");
  });
  expect(await launch("web")).toMatchObject({
    ok: false,
    error: "request_failed",
  });
  expect(invoke).toHaveBeenCalledWith("control_revoke_agent_token", {
    sessionId: "opencode-model-b",
  });
  expect(listLiveAgents(projectPath).map((agent) => agent.agentName)).toEqual([
    "manager",
  ]);
  expect(deps.sendSessionMessage).not.toHaveBeenCalled();
  expect((await launch("web")).ok).toBe(true);
});

it("releases capacity before opening a tab when persistence fails", async () => {
  const { launch, deps } = fixture();
  vi.mocked(teamFs.writeTeamState).mockRejectedValueOnce(
    new Error("write failed"),
  );
  expect(await launch("web")).toMatchObject({
    ok: false,
    error: "request_failed",
  });
  expect(deps.onNewHarnessTab).not.toHaveBeenCalled();
  expect(deps.cacheSession).not.toHaveBeenCalled();
  expect(listLiveAgents(projectPath).map((agent) => agent.agentName)).toEqual([
    "manager",
  ]);
  expect((await launch("web")).ok).toBe(true);
});
