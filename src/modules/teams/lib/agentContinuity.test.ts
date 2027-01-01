import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { dispatchAgentMethod } from "@/modules/teams/lib/agentControlBridge";
import { openAgent } from "@/modules/teams/lib/agentLauncher";
import { deliverPendingMessages } from "@/modules/teams/lib/teamBus";
import { beginTeamCompaction, trackTeamWaits } from "@/modules/teams/lib/runtimeObservation";
import {
  clearLiveAgentRegistry,
  registerLiveAgent,
} from "@/modules/teams/lib/agentRegistry";
import { readTeamState, writeTeamState } from "@/modules/teams/lib/teamFs";
import { readTextFile, writeTextFile } from "@/modules/teams/lib/teamFileIo";
import {
  getHarnessSessionSnapshot,
  sendHarnessSessionMessage,
} from "@/modules/harness/lib/harnessControlBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => true) }));
vi.mock("@/modules/teams/lib/teamFileIo", () => ({
  readTextFile: vi.fn(),
  writeTextFile: vi.fn(),
  ensureDirectory: vi.fn(),
}));
vi.mock("@/modules/harness/lib/harnessControlBridge", () => ({
  getHarnessSessionSnapshot: vi.fn(() => null),
  sendHarnessSessionMessage: vi.fn(),
}));

const root = "/fixture";
const files = new Map<string, string>();
function register(sessionId: string, agentName: string, projectPath = root) {
  const agentToken = crypto.randomUUID();
  registerLiveAgent({
    sessionId,
    agentName,
    agentToken,
    projectPath,
    role: "roles/dev.md",
    isOrchestrator: false,
    permissions: { canManageAgents: false },
    launchedAt: new Date().toISOString(),
  });
  return { agent_token: agentToken, session_id: sessionId };
}
function snapshot(timestamp: string, started = "2026-11-01T10:00:00Z") {
  files.set(
    "agents.json",
    JSON.stringify({
      agents: {
        author: { sessionId: "author-session", status: "idle" },
        worker: {
          sessionId: "worker-session",
          status: "idle",
          task: "T-42",
          currentTaskStartedAt: started,
          lastVerdict: {
            text: "test report",
            timestamp,
            messageId: "reply-42",
          },
        },
      },
    }),
  );
}
beforeEach(() => {
  files.set("agents.json", "{}");
  files.set(
    "bus.json",
    JSON.stringify({
      version: 1,
      messages: ["author", "worker"].map((to) => ({
        id: `pending-${to}`,
        from: "lead",
        to,
        text: "follow up",
        kind: "task",
        delivered: false,
      })),
    }),
  );
  files.set(
    "agents-roster",
    JSON.stringify({
      version: 1,
      agents: ["author", "worker"].map((name) => ({
        name,
        role: "roles/dev.md",
        runtime: { adapter: "codex" },
        start: "on-demand",
      })),
    }),
  );
  vi.mocked(readTextFile).mockImplementation(async (path) => {
    const key = path.endsWith("team/agents.json")
      ? "agents-roster"
      : path.slice(path.lastIndexOf("/") + 1);
    return files.get(key) ?? "{}";
  });
  vi.mocked(writeTextFile).mockImplementation(async (path, text) => {
    files.set(path.slice(path.lastIndexOf("/") + 1), text);
  });
});
afterEach(() => {
  vi.mocked(getHarnessSessionSnapshot).mockReturnValue(null);
  clearLiveAgentRegistry();
  files.clear();
  vi.clearAllMocks();
});

const cli = process.env.VOKTTY_TEST_CLI;

