// @vitest-environment happy-dom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useTabs } from "@/modules/tabs/lib/useTabs";
import { disposeSession } from "@/modules/terminal/lib/useTerminalSession";

vi.mock("@/modules/terminal/lib/useTerminalSession", () => ({
  disposeSession: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

let api: ReturnType<typeof useTabs>;
let root: Root;

function Host() {
  api = useTabs();
  return null;
}

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.clearAllMocks();
  root = createRoot(document.createElement("div"));
  await act(async () => root.render(<StrictMode><Host /></StrictMode>));
});

afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it.each(["shortcut", "exit"])("follows the surviving directory after %s", async (mode) => {
  let group!: ReturnType<typeof api.newAgentGroupTab>;
  await act(async () => {
    group = api.newAgentGroupTab("/work", "group", 2);
  });
  const [first, second] = group.leafIds;
  await act(async () => {
    api.setLeafCwd(first, "/work/first");
    api.setLeafCwd(second, "/work/second");
  });
  await act(async () => {
    if (mode === "shortcut") api.closeActivePane(group.tabId);
    else api.closePaneByLeaf(first);
  });
  expect(api.getTab(group.tabId)).toMatchObject({
    activeLeafId: second,
    cwd: "/work/second",
  });
  expect(disposeSession).toHaveBeenCalledExactlyOnceWith(first);
});

it("releases both exited panes exactly once in one React batch", async () => {
  let group!: ReturnType<typeof api.newAgentGroupTab>;
  await act(async () => {
    group = api.newAgentGroupTab("/work", "group", 3);
  });
  const [first, second, third] = group.leafIds;
  await act(async () => {
    api.closePaneByLeaf(first);
    api.closePaneByLeaf(second);
    api.closePaneByLeaf(second);
  });
  expect(api.getTab(group.tabId)).toMatchObject({ activeLeafId: third });
  expect(vi.mocked(disposeSession).mock.calls).toEqual([[first], [second]]);
});

it("splits the newly focused pane and returns the actual new ID synchronously", async () => {
  let group!: ReturnType<typeof api.newAgentGroupTab>;
  await act(async () => {
    group = api.newAgentGroupTab("/work", "group", 2);
  });
  let id: number | null = null;
  await act(async () => {
    api.setLeafCwd(group.leafIds[1], "/work/next");
    api.focusPane(group.tabId, group.leafIds[1]);
    id = api.splitActivePane(group.tabId, "row");
  });
  expect(id).not.toBeNull();
  expect(api.getTab(group.tabId)).toMatchObject({ activeLeafId: id, cwd: "/work/next" });
});

it("keeps SSH splits independent and preserves focus on background exit", async () => {
  let tabId = 0;
  let original = 0;
  await act(async () => {
    const opened = api.newSshTab("/srv/app", "Build", {
      kind: "ssh",
      root: "/srv/app",
      sessionId: 7,
      connection: { id: "build", name: "Build", host: "build.example" },
    });
    tabId = opened.tabId;
    original = opened.leafId;
    api.splitActivePane(tabId, "col");
  });
  const tab = api.getTab(tabId);
  if (tab?.kind !== "terminal") throw new Error("Missing SSH terminal");
  await act(async () => {
    api.setLeafCwd(tab.activeLeafId, "/srv/app/sub");
    api.closePaneByLeaf(original);
  });
  expect(api.getTab(tabId)).toMatchObject({
    cwd: "/srv/app/sub",
    activeLeafId: tab.activeLeafId,
    paneTree: {
      id: tab.activeLeafId,
      sshSessionName: expect.stringMatching(/^pane-/),
    },
  });
  expect(disposeSession).toHaveBeenCalledExactlyOnceWith(original);
});
