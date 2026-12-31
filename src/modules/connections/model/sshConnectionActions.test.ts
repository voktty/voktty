import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { subscribeHarnessProjectOpenings } from "@/modules/surfaces/lib/harnessProjectRequest";

const mocks = vi.hoisted(() => ({
  connect: vi.fn(),
  disconnectProfiles: vi.fn(),
  closeProfile: vi.fn(),
  env: { kind: "local" } as
    | { kind: "local" }
    | { kind: "ssh"; connection: { id: string } },
}));

vi.mock("@/modules/harness/lib/harnessEnvStore", () => ({
  useHarnessProjectEnvStore: {
    getState: () => ({
      connect: mocks.connect,
      disconnectProfiles: mocks.disconnectProfiles,
    }),
  },
}));
vi.mock("@/modules/remote/sessionManager", () => ({
  remoteSessions: { closeProfile: mocks.closeProfile },
}));

import type { SshConnection } from "@/modules/ssh/types";
import {
  closeSshProfileSessions,
  harnessProjectPath,
  isProfileConnected,
  openSshProfileInHarness,
  otherSurface,
  profileLinks,
  relatedProfileIds,
  sameSshTarget,
  sshRowActions,
  surfaceOf,
} from "./sshConnectionActions";
import { remoteProjectForPath } from "./remoteProjects";
import { remoteSshEnvironmentId } from "./remoteSshProfiles";

const storage = new Map<string, string>();
if (typeof globalThis.localStorage === "undefined") {
  Object.defineProperty(globalThis, "localStorage", {
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, String(value)),
      removeItem: (key: string) => storage.delete(key),
      clear: () => storage.clear(),
    },
    configurable: true,
    writable: true,
  });
}
const dispatched: Event[] = [];
globalThis.window = {
  addEventListener: () => {},
  removeEventListener: () => {},
  dispatchEvent: (event: Event) => {
    dispatched.push(event);
    return true;
  },
} as unknown as Window & typeof globalThis;

const profile: SshConnection = { id: "p1", name: "prod", host: "example.test" };
const local = { kind: "local" } as const;
const opened = vi.fn();
let unsubscribe: () => void;

afterEach(() => unsubscribe());

beforeEach(() => {
  opened.mockReset();
  unsubscribe = subscribeHarnessProjectOpenings(opened);
  localStorage.clear();
  dispatched.length = 0;
  mocks.connect.mockReset();
  mocks.disconnectProfiles.mockReset().mockResolvedValue(undefined);
  mocks.closeProfile.mockReset().mockResolvedValue(undefined);
  mocks.env = { kind: "local" };
});

describe("surfaces", () => {
  it("defaults to the terminal and only the explicit value selects the Harness", () => {
    expect(surfaceOf({})).toBe("terminal");
    expect(surfaceOf({ defaultSurface: "harness" })).toBe("harness");
    expect(otherSurface("terminal")).toBe("harness");
    expect(otherSurface("harness")).toBe("terminal");
  });
});

describe("profile links and row actions", () => {
  const pool = [
    {
      key: { profileId: "p1", root: "/a" },
      sessionId: 4,
      leases: 1,
      state: { phase: "ready" },
    },
    {
      key: { profileId: "p2", root: "/b" },
      sessionId: undefined,
      leases: 1,
      state: {},
    },
  ] as never;

  it("matches a profile only by exact id on every source", () => {
    const sshEnv = {
      kind: "ssh",
      connection: { ...profile, id: "p1" },
      root: "/",
    } as never;
    expect(
      profileLinks("p1", { workspaceEnv: sshEnv, harnessEnv: local, pool: [] }),
    ).toEqual({ workspace: false, harness: false, pooledSessions: 0 });
    expect(
      profileLinks("p1", {
        workspaceEnv: local,
        harnessEnv: { kind: "ssh", connection: { id: "p1" }, sessionId: 4 },
        pool,
      }),
    ).toEqual({ workspace: false, harness: true, pooledSessions: 1 });
    expect(
      profileLinks("p2", { workspaceEnv: local, harnessEnv: local, pool }),
    ).toEqual({ workspace: false, harness: false, pooledSessions: 0 });
  });

  it("offers Disconnect only while something is connected", () => {
    const idle = { workspace: false, harness: false, pooledSessions: 0 };
    expect(sshRowActions(idle)).toEqual(["open-terminal", "open-harness"]);
    for (const links of [
      { ...idle, workspace: true },
      { ...idle, harness: true },
      { ...idle, pooledSessions: 2 },
    ]) {
      expect(isProfileConnected(links)).toBe(true);
      expect(sshRowActions(links)).toEqual([
        "open-terminal",
        "open-harness",
        "disconnect",
      ]);
    }
  });
});