it.skipIf(!cli).each(["approval", "verdict", "messages", "resolved", "compaction", "test"])("rechecks CLI %s batches across team registration changes", async (kind) => {
  if (!cli) throw new Error("Missing test CLI");
  const bridge = await vi.importActual<typeof import("@/modules/harness/lib/harnessControlBridge")>(
    "@/modules/harness/lib/harnessControlBridge",
  );
  const { newSession } = await import("@/modules/harness/lib/session");
  vi.mocked(getHarnessSessionSnapshot).mockImplementation(bridge.getHarnessSessionSnapshot);
  const folder = realpathSync(mkdtempSync(join(tmpdir(), "voktty-observe-")));
  const project = join(folder, "project");
  const state = join(folder, "private");
  const session = newSession("codex", project);
  session.id = "worker-session";
  session.blocks = [{ id: "request", role: "approval", text: "", approval: { requestId: 7 } }];
  const submit = vi.fn();
  const unregister = bridge.registerHarnessSessionHandle(session.id, {
    getSession: () => session,
    submit,
  });
  const token = crypto.randomUUID().replace(/-/g, "").repeat(2);
  const server = createServer((socket) => {
    socket.setTimeout(5000, () => socket.destroy());
    socket.on("error", () => socket.destroy());
    let input = "";
    socket.setEncoding("utf8");
    const read = async (chunk: string) => {
      input += chunk;
      if (input.length > 65536) return socket.destroy();
      if (!input.includes("\n")) return;
      socket.off("data", read);
      try {
        const request = JSON.parse(input);
        if (request.token !== token || request.method !== "agent.wait") return socket.destroy();
        const result = await dispatchAgentMethod(request.method, request.params, request.caller);
        const reply = { protocol: 1, id: request.id, ok: true, result };
        socket.end(`${JSON.stringify(reply)}\n`);
      } catch {
        socket.destroy();
      }
    };
    socket.on("data", read);
  });
  try {
    mkdirSync(project);
    mkdirSync(state, { mode: 0o700 });
    await new Promise<void>((ready, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", ready);
    });
    const address = server.address();
    if (!address || typeof address === "string") throw new Error("Missing control address");
    const execute = promisify(execFile);
    const env = { PATH: process.env.PATH, HOME: folder };
    await execute(resolve(cli), ["memory", "init"], { cwd: project, env, timeout: 10000 });
    snapshot("2026-11-01T10:01:00Z");
    const worker = register(session.id, "worker", project);
    let reader = register("reader", "author", project);
    const inbox = async (pending: boolean | null) => {
      const { stdout } = await execute(resolve(cli), [
        "memory", "brief", "T-42", "--coordination", "--messages-from", "worker", "--json",
      ], {
        cwd: project,
        timeout: 10000,
        env: {
          ...env,
          VOKTTY_CONTROL_ADDR: `127.0.0.1:${address.port}`,
          VOKTTY_CONTROL_TOKEN: token,
          VOKTTY_AGENT_TOKEN: reader.agent_token,
          VOKTTY_SESSION_ID: reader.session_id,
        },
      });
      expect(stdout).not.toContain("private result");
      expect(JSON.parse(stdout).result.worktree.coordination.mailbox).toEqual({
        source: "agent.wait", from: "worker", pending,
        observedAt: pending === null ? null : expect.any(Number),
        ageSeconds: null,
      });
    };
    const poll = async (batch?: string, history = false, cursor?: string) => {
      const { stdout } = await execute(resolve(cli), [
        "memory", batch ? "ack" : "events", "reviewer",
        kind === "messages" ? "--messages-from" : `--${kind}-of`, kind === "test" ? "cargo:test" : "worker",
        "--state-dir", state, "--json", ...(batch ? ["--batch", batch] : []),
        ...(history ? ["--history", "--limit", "1"] : []),
        ...(cursor ? ["--cursor", cursor] : []),
      ], {
        cwd: project,
        timeout: 10000,
        env: {
          ...env,
          VOKTTY_CONTROL_ADDR: `127.0.0.1:${address.port}`,
          VOKTTY_CONTROL_TOKEN: token,
          VOKTTY_AGENT_TOKEN: reader.agent_token,
          VOKTTY_SESSION_ID: reader.session_id,
        },
      });
      return JSON.parse(stdout).result;
    };
    if (kind === "test") {
      const { native } = await import("@/modules/ai/lib/native");
      const { useTaskStore } = await import("@/modules/workbench/taskStore");
      const store = useTaskStore.getState();
      const spawn = vi.spyOn(native, "shellBgSpawn").mockResolvedValue(81);
      const logs = vi.spyOn(native, "shellBgLogs").mockResolvedValue({
        bytes: "private output", next_offset: 14, dropped: 0, exited: true, exit_code: 1,
      });
      try {
        await store.load(project, "local");
        await store.start({ id: "cargo:test", source: "cargo", label: "test", kind: "test", command: "cargo test" });
        expect((await poll()).items).toEqual([]);
        await store.poll();
        const completed = await poll();
        expect(completed.items).toMatchObject([{ kind, source: "cargo:test" }]);
        expect(JSON.stringify(completed)).not.toContain("private output");
        expect((await poll(completed.batch)).acknowledged).toBe(true);
        expect((await poll()).items).toEqual([]);
        expect(spawn).toHaveBeenCalledTimes(1);
        expect(logs).toHaveBeenCalledTimes(1);
      } finally {
        store.clearOutput();
        spawn.mockRestore();
        logs.mockRestore();
      }
      return;
    }
    if (kind === "resolved" || kind === "compaction") {
      expect((await poll()).items).toEqual([]);
      const publish = () => {
        if (kind === "compaction") return beginTeamCompaction(session.id, () => true);
        const track = trackTeamWaits(session.id, () => true);
        track?.({ type: "approval.requested", requestId: 7, title: "private" });
        track?.({ type: "approval.resolved", requestId: 7, decision: "deny" });
      };
      const finish = publish();
      const first = await poll();
      expect(first.items).toMatchObject([{ kind, source: "worker" }]);
      expect(await poll()).toEqual(first);
      publish();
      finish?.();
      await expect(poll(first.batch)).rejects.toThrow();
      const current = await poll();
      expect(current.items).not.toEqual(first.items);
      expect((await poll(current.batch)).acknowledged).toBe(true);
      expect((await poll()).items).toEqual([]);
      register(session.id, "worker", project);
      expect((await poll()).items).toEqual([]);
      expect((await poll(undefined, true)).retained).toBe(2);
      expect(writeTextFile).not.toHaveBeenCalled();
      expect(submit).not.toHaveBeenCalled();
      return;
    }
    if (kind === "verdict" || kind === "messages") {
      const timestamp = "2024-01-01T00:00:00Z";
      snapshot(timestamp, timestamp);
      if (kind === "messages") await inbox(false);
      expect((await poll()).items).toEqual([]);
      files.set("bus.json", JSON.stringify({ version: 1, messages: [{
        from: "author", to: "worker", kind: "task", id: "job", hop: 0, delivered: true, timestamp,
      }] }));
      if (kind === "messages") vi.mocked(sendHarnessSessionMessage).mockRejectedValueOnce(new Error("offline"));
      await dispatchAgentMethod("agent.send", {
        to: "author", kind: kind === "messages" ? "status" : kind, text: "private result", reply_to: "job",
      }, worker);
      vi.clearAllMocks();
      const published = await poll();
      if (kind === "messages") await inbox(true);
      expect(published.items).toMatchObject([{ kind, source: "worker" }]);
      expect(JSON.stringify(published)).not.toContain("private result");
      expect(await poll()).toEqual(published);
      reader = register("reader", "author", project);
      await expect(poll(published.batch)).rejects.toThrow();
      const renewed = await poll();
      expect(renewed.items).not.toEqual(published.items);
      expect((await poll(renewed.batch)).acknowledged).toBe(true);
      if (kind === "messages") await inbox(true);
      expect((await poll()).items).toEqual([]);
      const history = await poll(undefined, true);
      expect(history.retained).toBe(2);
      expect(history.items.map(({ id }: { id: string }) => id)).toEqual([renewed.items[0].id]);
      expect(history.cursor).toBeTruthy();
      clearLiveAgentRegistry();
      if (kind === "messages") await inbox(null);
      await expect(poll(undefined, true, history.cursor)).rejects.toThrow();
      register(session.id, "worker", project);
      reader = register("reader", "author", project);
      const older = await poll(undefined, true, history.cursor);
      expect(older.items).toMatchObject([{ id: published.items[0].id }]);
      expect(older.cursor).toBeNull();
      expect((await poll()).items).toEqual([]);
      expect(JSON.stringify(older)).not.toContain("private result");
      expect(JSON.stringify(history)).not.toContain("private result");
      expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
      expect(writeTextFile).not.toHaveBeenCalled();
      expect(submit).not.toHaveBeenCalled();
      return;
    }
    const original = await poll();
    expect(original.items).toMatchObject([{ kind: "approval", source: "worker" }]);
    register(session.id, "worker", project);
    await expect(poll(original.batch)).rejects.toThrow();
    const replacement = await poll();
    expect(replacement.items).not.toEqual(original.items);
    reader = register("reader", "author", project);
    await expect(poll(replacement.batch)).rejects.toThrow();
    const current = await poll();
    expect(current.items).not.toEqual(replacement.items);
    expect((await poll(current.batch)).acknowledged).toBe(true);
    expect((await poll()).items).toEqual([]);
    session.blocks = [];
    expect((await poll(undefined, true)).retained).toBe(3);
    expect(submit).not.toHaveBeenCalled();
    expect(writeTextFile).not.toHaveBeenCalled();
  } finally {
    server.close();
    unregister();
    rmSync(folder, { recursive: true, force: true });
  }
}, 30000);

