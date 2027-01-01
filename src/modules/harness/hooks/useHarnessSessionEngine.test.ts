// @vitest-environment happy-dom
import { act, createElement, StrictMode, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useHarnessSessionEngine } from "@/modules/harness/hooks/useHarnessSessionEngine";
import type { Session } from "@/modules/harness/lib/session";
import type { HarnessEvent } from "@/modules/harness/lib/harness";
import { createHarnessProjectReservations } from "@/modules/harness/lib/harnessProjectReservations";
import { createPersistenceAdmission } from "@/modules/harness/lib/persistenceAdmission";
import { clearLiveAgentRegistry, registerLiveAgent } from "@/modules/teams/lib/agentRegistry";
import { observeRuntime } from "@/modules/teams/lib/runtimeObservation";
import { teamSessionSnapshot } from "@/modules/teams/lib/teamSessionObservation";
import { dispatchAgentMethod } from "@/modules/teams/lib/agentControlBridge";
import * as teamFs from "@/modules/teams/lib/teamFs";
import {
  getHarnessSessionResult,
  getHarnessSessionSnapshot,
  interruptHarnessSession,
  listHarnessSessionSnapshots,
  sendHarnessSessionMessage,
} from "@/modules/harness/lib/harnessControlBridge";

const mocks = vi.hoisted(() => ({
  send: vi.fn(),
  cancel: vi.fn(),
  checkpoint: vi.fn(),
  prepareAttachments: vi.fn(),
  steer: vi.fn(),
  compact: vi.fn(),
  canCompact: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@/modules/harness/lib/harness", async () => {
  const actual = await import("@/modules/harness/lib/harness/apply");
  return {
    ...actual,
    isLiveHarness: () => true,
    canSteerHarness: () => true,
    sendHarnessTurn: mocks.send,
    cancelHarnessTurn: mocks.cancel,
    generateHarnessTitle: vi.fn().mockResolvedValue(undefined),
    forgetHarnessSession: vi.fn().mockResolvedValue(undefined),
    canRewindHarnessLastTurn: () => false,
    canCompactHarnessContext: mocks.canCompact,
    compactHarnessContext: mocks.compact,
    steerHarnessTurn: mocks.steer,
    respondHarnessApproval: vi.fn(),
    respondHarnessQuestion: vi.fn(),
    keepHarnessQuestionOpen: vi.fn(),
  };
});
vi.mock("@/modules/harness/lib/checkpoint", () => ({
  beginSessionTurn: mocks.checkpoint,
  syncSessionCheckpoint: mocks.checkpoint,
  notifyReviewChanged: vi.fn(),
  prepareSessionCheckpoint: mocks.checkpoint,
  captureSessionCheckpoint: mocks.checkpoint,
}));
vi.mock("@/modules/harness/lib/attachments", () => ({
  displayAttachments: (files: unknown) => files,
  prepareAttachments: mocks.prepareAttachments,
}));
vi.mock("@/modules/harness/lib/promptPreparation", () => ({
  preparePrompt: async (text: string) => text,
}));
vi.mock("@/modules/harness/lib/providerAccounts", () => ({
  supportsProviderAccounts: () => false,
}));
vi.mock("@/modules/harness/lib/dockBadge", () => ({ syncDockBadge: vi.fn() }));
vi.mock("@/modules/harness/lib/sounds", () => ({ playCue: vi.fn() }));
vi.mock("@/modules/harness/lib/fileWatch", () => ({
  nudgeWatchedFiles: vi.fn(),
}));
vi.mock("@/modules/harness/lib/fileIndex", () => ({
  invalidateProjectFiles: vi.fn(),
}));
vi.mock("@/modules/harness/lib/fileTree", () => ({
  notifyDirsChanged: vi.fn(),
}));
vi.mock("@/modules/harness/lib/fs", () => ({ notifyGitChanged: vi.fn() }));

function chat(id: string, patch: Partial<Session> = {}): Session {
  return {
    id,
    harness: "claude",
    model: "test",
    modelSettings: {},
    runtimeMode: "supervised",
    cwd: "/repo",
    title: "named",
    blocks: [{ id: `${id}-user`, role: "user", text: "previous" }],
    ...patch,
  };
}
let roots: Root[] = [];
let containers: HTMLElement[] = [];
function mount(
  sessions: Session[],
  projects = createHarnessProjectReservations(),
) {
  let engine!: ReturnType<typeof useHarnessSessionEngine>;
  const container = document.createElement("div");
  containers.push(container);
  const root = createRoot(container);
  roots.push(root);
  function Harness() {
    const reservationRevision = useSyncExternalStore(
      projects.subscribe,
      projects.getSnapshot,
    );
    engine = useHarnessSessionEngine({
      initialSessions: () => sessions,
      isForeground: () => true,
      isRemoving: () => false,
      isSwitching: () => false,
      isProjectReserved: projects.has,
      reservationRevision,
    });
    return null;
  }
  act(() =>
    root.render(createElement(StrictMode, null, createElement(Harness))),
  );
  return () => engine;
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers({
    toFake: [
      "setTimeout",
      "clearTimeout",
      "requestAnimationFrame",
      "cancelAnimationFrame",
    ],
  });
  mocks.send.mockReset().mockResolvedValue(undefined);
  mocks.cancel.mockReset().mockResolvedValue(undefined);
  mocks.checkpoint.mockReset().mockResolvedValue(undefined);
  mocks.prepareAttachments
    .mockReset()
    .mockImplementation(async (files) => files);
  mocks.steer.mockReset().mockResolvedValue(undefined);
  mocks.compact.mockReset().mockResolvedValue(undefined);
  mocks.canCompact.mockReset().mockReturnValue(false);
});
afterEach(() => {
  clearLiveAgentRegistry();
  act(() => {
    for (const root of roots) root.unmount();
  });
  roots = [];
  for (const container of containers) container.remove();
  containers = [];
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("instance-local Harness session execution", () => {
  function register(id: string, isOrchestrator = false) {
    const agent = {
      sessionId: id, agentName: id, projectPath: "/repo", role: "dev",
      isOrchestrator, permissions: { canManageAgents: isOrchestrator },
      launchedAt: new Date().toISOString(), agentToken: crypto.randomUUID(),
    };
    registerLiveAgent(agent);
    return agent;
  }

  it("limits team observation to the registered project, name and context lifetime", () => {
    const engine = mount([chat("worker", { busy: true })]);
    register("worker");
    const read = () => teamSessionSnapshot("/repo", "worker", "worker");
    expect(read()).toMatchObject({ state: "working", model: "test" });
    expect(teamSessionSnapshot("/other", "worker", "worker")).toBeNull();
    expect(teamSessionSnapshot("/repo", "other", "worker")).toBeNull();
    act(() => engine().updateSession("worker", (s) => ({ ...s, worktreeCwd: "/other" })));
    expect(read()).toBeNull();
    register("worker");
    expect(read()).toBeNull();
    clearLiveAgentRegistry();
    expect(read()).toBeNull();
  });

  it("withdraws team observation on engine unmount", () => {
    register("worker");
    mount([chat("worker")]);
    const read = () => teamSessionSnapshot("/repo", "worker", "worker");
    expect(read()?.state).toBe("done");
    act(() => roots.pop()?.unmount());
    expect(read()).toBeNull();
  });

  it("observes live team approvals without exposing a general Harness handle", async () => {
    const reader = register("reader");
    register("worker");
    const pending = chat("worker", {
      blocks: [{ id: "request", role: "approval", text: "private details", approval: { requestId: 7 } }],
    });
    const engine = mount([pending]);
    const state = vi.spyOn(teamFs, "readTeamState").mockResolvedValue({
      $schema: "urn:voktty:team-state:1", version: 1, updatedAt: "",
      agents: { worker: { sessionId: "worker", status: "idle" } },
    });
    const poll = () => dispatchAgentMethod("agent.wait", {
      project: "/repo", agent: "worker", until: "waiting_approval", memoryObservation: true,
    }, { session_id: reader.sessionId, agent_token: reader.agentToken });
    try {
      const first = await poll();
      expect(first).toMatchObject({ matched: true, approvalRevision: expect.any(String) });
      expect(await poll()).toEqual(first);
      expect(JSON.stringify(first)).not.toContain("private details");
      expect(getHarnessSessionSnapshot("worker")).toBeNull();
      expect(getHarnessSessionResult("worker")).toBeNull();
      expect(listHarnessSessionSnapshots()).toEqual([]);
      expect(interruptHarnessSession("worker")).toBe(false);
      await expect(sendHarnessSessionMessage("worker", "unexpected")).rejects.toThrow();
      expect(mocks.send).not.toHaveBeenCalled();
      const manager = register("manager", true);
      for (const [method, code] of [["agent.stop", "stop_failed"], ["agent.close", "busy"]]) {
        await expect(dispatchAgentMethod(method, { agent: "worker" }, {
          session_id: manager.sessionId, agent_token: manager.agentToken,
        })).rejects.toMatchObject({ code });
      }
      act(() => engine().updateSession("worker", (s) => ({ ...s, blocks: [] })));
      expect(await poll()).toMatchObject({ matched: false });
      act(() => engine().updateSession("worker", () => pending));
      expect(await poll()).not.toEqual(first);
      act(() => engine().applySessionDeltas([
        { kind: "remove", id: "worker" },
        { kind: "admit", session: pending },
      ], "immediate"));
      expect(await poll()).toMatchObject({ matched: false });
      register("worker");
      expect(await poll()).toMatchObject({ matched: true });
      act(() => engine().applySessionDeltas([
        { kind: "update", id: "worker", update: (s) => ({ ...s, providerAccountId: "other" }) },
        { kind: "update", id: "worker", update: () => pending },
      ], "immediate"));
      expect(await poll()).toMatchObject({ matched: false });
    } finally {
      state.mockRestore();
    }
  });

  it("observes structured compaction only until the operation or turn ends", async () => {
    let sink!: (event: HarnessEvent) => void;
    let finish!: () => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise<void>((done) => { finish = done; });
    });
    const engine = mount([chat("worker")]);
    register("worker");
    const reader = register("reader");
    const read = () => observeRuntime(reader, "worker", "compacting");
    await act(async () => { engine().onSubmit("worker", "first"); });
    act(() => sink({ type: "status", text: "Compacting context" }));
    expect(read()).toBeUndefined();
    const signal = (active: boolean) => sink({ type: "context.compaction", active });
    act(() => signal(true));
    const first = read();
    expect(first).toEqual(expect.any(String));
    act(() => signal(true));
    expect(read()).toBe(first);
    act(() => signal(false));
    expect(read()).toBeUndefined();
    act(() => signal(true));
    expect(read()).not.toBe(first);
    expect(read()).toEqual(expect.any(String));
    await act(async () => { finish(); });
    expect(read()).toBeUndefined();
    act(() => signal(true));
    expect(read()).toBeUndefined();
    await act(async () => { engine().onSubmit("worker", "second"); });
    register("worker");
    act(() => signal(true));
    expect(read()).toBeUndefined();
    await act(async () => { finish(); });
  });

  it("reports paired live resolutions and retires them on stop", async () => {
    let sink!: (event: HarnessEvent) => void;
    let finish!: () => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise<void>((done) => { finish = done; });
    });
    const engine = mount([chat("worker")]);
    register("worker");
    const reader = register("reader");
    const revision = () => observeRuntime(reader, "worker", "wait_resolved");
    await act(async () => { engine().onSubmit("worker", "first"); });
    act(() => sink({ type: "approval.resolved", requestId: 7, decision: "allow" }));
    expect(revision()).toBeUndefined();
    act(() => sink({ type: "approval.requested", requestId: 7, title: "check" }));
    act(() => sink({ type: "question.resolved", requestId: 7, decision: "answered" }));
    expect(revision()).toBeUndefined();
    act(() => sink({ type: "approval.resolved", requestId: 7, decision: "deny" }));
    const first = revision();
    expect(first).toEqual(expect.any(String));
    expect(revision()).toBe(first);
    act(() => sink({ type: "question.asked", requestId: 8, questions: [] }));
    act(() => sink({ type: "question.resolved", requestId: 8, decision: "cancelled" }));
    expect(revision()).toBeUndefined();
    act(() => sink({ type: "question.asked", requestId: 9, questions: [] }));
    act(() => sink({ type: "question.resolved", requestId: 9, decision: "answered" }));
    expect(revision()).toEqual(expect.any(String));
    expect(revision()).not.toBe(first);
    act(() => engine().onStop("worker"));
    expect(revision()).toBeUndefined();
    await act(async () => { finish(); });
  });

  function projectFixture() {
    const projects = createHarnessProjectReservations();
    const owner = createPersistenceAdmission().createOwner();
    const permit = owner.capture();
    if (!permit) throw new Error("Missing project permit");
    return { projects, permit };
  }

  it("rejects reserved project admissions and relocation while allowing unrelated execution", async () => {
    const f = projectFixture();
    const engine = mount(
      [chat("held"), chat("other", { cwd: "/other" })],
      f.projects,
    );
    act(() => {
      f.projects.reserve("/repo", f.permit);
    });
    act(() => {
      expect(() => engine().admitSession(chat("new"), "immediate")).toThrow(
        "reserved",
      );
      expect(() =>
        engine().updateSession(
          "other",
          (session) => ({ ...session, cwd: "/repo" }),
          "immediate",
        ),
      ).toThrow("reserved");
      engine().onSubmit("held", "blocked");
      expect(engine().onCompactContext("held")).toBe(false);
    });
    expect(mocks.send).not.toHaveBeenCalled();
    expect(mocks.compact).not.toHaveBeenCalled();
    expect(engine().readSession("new")).toBeUndefined();
    expect(engine().readSession("other")?.cwd).toBe("/other");
    await act(async () => {
      engine().onSubmit("other", "allowed");
    });
    expect(mocks.send).toHaveBeenCalledOnce();
    expect(mocks.send.mock.calls[0][0].sessionId).toBe("other");
  });

  it("preserves running delivery and stop while its project is reserved", async () => {
    const f = projectFixture();
    let sink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise(() => {});
    });
    const engine = mount([chat("held")], f.projects);
    await act(async () => {
      engine().onSubmit("held", "start");
    });
    act(() => {
      f.projects.reserve("/repo", f.permit);
      sink({ type: "status", text: "still running" });
      engine().flushHarnessEvents();
    });
    expect(
      engine().sessions[0].blocks.some(
        (block) => block.text === "still running",
      ),
    ).toBe(true);
    act(() => engine().onStop("held"));
    expect(mocks.cancel).toHaveBeenCalledOnce();
    expect(engine().sessions[0].busy).toBe(false);
  });

  it("rearms queued work once after reservation release without dropping its head", async () => {
    const f = projectFixture();
    const receipt = f.projects.reserve("/repo", f.permit);
    if (!receipt) throw new Error("Missing project reservation");
    const engine = mount(
      [
        chat("queued", {
          queuedMessages: [{ id: "head", text: "next", attachments: [] }],
        }),
      ],
      f.projects,
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(mocks.send).not.toHaveBeenCalled();
    expect(engine().sessions[0].queuedMessages?.[0].id).toBe("head");
    act(() => receipt.release());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(mocks.send).toHaveBeenCalledOnce();
    expect(engine().sessions[0].queuedMessages).toBeUndefined();
  });

  it("vetoes queued relocation at application without retiring the engine", () => {
    const f = projectFixture();
    const original = chat("one");
    const engine = mount([original], f.projects);
    act(() => {
      engine().updateSession("one", (session) => ({
        ...session,
        title: "queued before reservation",
      }));
      engine().updateSession("one", (session) => ({
        ...session,
        cwd: "/other",
      }));
      f.projects.reserve("/other", f.permit);
    });
    expect(engine().sessions[0].cwd).toBe(original.cwd);
    expect(engine().sessions[0].title).toBe("queued before reservation");
    act(() =>
      engine().updateSession(
        "one",
        (session) => ({ ...session, title: "still usable" }),
        "immediate",
      ),
    );
    expect(engine().sessions[0].title).toBe("still usable");
  });

  it("preserves queued React edits and admission when an immediate event batch is a no-op", async () => {
    let sink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise(() => {});
    });
    const engine = mount([chat("running")]);
    await act(async () => {
      engine().onSubmit("running", "first");
    });
    act(() => {
      engine().updateSession("running", (session) => ({
        ...session,
        title: "scheduled title",
      }));
      engine().admitSession(chat("scheduled admission"));
      sink({ type: "session.started" });
      engine().flushHarnessEvents();
    });
    expect(engine().sessions[0].title).toBe("scheduled title");
    expect(engine().sessions.map((session) => session.id)).toEqual([
      "running",
      "scheduled admission",
    ]);
  });

  it("delivers a reused provider event object independently to concurrent sessions", async () => {
    const sinks = new Map<string, (event: HarnessEvent) => void>();
    mocks.send.mockImplementation((input) => {
      sinks.set(input.sessionId, input.onEvent);
      return new Promise(() => {});
    });
    const engine = mount([chat("a"), chat("b")]);
    await act(async () => {
      engine().onSubmit("a", "first");
      engine().onSubmit("b", "second");
    });
    const shared: HarnessEvent = { type: "message.delta", text: "x" };
    act(() => {
      sinks.get("a")?.(shared);
      sinks.get("b")?.(shared);
      engine().flushHarnessEvents();
    });
    expect(
      engine().sessions.map((session) =>
        session.blocks
          .filter((block) => block.role === "assistant")
          .map((block) => block.text)
          .join(""),
      ),
    ).toEqual(["x", "x"]);
  });

  it("does not retag an old queued event when its object is reused by replacement compaction", async () => {
    let oldSink!: (event: HarnessEvent) => void;
    let compactSink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      oldSink = input.onEvent;
      return new Promise(() => {});
    });
    mocks.canCompact.mockReturnValue(true);
    mocks.compact.mockImplementation((input) => {
      compactSink = input.onEvent;
      return new Promise(() => {});
    });
    const engine = mount([chat("reused")]);
    await act(async () => {
      engine().onSubmit("reused", "first");
    });
    const shared: HarnessEvent = { type: "message.delta", text: "x" };
    act(() => {
      oldSink(shared);
      engine().applySessionDeltas(
        [
          { kind: "remove", id: "reused" },
          { kind: "admit", session: chat("reused") },
        ],
        "immediate",
      );
      expect(engine().onCompactContext("reused")).toBe(true);
      compactSink(shared);
      engine().flushHarnessEvents();
    });
    expect(
      engine()
        .sessions[0].blocks.filter((block) => block.role === "assistant")
        .map((block) => block.text)
        .join(""),
    ).toBe("x");
  });

  it("composes scheduled per-ID updates against React's latest state", () => {
    const unchanged = chat("other");
    const engine = mount([chat("changed"), unchanged]);
    act(() => {
      engine().updateSession("changed", (session) => ({
        ...session,
        title: "first",
      }));
      engine().updateSession("changed", (session) => ({
        ...session,
        cwd: "/second",
      }));
      engine().admitSession(chat("new"));
    });
    expect(engine().sessions[0]).toMatchObject({
      title: "first",
      cwd: "/second",
    });
    expect(engine().sessions[1]).toBe(unchanged);
    expect(engine().sessions[2].id).toBe("new");
  });

  it("does not send a stopped turn after delayed attachment preparation", async () => {
    let prepared!: (value: []) => void;
    mocks.prepareAttachments.mockImplementationOnce(
      () =>
        new Promise<[]>((resolve) => {
          prepared = resolve;
        }),
    );
    const engine = mount([chat("delayed")]);
    await act(async () => {
      engine().onSubmit("delayed", "first");
    });
    act(() => engine().onStop("delayed"));
    await act(async () => {
      prepared([]);
    });
    expect(mocks.send).not.toHaveBeenCalled();
    expect(engine().sessions[0].busy).toBe(false);
  });

  it("queues a busy follow-up without replacing the running turn generation", async () => {
    let sink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise(() => {});
    });
    const engine = mount([chat("busy")]);
    await act(async () => {
      engine().onSubmit("busy", "first");
    });
    act(() =>
      engine().onSubmit("busy", "follow-up", [], { followUpBehavior: "queue" }),
    );
    act(() => {
      sink({ type: "status", text: "still running" });
      engine().flushHarnessEvents();
    });
    expect(mocks.send).toHaveBeenCalledTimes(1);
    expect(engine().sessions[0].queuedMessages?.[0].text).toBe("follow-up");
    expect(
      engine().sessions[0].blocks.some(
        (block) => block.text === "still running",
      ),
    ).toBe(true);
    expect(engine().sessions[0].busy).toBe(true);
  });

  it("steers a busy follow-up without stopping its original event sink", async () => {
    let sink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise(() => {});
    });
    const engine = mount([chat("steer")]);
    await act(async () => {
      engine().onSubmit("steer", "first");
    });
    await act(async () => {
      engine().onSubmit("steer", "follow-up", [], {
        followUpBehavior: "steer",
      });
    });
    act(() => {
      sink({ type: "status", text: "running after steer" });
      engine().flushHarnessEvents();
    });
    expect(mocks.send).toHaveBeenCalledTimes(1);
    expect(mocks.steer).toHaveBeenCalledTimes(1);
    expect(
      engine().sessions[0].blocks.some(
        (block) => block.text === "running after steer",
      ),
    ).toBe(true);
  });

  it("does not steer a replaced active turn after delayed preparation", async () => {
    let prepared!: (value: []) => void;
    mocks.prepareAttachments.mockImplementationOnce(
      () =>
        new Promise<[]>((resolve) => {
          prepared = resolve;
        }),
    );
    const engine = mount([chat("stale-steer", { busy: true })]);
    await act(async () => {
      engine().onSubmit("stale-steer", "follow-up", [], {
        followUpBehavior: "steer",
      });
    });
    act(() =>
      engine().applySessionDeltas(
        [
          { kind: "remove", id: "stale-steer" },
          { kind: "admit", session: chat("stale-steer") },
        ],
        "immediate",
      ),
    );
    await act(async () => {
      prepared([]);
    });
    expect(mocks.steer).not.toHaveBeenCalled();
  });

  it("buffers edited-resend events until provider acceptance", async () => {
    let sink!: (event: HarnessEvent) => void;
    let accept!: () => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      accept = input.onAccepted;
      return new Promise(() => {});
    });
    const engine = mount([chat("edited", { harness: "pi" })]);
    await act(async () => {
      engine().onSubmit("edited", "replacement", [], { resendEdited: true });
    });
    act(() => {
      sink({ type: "status", text: "pending acceptance" });
      engine().flushHarnessEvents();
    });
    expect(engine().sessions[0].blocks[0].text).toBe("previous");
    expect(
      engine().sessions[0].blocks.some(
        (block) => block.text === "pending acceptance",
      ),
    ).toBe(false);
    act(() => {
      accept();
      engine().flushHarnessEvents();
    });
    expect(engine().sessions[0].blocks[0].text).toBe("replacement");
    expect(
      engine().sessions[0].blocks.some(
        (block) => block.text === "pending acceptance",
      ),
    ).toBe(true);
  });

  it("rejects edited-resend acceptance after the session is replaced", async () => {
    let accept!: () => void;
    mocks.send.mockImplementation((input) => {
      accept = input.onAccepted;
      return new Promise(() => {});
    });
    const engine = mount([chat("edited", { harness: "pi" })]);
    await act(async () => {
      engine().onSubmit("edited", "replacement", [], { resendEdited: true });
    });
    const replacement = chat("edited", {
      harness: "pi",
      title: "new incarnation",
    });
    act(() =>
      engine().applySessionDeltas(
        [
          { kind: "remove", id: "edited" },
          { kind: "admit", session: replacement },
        ],
        "immediate",
      ),
    );
    act(() => accept());
    expect(engine().sessions[0]).toBe(replacement);
  });

  it("keeps paused queue dormant until explicit resume and claims its head once", async () => {
    const engine = mount([
      chat("paused", {
        queueStatus: "paused",
        queuedMessages: [{ id: "head", text: "next", attachments: [] }],
      }),
    ]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(mocks.send).not.toHaveBeenCalled();
    act(() => engine().onResumeQueue("paused"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(mocks.send).toHaveBeenCalledTimes(1);
    expect(engine().sessions[0].queuedMessages).toBeUndefined();
  });

  it("compacts through the engine and rejects stale completion after stop", async () => {
    let finish!: () => void;
    let sink!: (event: HarnessEvent) => void;
    mocks.canCompact.mockReturnValue(true);
    mocks.compact.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise<void>((resolve) => {
        finish = resolve;
      });
    });
    const engine = mount([chat("compact")]);
    register("compact");
    const reader = register("reader");
    act(() => expect(engine().onCompactContext("compact")).toBe(true));
    expect(observeRuntime(reader, "compact", "compacting")).toEqual(expect.any(String));
    expect(engine().sessions[0].busy).toBe(true);
    act(() => engine().onStop("compact"));
    expect(observeRuntime(reader, "compact", "compacting")).toBeUndefined();
    act(() =>
      engine().updateSession("compact", (session) => ({
        ...session,
        busy: true,
      })),
    );
    await act(async () => {
      sink({ type: "session.error", message: "old compaction" });
      finish();
    });
    expect(engine().sessions[0].busy).toBe(true);
    expect(
      engine().sessions[0].blocks.some((block) =>
        block.text.includes("old compaction"),
      ),
    ).toBe(false);
  });

  it("retired engine callbacks do not enqueue events or finalize checkpoints", async () => {
    let finish!: () => void;
    let sink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise<void>((resolve) => {
        finish = resolve;
      });
    });
    const engine = mount([chat("retired")]);
    await act(async () => {
      engine().onSubmit("retired", "first");
    });
    const checkpointsBefore = mocks.checkpoint.mock.calls.length;
    act(() => roots[0].unmount());
    await act(async () => {
      sink({ type: "session.error", message: "retired" });
      finish();
    });
    expect(mocks.checkpoint).toHaveBeenCalledTimes(checkpointsBefore);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("owns state independently and preserves scheduled updates until React commits", () => {
    const a = chat("same");
    const first = mount([a]);
    const second = mount([chat("same")]);
    act(() => {
      first().updateSession("same", (current) => ({
        ...current,
        title: "changed",
      }));
      expect(first().sessionsRef.current[0]).toBe(a);
    });
    expect(first().sessions[0].title).toBe("changed");
    expect(second().sessions[0].title).toBe("named");
    expect("setSessions" in first()).toBe(false);
  });

  it("claims and executes one queued head once after its editing hold clears", async () => {
    const engine = mount([
      chat("queue", {
        editingQueuedMessageId: "head",
        queuedMessages: [{ id: "head", text: "next", attachments: [] }],
      }),
    ]);
    await act(async () => {
      await vi.runOnlyPendingTimersAsync();
    });
    expect(mocks.send).not.toHaveBeenCalled();
    act(() => engine().onQueuedMessageEditingChange("queue"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(mocks.send).toHaveBeenCalledTimes(1);
    expect(engine().sessions[0].queuedMessages).toBeUndefined();
    expect(engine().sessions[0].busy).toBe(false);
  });

  it("rejects stale provider events and finalization after stop and another turn", async () => {
    const turns: Array<{
      onEvent: (event: HarnessEvent) => void;
      finish: () => void;
    }> = [];
    mocks.send.mockImplementation(
      (input) =>
        new Promise<void>((finish) =>
          turns.push({ onEvent: input.onEvent, finish }),
        ),
    );
    const engine = mount([chat("turn")]);
    await act(async () => {
      engine().onSubmit("turn", "first");
    });
    act(() => engine().onStop("turn"));
    await act(async () => {
      engine().onSubmit("turn", "second");
    });
    await act(async () => {
      turns[0].onEvent({ type: "session.error", message: "obsolete" });
      turns[0].finish();
      engine().flushHarnessEvents();
    });
    expect(engine().sessions[0].busy).toBe(true);
    expect(
      engine().sessions[0].blocks.some((block) =>
        block.text.includes("obsolete"),
      ),
    ).toBe(false);
    await act(async () => {
      turns[1].finish();
    });
    expect(engine().sessions[0].busy).toBe(false);
  });

  it("invalidates an atomic same-ID replacement before old queued events or finalization", async () => {
    let sink!: (event: HarnessEvent) => void;
    let finish!: () => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise<void>((resolve) => {
        finish = resolve;
      });
    });
    const engine = mount([chat("atomic")]);
    await act(async () => {
      engine().onSubmit("atomic", "first");
    });
    act(() => {
      sink({ type: "status", text: "old queued" });
      engine().applySessionDeltas(
        [
          { kind: "remove", id: "atomic" },
          { kind: "admit", session: chat("atomic", { busy: true }) },
        ],
        "immediate",
      );
      engine().flushHarnessEvents();
    });
    await act(async () => {
      sink({ type: "session.error", message: "old sink" });
      finish();
    });
    expect(engine().sessions[0].busy).toBe(true);
    expect(
      engine().sessions[0].blocks.some(
        (block) =>
          block.text === "old queued" || block.text.includes("old sink"),
      ),
    ).toBe(false);
  });

  it("does not apply already queued old events to a same-ID replacement", async () => {
    let sink!: (event: HarnessEvent) => void;
    mocks.send.mockImplementation((input) => {
      sink = input.onEvent;
      return new Promise(() => {});
    });
    const engine = mount([chat("replace")]);
    await act(async () => {
      engine().onSubmit("replace", "first");
    });
    act(() => {
      sink({ type: "status", text: "old queued" });
      engine().removeSession("replace", "immediate");
      engine().admitSession(chat("replace"), "immediate");
      engine().flushHarnessEvents();
    });
    expect(
      engine().sessions[0].blocks.some((block) => block.text === "old queued"),
    ).toBe(false);
  });
});
