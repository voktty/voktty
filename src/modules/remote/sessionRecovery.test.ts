import { beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceEnv } from "@/modules/workspace";

const mocks = vi.hoisted(() => ({
  open: vi.fn(),
  close: vi.fn(),
  request: vi.fn(),
}));

vi.mock("./client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./client")>()),
  openRemoteWorkspace: mocks.open,
  closeRemoteWorkspace: mocks.close,
  requestRemoteResult: mocks.request,
}));

import {
  clearRemoteSessionAliases,
  liveRemoteSessionId,
  recordRemoteSessionReplacement,
} from "./sessionAliases";
import {
  closeRemoteSessionById,
  onRemoteSessionRecovered,
  openHeldRemoteSession,
  recoverLostRemoteSession,
  remoteSessions,
} from "./sessionManager";
import {
  remoteDelete,
  remoteReadDir,
  remoteWriteFile,
  withLostSessionRecovery,
} from "./filesystem";

const connection = { host: "example.test", port: 22 };
const info = (id: number) => ({
  session_id: id,
  architecture: "x86_64",
  workspace_root: "/srv/app",
  helper_version: "1",
  capabilities: [],
});
const env = (sessionId: number): Extract<WorkspaceEnv, { kind: "ssh" }> => ({
  kind: "ssh",
  connection: { id: "p1", name: "Server", host: "example.test" },
  root: "/srv/app",
  sessionId,
});
const lost = () => new Error("remote session 5 not found");

beforeEach(async () => {
  await remoteSessions.closeAll();
  clearRemoteSessionAliases();
  mocks.open.mockReset();
  mocks.close.mockReset().mockResolvedValue(undefined);
  mocks.request.mockReset();
});

it("resolves a chain of replaced sessions and never loops", () => {
  recordRemoteSessionReplacement(1, 2);
  recordRemoteSessionReplacement(2, 3);
  expect(liveRemoteSessionId(1)).toBe(3);
  recordRemoteSessionReplacement(3, 1);
  expect(liveRemoteSessionId(3)).toBe(3);
  expect(liveRemoteSessionId(9)).toBe(9);
});

it("reopens a lost session once for concurrent callers and moves its holds", async () => {
  mocks.open.mockResolvedValueOnce(info(5)).mockResolvedValueOnce(info(6));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  const recovered = vi.fn();
  const stop = onRemoteSessionRecovered(recovered);

  const [first, second] = await Promise.all([
    recoverLostRemoteSession(5, "p1", connection, "/srv/app"),
    recoverLostRemoteSession(5, "p1", connection, "/srv/app"),
  ]);
  stop();

  expect(first.session_id).toBe(6);
  expect(second.session_id).toBe(6);
  expect(mocks.open).toHaveBeenCalledTimes(2);
  expect(liveRemoteSessionId(5)).toBe(6);
  expect(recovered).toHaveBeenCalledWith(5, 6);

  // The holder that kept the old id releases the replacement.
  await closeRemoteSessionById("workspace", 5);
  expect(mocks.close).toHaveBeenCalledWith(6);
  expect(remoteSessions.snapshot()).toEqual([]);
});

it("does not retry a failed recovery until the cooldown passes", async () => {
  mocks.open
    .mockResolvedValueOnce(info(7))
    .mockRejectedValueOnce(new Error("host unreachable"));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");

  await expect(
    recoverLostRemoteSession(7, "p1", connection, "/srv/app"),
  ).rejects.toThrow("host unreachable");
  await expect(
    recoverLostRemoteSession(7, "p1", connection, "/srv/app"),
  ).rejects.toThrow("host unreachable");
  expect(mocks.open).toHaveBeenCalledTimes(2);
});

it("retries a read on the recovered session", async () => {
  mocks.open.mockResolvedValueOnce(info(5)).mockResolvedValueOnce(info(6));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  mocks.request
    .mockRejectedValueOnce(lost())
    .mockResolvedValueOnce({ entries: [] });

  await expect(remoteReadDir(env(5), "/srv/app")).resolves.toEqual([]);
  expect(mocks.request).toHaveBeenCalledTimes(2);
  expect(liveRemoteSessionId(5)).toBe(6);
});

it("recovers but does not repeat a delete that may already have run", async () => {
  mocks.open.mockResolvedValueOnce(info(5)).mockResolvedValueOnce(info(6));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  mocks.request.mockRejectedValueOnce(lost());

  await expect(remoteDelete(env(5), "/srv/app/a.txt")).rejects.toThrow(
    "not found",
  );
  expect(mocks.request).toHaveBeenCalledTimes(1);
  expect(liveRemoteSessionId(5)).toBe(6);
});

it("does not disconnect a replacement when a slower directory read fails", async () => {
  mocks.open.mockResolvedValueOnce(info(40)).mockResolvedValueOnce(info(41));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  let reject!: (reason: Error) => void;
  const slow = vi.fn()
    .mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }))
    .mockResolvedValueOnce("ok");
  const pending = withLostSessionRecovery(env(40), true, slow);
  await recoverLostRemoteSession(40, "p1", connection, "/srv/app");
  reject(lost());
  await expect(pending).resolves.toBe("ok");
  expect(mocks.open).toHaveBeenCalledTimes(2);
  expect(mocks.close).not.toHaveBeenCalledWith(41);
  await closeRemoteSessionById("workspace", 40);
});