it("scopes approval revisions to both registrations and the live requests", async () => {
  const bridge = await vi.importActual<typeof import("@/modules/harness/lib/harnessControlBridge")>(
    "@/modules/harness/lib/harnessControlBridge",
  );
  const { newSession } = await import("@/modules/harness/lib/session");
  const session = newSession("codex", root);
  session.id = "worker-session";
  const request = () => ({ id: "a1", role: "approval" as const, text: "private", approval: { requestId: 1 } });
  session.blocks = [request()];
  const submit = vi.fn();
  const unregister = bridge.registerHarnessSessionHandle(session.id, {
    getSession: () => session,
    submit,
  });
  vi.mocked(getHarnessSessionSnapshot).mockImplementation(bridge.getHarnessSessionSnapshot);
  try {
    snapshot("2026-11-01T10:01:00Z");
    register(session.id, "worker");
    const reader = register("reader", "author");
    const observe = async (caller = reader) => {
      const result = await dispatchAgentMethod(
        "agent.wait",
        { agent: "worker", until: "waiting_approval" },
        caller,
      );
      expect(JSON.stringify(result)).not.toContain("private");
      return (result as { approvalRevision?: string }).approvalRevision;
    };
    const first = await observe();
    expect(first).toMatch(/^[a-f0-9-]{36}$/);
    expect(await observe()).toBe(first);
    expect(bridge.getHarnessSessionSnapshot(session.id)).not.toHaveProperty("approvalRevision");
    expect(await observe(register("other", "lead"))).not.toBe(first);
    expect(await observe()).toBe(first);
    session.blocks = [request()];
    const second = await observe();
    expect(second).not.toBe(first);
    register(session.id, "worker");
    expect(await observe()).not.toBe(second);
    session.blocks = [];
    expect(await observe()).toBeUndefined();
    expect(submit).not.toHaveBeenCalled();
    expect(writeTextFile).not.toHaveBeenCalled();
  } finally {
    unregister();
  }
});

