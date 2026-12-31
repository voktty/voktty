import { afterEach, expect, it, vi } from "vitest";
import { dispatchAgentMethod } from "@/modules/teams/lib/agentControlBridge";
import {
  clearLiveAgentRegistry,
  getLiveAgentBySessionId,
  getLiveAgentByToken,
  registerLiveAgent,
  registerLiveAgentWithControl,
} from "@/modules/teams/lib/agentRegistry";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const worker = {
  sessionId: "worker",
  agentName: "dev",
  projectPath: "/fixture",
  agentToken: "a".repeat(32),
  role: "roles/dev.md",
  isOrchestrator: false,
  launchedAt: "2026-01-01T00:00:00Z",
  permissions: { canManageAgents: false },
};

afterEach(() => {
  clearLiveAgentRegistry();
  invoke.mockReset();
});

it("retires the old token on replacement and checks the caller session", async () => {
  registerLiveAgent(worker);
  const replacement = { ...worker, agentToken: "b".repeat(32) };
  registerLiveAgent(replacement);
  expect(getLiveAgentByToken(worker.agentToken)).toBeUndefined();
  await expect(dispatchAgentMethod("agent.list", {}, {
    session_id: "other",
    agent_token: replacement.agentToken,
  })).rejects.toMatchObject({ code: "forbidden" });
});

it("cannot rebind an active token to another session, project or privilege", () => {
  registerLiveAgent(worker);
  for (const change of [{ sessionId: "other" }, { projectPath: "/other" },
    { agentName: "dev-2" }, { isOrchestrator: true }, { remoteConnectionId: "other" }]) {
    expect(() => registerLiveAgent({ ...worker, ...change })).toThrow();
    expect(getLiveAgentByToken(worker.agentToken)).toBe(worker);
  }
});

it.each([false, true])("ignores a late native registration result (%s)", async (ok) => {
  let settle!: (ok: boolean) => void;
  invoke.mockReturnValueOnce(new Promise<boolean>((resolve) => { settle = resolve; }));
  const pending = registerLiveAgentWithControl(worker);
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
  expect(invoke).toHaveBeenCalledWith("control_register_agent_token", {
    sessionId: worker.sessionId, token: worker.agentToken, project: worker.projectPath,
    agentName: worker.agentName,
  });
  const replacement = { ...worker, agentToken: "b".repeat(32) };
  registerLiveAgent(replacement);
  settle(ok);
  expect(await pending).toBe(false);
  expect(getLiveAgentBySessionId(worker.sessionId)).toBe(replacement);
});