describe("openSshProfileInHarness", () => {
  it("uses an explicit destination callback instead of opening against later app selection", async () => {
    mocks.connect.mockResolvedValue({ kind: "ssh", connection: profile, root: "/srv/project", sessionId: 3 });
    const selected = vi.fn();
    const path = await openSshProfileInHarness(profile, selected);
    expect(selected).toHaveBeenCalledExactlyOnceWith(path);
    expect(opened).not.toHaveBeenCalled();
    expect(dispatched.filter((event) => event.type === "voktty:open-harness")).toHaveLength(0);
    expect(remoteProjectForPath(path)).toMatchObject({ environmentId: remoteSshEnvironmentId(profile.id), cwd: "/srv/project" });
  });
  it("connects, registers the project root and asks the app to show it", async () => {
    mocks.connect.mockResolvedValue({
      kind: "ssh",
      connection: profile,
      root: "/home/dev",
      sessionId: 3,
    });
    const path = await openSshProfileInHarness(profile);
    expect(path).toBe(harnessProjectPath("p1", "/home/dev"));
    expect(remoteProjectForPath(path)).toMatchObject({
      environmentId: remoteSshEnvironmentId("p1"),
      cwd: "/home/dev",
    });
    expect(opened).toHaveBeenCalledExactlyOnceWith(path);
    expect(dispatched.filter((event) => event.type === "voktty:open-harness")).toHaveLength(0);
  });

  it("does not open the Harness when the connection fails", async () => {
    mocks.connect.mockRejectedValue(new Error("auth failed"));
    await expect(openSshProfileInHarness(profile)).rejects.toThrow(
      "auth failed",
    );
    expect(opened).not.toHaveBeenCalled();
    expect(dispatched.filter((event) => event.type === "voktty:open-harness")).toHaveLength(0);
  });

  it("captures the desktop opener before connecting and never delivers to a replacement", async () => {
    let resolve!: (value: unknown) => void;
    mocks.connect.mockReturnValueOnce(new Promise((yes) => { resolve = yes; }));
    const pending = openSshProfileInHarness(profile);
    unsubscribe();
    const replacement = vi.fn();
    unsubscribe = subscribeHarnessProjectOpenings(replacement);
    resolve({ kind: "ssh", connection: profile, root: "/late", sessionId: 3 });
    await pending;
    expect(opened).not.toHaveBeenCalled();
    expect(replacement).not.toHaveBeenCalled();
    expect(dispatched.filter((event) => event.type === "voktty:open-harness")).toHaveLength(0);
  });
});

describe("closeSshProfileSessions", () => {
  it("disconnects the Harness when it holds the profile and always closes pooled sessions", async () => {
    mocks.env = { kind: "ssh", connection: { id: "p1" } };
    await closeSshProfileSessions("p1");
    expect(mocks.disconnectProfiles).toHaveBeenCalledTimes(1);
    expect(mocks.closeProfile).toHaveBeenCalledWith("p1");
  });

  it("clears a background profile without targeting the selected unrelated profile", async () => {
    mocks.env = { kind: "ssh", connection: { id: "other" } };
    await closeSshProfileSessions("p1");
    expect(mocks.disconnectProfiles).toHaveBeenCalledWith(new Set(["p1"]));
    expect(mocks.closeProfile).toHaveBeenCalledWith("p1");
    expect(mocks.closeProfile).not.toHaveBeenCalledWith("other");
  });
});

describe("profiles that reach the same server", () => {
  const a = {
    id: "ssh-1",
    name: "code1",
    host: "192.168.1.4",
    user: "abc",
    port: 9191,
  };
  const b = {
    id: "ssh-config-code1",
    name: "forgenex-code1",
    host: "192.168.1.4",
    user: "ABC",
    port: 9191,
  };
  const other = {
    id: "ssh-3",
    name: "code2",
    host: "192.168.1.4",
    user: "abc",
    port: 9192,
  };

  it("matches host, user and port ignoring case and the default port", () => {
    expect(sameSshTarget(a, b)).toBe(true);
    expect(sameSshTarget(a, other)).toBe(false);
    expect(sameSshTarget({ host: "h" }, { host: "H", port: 22 })).toBe(true);
  });

  it("collects every saved duplicate and tolerates an unsaved origin", () => {
    expect([...relatedProfileIds("ssh-1", [a, b, other])].sort()).toEqual([
      "ssh-1",
      "ssh-config-code1",
    ]);
    expect([...relatedProfileIds("ghost", [a, b])]).toEqual(["ghost"]);
    expect(
      [...relatedProfileIds("ghost", [a], [{ ...b, id: "ghost" }])].sort(),
    ).toEqual(["ghost", "ssh-1"]);
  });

  it("treats a connection opened through a duplicate as connected, and closes it", async () => {
    const related = relatedProfileIds("ssh-1", [a, b]);
    mocks.env = { kind: "ssh", connection: { id: "ssh-config-code1" } };
    expect(
      profileLinks(
        "ssh-1",
        {
          workspaceEnv: local,
          harnessEnv: { ...mocks.env, sessionId: 7 },
          pool: [{
            key: { profileId: "ssh-config-code1", root: "." },
            sessionId: 7, leases: 1, state: { phase: "ready", attempt: 1, error: null },
          }],
        },
        related,
      ).harness,
    ).toBe(true);
    await closeSshProfileSessions("ssh-1", related);
    expect(mocks.disconnectProfiles).toHaveBeenCalledTimes(1);
    expect(mocks.closeProfile.mock.calls.map((call) => call[0]).sort()).toEqual(
      ["ssh-1", "ssh-config-code1"],
    );
  });
});