it("observes approval only for the registered worker without submitting a turn", async () => {
  snapshot("2026-11-01T10:01:00Z");
  const caller = register("reader", "author");
  register("worker-session", "worker");
  const wait = (until = "waiting_approval") =>
    dispatchAgentMethod("agent.wait", { agent: "worker", until }, caller);
  const live = vi.mocked(getHarnessSessionSnapshot);
  live.mockReturnValue({
    sessionId: "worker-session",
    harness: "codex",
    cwd: root,
    title: "Worker",
    state: "working",
    pendingApproval: true,
  });
  await expect(wait()).resolves.toMatchObject({
    matched: true,
    condition: "waiting_approval",
    status: "waiting_approval",
  });
  await expect(wait("verdict")).rejects.toMatchObject({ code: "needs_input" });
  const observation = {
    agent: "worker",
    until: "waiting_approval",
    memoryObservation: true,
    project: root,
    reader: "forged",
  };
  await expect(dispatchAgentMethod("agent.wait", observation, caller))
    .resolves.toMatchObject({ reader: "author" });
  await expect(dispatchAgentMethod("agent.wait", observation, {
    agent_token: caller.agent_token,
  })).rejects.toMatchObject({ code: "forbidden" });
  register("worker-session", "another-worker");
  await expect(wait()).resolves.toMatchObject({ matched: false });
  register("worker-session", "worker", "/other");
  await expect(wait()).resolves.toMatchObject({ matched: false });
  expect(live).toHaveBeenCalledTimes(3);
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  expect(writeTextFile).not.toHaveBeenCalled();
});