it("recovers a second loss through an environment with the first ID", async () => {
  mocks.open.mockResolvedValueOnce(info(50)).mockResolvedValueOnce(info(51))
    .mockResolvedValueOnce(info(52));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  await recoverLostRemoteSession(50, "p1", connection, "/srv/app");
  const read = vi.fn().mockRejectedValueOnce(lost()).mockResolvedValueOnce("ok");
  await expect(withLostSessionRecovery(env(50), true, read)).resolves.toBe("ok");
  expect(liveRemoteSessionId(50)).toBe(52);
  await closeRemoteSessionById("workspace", 50);
});

it("keeps the original holders after an unsuccessful attempt and cooldown", async () => {
  const clock = vi.spyOn(Date, "now").mockReturnValue(1000);
  try {
    mocks.open.mockResolvedValueOnce(info(60)).mockRejectedValueOnce(lost())
      .mockResolvedValueOnce(info(61));
    await openHeldRemoteSession("harness", "p1", connection, ".");
    await openHeldRemoteSession("workspace", "p1", connection, ".");
    await expect(recoverLostRemoteSession(60, "p1", connection, "/srv/app")).rejects.toThrow();
    clock.mockReturnValue(12000);
    await recoverLostRemoteSession(60, "p1", connection, "/srv/app");
    expect(mocks.open).toHaveBeenLastCalledWith(connection, ".");
    await closeRemoteSessionById("workspace", 60);
    expect(mocks.close).not.toHaveBeenCalledWith(61);
    await closeRemoteSessionById("harness", 60);
    expect(mocks.close).toHaveBeenCalledWith(61);
  } finally {
    clock.mockRestore();
  }
});

it("keeps conflicting profiles, directories and hosts out of an in-flight recovery", async () => {
  mocks.open.mockResolvedValueOnce(info(90)).mockResolvedValueOnce(info(91));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  await expect(recoverLostRemoteSession(90, "p1", { host: "other.test" }, "/srv/app")).rejects.toThrow();
  await expect(recoverLostRemoteSession(90, "p1", connection, "/srv/other")).rejects.toThrow();
  expect(mocks.close).not.toHaveBeenCalled();
  const recovery = recoverLostRemoteSession(90, "p1", connection, "/srv/app");
  await Promise.all([
    expect(recoverLostRemoteSession(90, "p2", connection, "/srv/app")).rejects.toThrow(),
    expect(recoverLostRemoteSession(90, "p1", connection, "/srv/other")).rejects.toThrow(),
    expect(recoverLostRemoteSession(90, "p1", { host: "other.test" }, "/srv/app")).rejects.toThrow(),
  ]);
  await recovery;
  await closeRemoteSessionById("workspace", 90);
});

it("honors a Harness close while its replacement is opening", async () => {
  mocks.open.mockResolvedValueOnce(info(70)).mockResolvedValueOnce(info(71));
  await openHeldRemoteSession("harness", "p1", connection, "/srv/app");
  const recovery = recoverLostRemoteSession(70, "p1", connection, "/srv/app");
  await Promise.all([recovery, closeRemoteSessionById("harness", 70)]);
  expect(remoteSessions.snapshot()).toEqual([]);
  expect(mocks.close).toHaveBeenCalledWith(71);
});

it("does not replay a save when its acknowledgement is lost", async () => {
  mocks.open.mockResolvedValueOnce(info(80)).mockResolvedValueOnce(info(81));
  await openHeldRemoteSession("workspace", "p1", connection, "/srv/app");
  mocks.request.mockRejectedValueOnce(lost());
  await expect(remoteWriteFile(env(80), "/srv/app/file", "test")).rejects.toThrow("not found");
  expect(mocks.request).toHaveBeenCalledOnce();
  expect(liveRemoteSessionId(80)).toBe(81);
  await closeRemoteSessionById("workspace", 80);
});

it("keeps the original ID usable after repeated reconnects", () => {
  for (let id = 100; id < 140; id++) recordRemoteSessionReplacement(id, id + 1);
  expect(liveRemoteSessionId(100)).toBe(140);
});

it("leaves other failures alone", async () => {
  const run = vi.fn().mockRejectedValue(new Error("permission denied"));
  await expect(withLostSessionRecovery(env(5), true, run)).rejects.toThrow(
    "permission denied",
  );
  expect(run).toHaveBeenCalledTimes(1);
  expect(mocks.open).not.toHaveBeenCalled();
});


it("preserves the original scope after a native loss precedes recovery", async () => {
  mocks.open.mockResolvedValueOnce(info(120)).mockResolvedValueOnce(info(121));
  await openHeldRemoteSession("workspace", "p1", connection, ".");
  remoteSessions.channelLost(120);
  await expect(recoverLostRemoteSession(120, "p1", connection, "/other")).rejects.toThrow();
  const result = await recoverLostRemoteSession(120, "p1", connection, "/srv/app");
  expect(result.session_id).toBe(121);
  expect(mocks.open).toHaveBeenLastCalledWith(connection, ".");
  remoteSessions.channelLost(120);
  expect(remoteSessions.snapshot()[0].sessionId).toBe(121);
  await closeRemoteSessionById("workspace", 120);
});
