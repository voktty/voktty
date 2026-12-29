import { clearRemoteSessionAliases, recordRemoteSessionReplacement } from "@/modules/remote/sessionAliases";
import type { WorkspaceEnv } from "@/modules/workspace";
import { describe, expect, it, vi } from "vitest";
import {
  prepareExplorerNavigation,
  explorerNavigationScopeKey,
  planRemoteExplorerSessionRelease,
  prepareRemoteExplorerEnv,
} from "./remoteExplorerEnv";

const remote: Extract<WorkspaceEnv, { kind: "ssh" }> = {
  kind: "ssh",
  connection: {
    id: "host-1",
    name: "Server",
    host: "server.test",
    user: "root",
  },
  root: "/root",
  sessionId: 7,
};

describe("explorer SSH navigation", () => {
  const session = {
    session_id: 9,
    architecture: "x86_64",
    workspace_root: "/",
    helper_version: "1.0.0",
    capabilities: [],
  };

  it("shares a pending root expansion and releases it once after tab close", async () => {
    const pending = new Map();
    const open = vi.fn(async () => session);
    const publish = vi.fn(() => true);
    const release = vi.fn();
    const navigate = (cwd: string) =>
      prepareExplorerNavigation(pending, 1, 2, remote, cwd, open, publish, release);
    const first = navigate("/opt");
    const second = navigate("/srv");
    pending.delete(1);
    expect(await Promise.all([first, second])).toEqual([false, false]);
    expect(open).toHaveBeenCalledTimes(1);
    expect(publish).not.toHaveBeenCalled();
    expect(release).toHaveBeenCalledExactlyOnceWith({
      ...remote, root: "/", sessionId: 9,
    });
  });

  it("publishes only the latest pane and permits retry after failure", async () => {
    const pending = new Map();
    const open = vi.fn(async () => session)
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce({ ...session, session_id: 8 });
    const publish = vi.fn(() => true);
    const release = vi.fn();
    const navigate = (leaf: number) =>
      prepareExplorerNavigation(pending, 1, leaf, remote, "/srv", open, publish, release);
    await expect(navigate(2)).rejects.toThrow("offline");
    expect(await Promise.all([navigate(2), navigate(3)])).toEqual([false, true]);
    expect(publish).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ sessionId: 9 }));
    expect(release).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ sessionId: 8 }));
    expect(pending.size).toBe(0);
  });

  it("releases a replaced session only after its last owner leaves", () => {
    const current = new Map([[1, { ...remote, sessionId: 9 }]]);
    expect(planRemoteExplorerSessionRelease(current, [], [], [], remote)).toEqual([7]);
    expect(planRemoteExplorerSessionRelease(current, [], [], [{ env: remote }], remote)).toEqual([]);
    recordRemoteSessionReplacement(7, 9);
    try {
      expect(planRemoteExplorerSessionRelease(current, [], [], [], remote)).toEqual([]);
    } finally {
      clearRemoteSessionAliases();
    }
  });
});

describe("prepareRemoteExplorerEnv", () => {
  it("opens an explorer session when remote workspace is not yet connected", async () => {
    const disconnectedRemote = { ...remote, sessionId: undefined };
    const open = vi.fn(async () => ({
      session_id: 9,
      architecture: "x86_64",
      workspace_root: "/opt/data",
      helper_version: "1.0.0",
      capabilities: [],
    }));

    await expect(
      prepareRemoteExplorerEnv(disconnectedRemote, "/opt/data", open),
    ).resolves.toEqual({
      workspaceEnv: { ...remote, root: "/opt/data", sessionId: 9 },
      opened: true,
    });
    expect(open).toHaveBeenCalledWith(remote.connection, "/opt/data");
  });

  it("reuses the active remote session for a directory still under its root", async () => {
    const open = vi.fn();
    await expect(
      prepareRemoteExplorerEnv(remote, "/root/project", open),
    ).resolves.toEqual({ workspaceEnv: remote, opened: false });
    await expect(
      prepareRemoteExplorerEnv(remote, "/root", open),
    ).resolves.toEqual({ workspaceEnv: remote, opened: false });
    expect(open).not.toHaveBeenCalled();
  });

  it("widens to a root-level session when the cwd leaves the current root", async () => {
    const open = vi.fn(async () => ({
      session_id: 9,
      architecture: "x86_64",
      workspace_root: "/",
      helper_version: "1.0.0",
      capabilities: [],
    }));

    await expect(
      prepareRemoteExplorerEnv(remote, "/opt/data", open),
    ).resolves.toEqual({
      workspaceEnv: { ...remote, root: "/", sessionId: 9 },
      opened: true,
    });
    // Widens to "/", not to the new cwd itself, so a later cd elsewhere on
    // the same host never needs yet another auxiliary session.
    expect(open).toHaveBeenCalledWith(remote.connection, "/");
  });

  it("does not create a remote session for local workspaces", async () => {
    const local = { kind: "local" } as const;
    const open = vi.fn();
    await expect(
      prepareRemoteExplorerEnv(local, "C:/project", open),
    ).resolves.toEqual({ workspaceEnv: local, opened: false });
    expect(open).not.toHaveBeenCalled();
  });

  it("keeps a remote explorer session while another tab still references it", () => {
    const environments = new Map<number, WorkspaceEnv>([
      [1, remote],
      [2, remote],
    ]);
    expect(planRemoteExplorerSessionRelease(environments, [1])).toEqual([]);
  });

  it("closes a shared remote explorer session once after its last references close", () => {
    const environments = new Map<number, WorkspaceEnv>([
      [1, remote],
      [2, remote],
      [3, { ...remote, sessionId: 9 }],
    ]);
    expect(planRemoteExplorerSessionRelease(environments, [1, 2, 3])).toEqual([
      7, 9,
    ]);
  });

  it("keeps a remote explorer session when an active terminal tab in another space uses it", () => {
    const environments = new Map<number, WorkspaceEnv>([[1, remote]]);
    const activeTabs = [
      {
        id: 2,
        spaceId: "space-2",
        kind: "terminal" as const,
        tabKey: "tab-2" as any,
        title: "SSH",
        paneTree: { kind: "leaf" as const, leafId: 2, cwd: "/root" },
        workspaceEnv: remote,
      },
    ];
    expect(
      planRemoteExplorerSessionRelease(environments, [1], activeTabs as any),
    ).toEqual([]);
  });

  it("keeps a remote explorer session when a space configuration still uses it", () => {
    const environments = new Map<number, WorkspaceEnv>([[1, remote]]);
    const spaces = [{ id: "space-remote", env: remote }];
    expect(
      planRemoteExplorerSessionRelease(environments, [1], [], spaces as any),
    ).toEqual([]);
  });
});

describe("explorerNavigationScopeKey", () => {
  it("keeps manual navigation stable when an SSH explorer broadens its root", () => {
    expect(explorerNavigationScopeKey(remote)).toBe(
      explorerNavigationScopeKey({ ...remote, root: "/", sessionId: 9 }),
    );
  });

  it("still separates different SSH connections", () => {
    expect(explorerNavigationScopeKey(remote)).not.toBe(
      explorerNavigationScopeKey({
        ...remote,
        connection: { ...remote.connection, id: "host-2" },
      }),
    );
  });
});