it("keeps live model and approval observations scoped to their registered project", async () => {
  snapshot("2026-11-01T10:01:00Z");
  const caller = register("reader", "author");
  const live = vi.mocked(getHarnessSessionSnapshot);
  live.mockReturnValue({
    sessionId: "worker-session",
    harness: "codex",
    cwd: root,
    title: "Worker",
    state: "waiting",
    model: "active-model",
    pendingApproval: true,
  });
  const check = async (active: boolean) => {
    const expected = {
      status: active ? "waiting_approval" : "idle",
      pendingApprovals: active ? 1 : 0,
    };
    await expect(
      dispatchAgentMethod("agent.status", { agent: "worker" }, caller),
    ).resolves.toMatchObject(expected);
    await expect(dispatchAgentMethod("agent.list", {}, caller)).resolves.toMatchObject({
      agents: expect.arrayContaining([
        expect.objectContaining({
          ...expected,
          name: "worker",
          model: active ? "active-model" : "default",
        }),
      ]),
    });
  };
  register("worker-session", "worker", "/other");
  await check(false);
  register("worker-session", "another-worker");
  await check(false);
  expect(live).not.toHaveBeenCalled();
  register("worker-session", "worker");
  await check(true);
  live.mockImplementationOnce(() => {
    queueMicrotask(() => register("worker-session", "worker"));
    return {
      sessionId: "worker-session",
      harness: "codex",
      cwd: root,
      title: "Worker",
      state: "working",
    };
  });
  await expect(dispatchAgentMethod("agent.list", {}, caller)).rejects.toMatchObject({
    code: "request_failed",
  });
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  expect(writeTextFile).not.toHaveBeenCalled();
});

it.each(["agent.list", "agent.status", "agent.result"])(
  "retires a pending %s read when its caller is replaced",
  async (method) => {
    snapshot("2026-11-01T10:01:00Z");
    const caller = register("reader", "author");
    const pending = dispatchAgentMethod(method, { agent: "worker" }, caller);
    register("reader", "author");
    await expect(pending).rejects.toMatchObject({ code: "forbidden" });
    expect(writeTextFile).not.toHaveBeenCalled();
  },
);

it("ignores persisted approval flags after the live session disconnects", async () => {
  const caller = register("reader", "author");
  const wait = () =>
    dispatchAgentMethod(
      "agent.wait",
      { agent: "worker", until: "waiting_approval" },
      caller,
    );
  for (const status of ["waiting_approval", "awaiting_owner"]) {
    files.set(
      "agents.json",
      JSON.stringify({
        agents: { worker: { sessionId: "worker-session", status } },
      }),
    );
    await expect(wait()).resolves.toMatchObject({ matched: false });
  }
  vi.mocked(readTextFile).mockImplementationOnce(async () => {
    register("reader", "author");
    return "{}";
  });
  await expect(wait()).rejects.toMatchObject({ code: "forbidden" });
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  expect(writeTextFile).not.toHaveBeenCalled();
});

it.each(["delivery", "edit"])("retires queued publications after %s without trusting restored messages", async (change) => {
  const timestamp = "2024-01-01T00:00:00Z";
  snapshot(timestamp, timestamp);
  const task = { from: "author", to: "worker", kind: "task", hop: 0, delivered: true, timestamp };
  files.set("bus.json", JSON.stringify({ version: 1, messages: [
    { ...task, id: "one" }, { ...task, id: "two" },
    { ...task, id: "forged", to: "author", from: "worker", text: "unverified", delivered: false },
  ] }));
  const author = register("author-session", "author");
  const worker = register("worker-session", "worker");
  const observe = (caller = author) => dispatchAgentMethod("agent.wait", {
    agent: "worker", until: "pending_message", memoryObservation: true, project: root,
  }, caller);
  const queue = async (reply_to: string) => {
    vi.mocked(sendHarnessSessionMessage).mockRejectedValueOnce(new Error("offline"));
    await dispatchAgentMethod("agent.send", {
      to: "author", kind: "status", text: "private message", reply_to,
    }, worker);
    vi.clearAllMocks();
  };
  await expect(observe()).resolves.toMatchObject({ matched: false });
  files.set("bus.json", JSON.stringify({ version: 1, messages: [
    { ...task, id: "one" }, { ...task, id: "two" },
  ] }));
  await queue("one");
  const first = await observe();
  expect(first).toMatchObject({ matched: true, messageRevision: expect.any(String) });
  await expect(observe(register("other", "lead"))).resolves.toMatchObject({ matched: false });
  await queue("two");
  const second = await observe();
  expect(second).not.toEqual(first);
  await expect(observe()).resolves.toEqual(second);
  const original = files.get("bus.json");
  if (!original) throw new Error("Missing bus");
  files.set("bus.json", "{");
  await expect(observe()).rejects.toThrow("unavailable");
  files.set("bus.json", original);
  await expect(observe()).resolves.toEqual(second);
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  expect(writeTextFile).not.toHaveBeenCalled();
  if (change === "delivery") {
    expect(await deliverPendingMessages(root, "author")).toBe(2);
    vi.clearAllMocks();
  } else {
    files.set("bus.json", original.replace(/private message/g, "modified"));
  }
  await expect(observe()).resolves.toMatchObject({ matched: false });
  files.set("bus.json", original);
  await expect(observe()).resolves.toMatchObject({ matched: false });
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  expect(writeTextFile).not.toHaveBeenCalled();
});

it.each(["poll", "save"])("retires published verdicts on task change at %s", async (phase) => {
  const timestamp = "2024-01-01T00:00:00Z";
  snapshot(timestamp, timestamp);
  files.set("bus.json", JSON.stringify({ version: 1, messages: [{
    from: "author", to: "worker", kind: "task", id: "job", hop: 0, delivered: true, timestamp,
  }] }));
  const author = register("author-session", "author");
  const worker = register("worker-session", "worker");
  const observe = (caller = author) => dispatchAgentMethod("agent.wait", {
    agent: "worker", until: "verdict", memoryObservation: true, project: root,
  }, caller);
  await expect(observe()).resolves.toMatchObject({ matched: false });
  await dispatchAgentMethod("agent.send", {
    to: "author", kind: "verdict", text: "private result", reply_to: "job",
  }, worker);
  const saved = files.get("agents.json");
  if (!saved) throw new Error("Missing published team state");
  vi.clearAllMocks();
  const first = await observe();
  expect(first).toEqual({
    ok: true, agent: "worker", reader: "author", condition: "verdict",
    matched: true, verdictRevision: expect.any(String),
  });
  await expect(observe()).resolves.toEqual(first);
  await expect(observe(register("other", "lead"))).resolves.toMatchObject({ matched: false });
  const next = register("author-session", "author");
  const renewed = await observe(next);
  expect(renewed).toMatchObject({ matched: true });
  expect(renewed).not.toEqual(first);
  const changed = JSON.parse(saved);
  changed.agents.worker.task = "replacement";
  if (phase === "save") {
    vi.mocked(writeTextFile).mockRejectedValueOnce(new Error("write failed"));
    await expect(writeTeamState(root, changed)).rejects.toThrow("write failed");
    await expect(observe(next)).resolves.toEqual(renewed);
    await writeTeamState(root, changed);
    vi.clearAllMocks();
  } else {
    files.set("agents.json", JSON.stringify(changed));
    await expect(observe(next)).resolves.toMatchObject({ matched: false });
  }
  files.set("agents.json", saved);
  await expect(observe(next)).resolves.toMatchObject({ matched: false });
  expect(writeTextFile).not.toHaveBeenCalled();
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
});

it("recovers a current verdict after losing the session without draining either queue", async () => {
  snapshot("2026-11-01T05:10:00-05:00");
  register("worker-session", "worker");
  clearLiveAgentRegistry();
  const caller = register("new-reader", "author");
  const poll = (method: string) =>
    dispatchAgentMethod(method, { agent: "worker" }, caller);
  const queued = files.get("bus.json");
  for (let i = 0; i < 2; i++) {
    await expect(poll("agent.status")).resolves.toMatchObject({
      task: "T-42",
      lastVerdict: "test report",
    });
    await expect(poll("agent.wait")).resolves.toMatchObject({
      matched: true,
      verdict: "test report",
    });
    await expect(poll("agent.result")).resolves.toMatchObject({
      messageId: "reply-42",
      verdict: "test report",
    });
  }
  expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  expect(writeTextFile).not.toHaveBeenCalled();
  expect(files.get("bus.json")).toBe(queued);
});

it("retries a disconnected worker only on explicit resume and preserves the other inbox", async () => {
  snapshot("2026-11-01T10:01:00Z");
  const caller = register("new-reader", "author");
  const resume = () =>
    openAgent(
      { projectPath: root, agentName: "worker", mode: "resume" },
      {
        onNewHarnessTab: () => 1,
        newSession: vi.fn(),
        cacheSession: vi.fn(),
      },
    );
  const queue = () => JSON.parse(files.get("bus.json") ?? "{}").messages;
  vi.mocked(sendHarnessSessionMessage).mockRejectedValueOnce(
    new Error("disconnected"),
  );
  expect((await resume()).ok).toBe(true);
  expect(queue()).toMatchObject([{ delivered: false }, { delivered: false }]);
  await dispatchAgentMethod("agent.wait", { agent: "worker" }, caller);
  expect(sendHarnessSessionMessage).toHaveBeenCalledTimes(1);
  expect((await resume()).ok).toBe(true);
  expect(queue()).toMatchObject([{ delivered: false }, { delivered: true }]);
  expect((await resume()).ok).toBe(true);
  expect(sendHarnessSessionMessage).toHaveBeenCalledTimes(2);
  expect(sendHarnessSessionMessage).toHaveBeenLastCalledWith(
    "worker-session",
    expect.stringContaining("pending-worker"),
  );
  await expect(
    dispatchAgentMethod("agent.result", { agent: "worker" }, caller),
  ).resolves.toMatchObject({ messageId: "reply-42" });
});

it.each([true, false])(
  "rejects a late verdict before delivery (same timestamp %s)",
  async (sameTime) => {
    const timestamp = "2026-11-01T10:00:00Z";
    snapshot(timestamp);
    const task = {
      from: "author",
      to: "worker",
      kind: "task",
      hop: 0,
      delivered: true,
      timestamp,
    };
    const messages = sameTime
      ? [
          { ...task, id: "old" },
          { ...task, id: "current" },
        ]
      : [{ ...task, id: "old", timestamp: "2026-11-01T09:00:00Z" }];
    files.set("bus.json", JSON.stringify({ version: 1, messages }));
    const worker = register("worker-session", "worker");
    const report = (reply_to: string) =>
      dispatchAgentMethod(
        "agent.send",
        { to: "author", kind: "verdict", text: "done", reply_to },
        worker,
      );
    await expect(report("old")).rejects.toThrow("superseded task");
    expect(writeTextFile).not.toHaveBeenCalled();
    expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
    if (sameTime)
      await expect(report("current")).resolves.toMatchObject({ ok: true });
  },
);

it.each([
  ["2026-11-01T11:00:00+02:00", "2026-11-01T10:00:00Z"],
  ["invalid", "2026-11-01T10:00:00Z"],
  ["2026-11-01T10:00:00Z", "invalid"],
])(
  "hides stale or invalid evidence (%s, %s) across all readers",
  async (timestamp, started) => {
    snapshot(timestamp, started);
    const caller = register("reader", "author");
    const poll = (method: string) =>
      dispatchAgentMethod(method, { agent: "worker" }, caller);
    expect(
      (await readTeamState(root)).agents.worker.lastVerdict,
    ).toBeUndefined();
    await expect(poll("agent.list")).resolves.toMatchObject({
      agents: expect.arrayContaining([
        expect.objectContaining({ name: "worker", lastVerdict: null }),
      ]),
    });
    await expect(poll("agent.status")).resolves.toMatchObject({
      lastVerdict: null,
    });
    await expect(poll("agent.wait")).resolves.toMatchObject({ matched: false });
    await expect(poll("agent.result")).rejects.toMatchObject({
      code: "not_found",
    });
    expect(sendHarnessSessionMessage).not.toHaveBeenCalled();
  },
);
