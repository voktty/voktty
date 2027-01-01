// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ProjectMemoryPanel from "@/modules/workspace-kit/components/ProjectMemoryPanel";
import {
  captureTeamHistoryReader,
  clearLiveAgentRegistry,
  registerLiveAgent,
} from "@/modules/teams/lib/agentRegistry";
import type { MemoryConversation } from "@/modules/workspace-kit/lib/memoryConversation";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const remoteInvoke = vi.hoisted(() => vi.fn());
vi.mock("@/modules/workspace-kit/lib/remoteMemoryTransport", () => ({
  createRemoteMemoryTransport: () => ({
    invoke: remoteInvoke,
    check: () => {},
    release: async () => {},
  }),
}));
vi.mock("@/modules/i18n", () => ({
  useTranslation: () => ({ t: (key: string) => key, language: "es" }),
}));
let container: HTMLDivElement;
let root: Root;
const target = {
  path: "/owned/src",
  environment: { kind: "local" as const },
  source: "terminal:one",
};
const text = "café\r\n<script>literal</script><img src=x onerror=untrusted()>";
function reply() {
  return {
    schema: 1,
    root: "/canonical/project",
    complete: false,
    blockedCount: 1,
    files: [
      { path: ".voktty/PROJECT.md", fact: { kind: "file", text } },
      { path: ".voktty/plans/missing.md", fact: { kind: "absent" } },
      { path: ".voktty/plans/blocked.md", fact: { kind: "blocked" } },
    ],
  };
}
function button(label: string) {
  const found = [...container.querySelectorAll("button")].find(
    (element) => element.textContent === label,
  );
  if (!found) throw new Error(`Missing button ${label}`);
  return found;
}
function historyPage(sequence: number) {
  const id = sequence.toString(16).padStart(64, "0");
  return {
    schema: 1,
    history: true,
    scope: "worktree",
    retained: 9,
    discarded: 2,
    cursor: sequence > 1 ? `${"a".repeat(64)}:${sequence}:${id}` : null,
    items: [{ id, sequence, observedAt: 123, kind: sequence > 1 ? "branch" : "log" }],
  };
}

it.each(["ssh", "namespace"])("keeps %s documents separate from local history", async (route) => {
  const respond = invoke.getMockImplementation();
  if (!respond) throw new Error("Missing memory fixture");
  remoteInvoke.mockReset().mockImplementation(respond);
  const remote = route === "ssh"
    ? {
        ...target,
        environment: {
          kind: "ssh" as const,
          root: "/owned",
          connection: { id: "ssh", name: "SSH", host: "host" },
        },
      }
    : { ...target, path: "remote://host/project" };
  await act(async () => root.render(<ProjectMemoryPanel target={remote} />));
  invoke.mockClear();
  await click("common.browse");
  expect(container.querySelector("pre")?.textContent).toBe(text);
  expect(container.textContent).toContain("projectMemory.history.localOnly");
  expect(container.textContent).toContain("projectMemory.filesRead 1/3");
  expect(container.textContent).not.toContain("projectMemory.recordHandoff");
  expect(container.textContent).not.toContain("projectMemory.history.title");
  expect(invoke).not.toHaveBeenCalled();
  expect(remoteInvoke.mock.calls.map(([command]) => command)).toEqual([
    "project_memory_open",
    "project_memory_select",
    "project_memory_discover",
    "project_memory_documents",
  ]);
});

it("keeps UTF-8 snapshot coverage separate from the selected file and search results", async () => {
  const snapshot = reply();
  const extra = "é".repeat(13000);
  snapshot.files.push({ path: ".voktty/plans/extra.md", fact: { kind: "file", text: extra } });
  invoke.mockResolvedValueOnce(snapshot);
  await click("common.browse");
  const size = new Intl.NumberFormat("es", {
    style: "unit", unit: "byte", unitDisplay: "short",
  });
  const total = new TextEncoder().encode(text).length + 26000;
  const budget = `projectMemory.textLoaded ${size.format(total)} / ${size.format(2097152)}`;
  expect(container.textContent).toContain(budget);
  await click(".voktty/plans/missing.md");
  expect(container.textContent).not.toContain("projectMemory.selectedFile");
  const input = container.querySelector<HTMLInputElement>("input[type=search]");
  if (!input) throw new Error("Missing memory search input");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "extra");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(container.querySelector("output")?.textContent).toBe("1/4");
  expect(container.textContent).toContain("projectMemory.filesRead 2/4");
  expect(container.textContent).toContain(budget);
  expect(container.textContent).toContain(
    `projectMemory.selectedFile ${size.format(26000)} / ${size.format(262144)}`,
  );
  expect(invoke).toHaveBeenCalledTimes(4);
});

it("reads local history explicitly and pages with the original selection", async () => {
  await click("common.browse");
  expect(invoke).toHaveBeenCalledTimes(4);
  const page = historyPage(2);
  invoke.mockResolvedValueOnce(page);
  await click("projectMemory.history.title");
  const args = {
    handle: { id: 1, token: "owner" },
    selection: "selection",
    root: "/canonical/project",
    cursor: null,
  };
  expect(invoke).toHaveBeenLastCalledWith("project_memory_history", args);
  expect(container.textContent).toContain("projectMemory.history.branch");
  expect(container.textContent).toContain("projectMemory.history.discarded 2");
  invoke.mockResolvedValueOnce(historyPage(1));
  await click("projectMemory.history.older");
  expect(invoke).toHaveBeenLastCalledWith("project_memory_history", {
    ...args,
    cursor: page.cursor,
  });
  expect(container.textContent).toContain("projectMemory.history.log");
  expect(container.textContent).not.toContain("projectMemory.history.older");
  expect(invoke).toHaveBeenCalledTimes(6);
});

it.each(["focus", "registration", "clear"])("retires private history on %s loss", async (loss) => {
  const projectPath = "/canonical/project";
  const owner = {
    sessionId: "reader-session", agentName: "reader", projectPath,
    role: "roles/dev.md", isOrchestrator: false, permissions: { canManageAgents: false },
    launchedAt: new Date().toISOString(), agentToken: "a".repeat(32),
  };
  registerLiveAgent(owner);
  let focused = true;
  const listeners = new Set<() => void>();
  const subscribe = (fn: () => void) => {
    listeners.add(fn);
    return () => { listeners.delete(fn); };
  };
  const teamReader = captureTeamHistoryReader(owner.sessionId, projectPath, () => focused, subscribe);
  expect(JSON.stringify(teamReader)).not.toContain(owner.agentToken);
  const conversation: MemoryConversation = {
    projectCwd: projectPath, cwd: target.path, environment: target.environment,
    isCurrent: () => focused, status: () => "inactive", subscribe,
    bind: async () => {}, read: async () => null, close: async () => {}, teamReader,
  };
  await act(async () => root.render(<ProjectMemoryPanel target={target} conversation={conversation} />));
  await click("common.browse");
  expect(invoke.mock.calls.some(([cmd]) => cmd === "project_memory_history")).toBe(false);
  const field = container.querySelector<HTMLInputElement>("details input");
  if (!field) throw new Error("Missing team target");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(field, "worker");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const page = historyPage(2);
  const team = { ...page, scope: "team-approval", items: [{ ...page.items[0], kind: "approval" }] };
  invoke.mockResolvedValueOnce(page);
  await click("common.search");
  expect(container.querySelector("details [role=alert]")).not.toBeNull();
  invoke.mockResolvedValueOnce(team);
  await click("common.search");
  expect(invoke).toHaveBeenLastCalledWith("project_memory_history", expect.objectContaining({
    root: projectPath, cursor: null,
    team: { sessionId: owner.sessionId, agentToken: owner.agentToken,
      target: "worker", kind: "approval", consumer: "reviewer" },
  }));
  expect(container.querySelector<HTMLElement>("details code")?.title).toBe(page.items[0].id);
  let settle!: (value: unknown) => void;
  invoke.mockReturnValueOnce(new Promise((resolve) => { settle = resolve; }));
  await click("projectMemory.history.older");
  await act(async () => {
    if (loss === "registration") registerLiveAgent({ ...owner });
    else if (loss === "clear") clearLiveAgentRegistry();
    else {
      focused = false;
      for (const listener of [...listeners]) listener();
    }
  });
  expect(container.textContent).not.toContain("projectMemory.history.team");
  await act(async () => settle(team));
  expect(container.querySelector("details code")).toBeNull();
  expect(container.textContent).toContain("projectMemory.history.title");
});

it("keeps the last valid history page when a continuation repeats or changes scope", async () => {
  await click("common.browse");
  const first = historyPage(3);
  invoke.mockResolvedValueOnce(first);
  await click("projectMemory.history.title");
  const older = historyPage(2);
  for (const invalid of [
    first,
    { ...older, cursor: older.cursor?.replace(/^a/, "c") },
    { ...historyPage(1), items: [{ ...historyPage(1).items[0], id: first.items[0].id }] },
  ]) {
    invoke.mockResolvedValueOnce(invalid);
    await click("projectMemory.history.older");
    expect(container.textContent).toContain("projectMemory.error");
    expect(container.textContent).toContain("projectMemory.history.branch");
  }
  invoke.mockResolvedValueOnce(historyPage(1));
  await click("projectMemory.history.older");
  expect(container.textContent).not.toContain("projectMemory.error");
  expect(container.textContent).toContain("projectMemory.history.log");
  expect(invoke.mock.calls.slice(5).every(([command, args]) =>
    command === "project_memory_history" && args.cursor === first.cursor,
  )).toBe(true);
});

it("rejects malformed history without replacing documents and drops late pages", async () => {
  await click("common.browse");
  invoke.mockResolvedValueOnce({ ...historyPage(2), cursor: "invalid" });
  await click("projectMemory.history.title");
  expect(container.textContent).toContain("projectMemory.error");
  expect(container.querySelector("pre")?.textContent).toBe(text);
  let resolve!: (value: ReturnType<typeof historyPage>) => void;
  invoke.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
  await click("projectMemory.history.title");
  await click("common.back");
  await click("common.browse");
  await act(async () => resolve(historyPage(1)));
  expect(container.textContent).not.toContain("projectMemory.history.log");
});
async function click(label: string) {
  await act(async () => button(label).click());
}
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  invoke.mockReset();
  invoke.mockImplementation(async (command: string) => {
    if (command === "project_memory_open") return { id: 1, token: "owner" };
    if (command === "project_memory_select") return "selection";
    if (command === "project_memory_discover")
      return {
        schema: 1,
        root: "/canonical/project",
        blockedCount: 0,
        scope: { state: "ready", ancestryComplete: true },
      };
    if (command === "project_memory_documents") return reply();
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root.render(<ProjectMemoryPanel target={target} />));
});
afterEach(async () => {
  await act(async () => root.unmount());
  clearLiveAgentRegistry();
  container.remove();
  vi.unstubAllGlobals();
});

const handoff = {
  path: `.voktty/continuity/handoffs/2026-11-01-1320-dev_api-2-${"a".repeat(64)}.md`,
  text: "# Handoff v1 · T-4 · H2\n- next: <script>literal</script>",
  published: false,
  receipt: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
};

async function enterVerdict(value: string) {
  const field = container.querySelector("textarea");
  if (!field) throw new Error("Missing handoff input");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

it("previews literal text and confirms only the reviewed receipt", async () => {
  await click("common.browse");
  await click("projectMemory.recordHandoff");
  const draft = JSON.parse(container.querySelector("textarea")?.value ?? "{}");
  const verdict = JSON.stringify({
    ...draft, task: "T-4", milestone: "H2", agent: "dev_api-2",
    tested: "unit", skipped: "e2e", risks: "pending", next: "verify",
    references: ".voktty/PROJECT.md",
  });
  await enterVerdict(verdict);
  expect(invoke).toHaveBeenCalledTimes(4);
  invoke.mockResolvedValueOnce(handoff);
  await click("projectMemory.preview");
  const scope = {
    handle: { id: 1, token: "owner" },
    selection: "selection",
    root: "/canonical/project",
  };
  expect(invoke).toHaveBeenLastCalledWith("project_memory_handoff", {
    ...scope, request: { kind: "preview", verdict },
  });
  expect(container.textContent).toContain(handoff.text);
  expect(container.querySelector("script")).toBeNull();
  invoke.mockResolvedValueOnce({ ...handoff, published: true, receipt: null });
  await click("common.save");
  expect(invoke).toHaveBeenLastCalledWith("project_memory_handoff", {
    ...scope, request: { kind: "confirm", receipt: handoff.receipt },
  });
  expect(container.textContent).toContain("common.saved");
  expect(container.textContent).not.toContain("projectMemory.publicWarning");
});

it("rejects oversized drafts, malformed replies and obsolete previews", async () => {
  await click("common.browse");
  await click("projectMemory.recordHandoff");
  await enterVerdict("é".repeat(8193));
  await click("projectMemory.preview");
  expect(invoke).toHaveBeenCalledTimes(4);
  await enterVerdict("{}");
  invoke.mockResolvedValueOnce({ ...handoff, path: "../outside.md" });
  await click("projectMemory.preview");
  expect(container.textContent).toContain("projectMemory.handoffFailed");
  expect(container.textContent).not.toContain("outside.md");
  let settle!: (value: typeof handoff) => void;
  invoke.mockReturnValueOnce(new Promise((resolve) => { settle = resolve; }));
  await click("projectMemory.preview");
  await click("common.refresh");
  await act(async () => settle(handoff));
  expect(container.textContent).not.toContain(handoff.text);
  expect(container.textContent).not.toContain("common.save");
});

it("browses only on explicit action with the original receipt and observed root", async () => {
  expect(invoke.mock.calls.map(([command]) => command)).toEqual([
    "project_memory_open",
    "project_memory_select",
    "project_memory_discover",
  ]);
  await click("common.browse");
  expect(invoke).toHaveBeenLastCalledWith("project_memory_documents", {
    handle: { id: 1, token: "owner" },
    selection: "selection",
    root: "/canonical/project",
  });
  expect(container.querySelector("pre")?.textContent).toBe(text);
  expect(container.querySelector("script")).toBeNull();
  expect(container.querySelector("img")).toBeNull();
  expect(container.textContent).toContain("projectMemory.incomplete");
  await click(".voktty/plans/missing.md");
  expect(container.textContent).toContain("projectMemory.missingFile");
  await click(".voktty/plans/blocked.md");
  expect(container.textContent).toContain("projectMemory.currentUnavailable");
  await click("common.back");
  expect(container.textContent).toContain("projectMemory.found");
  expect(invoke.mock.calls.map(([command]) => command)).toEqual([
    "project_memory_open",
    "project_memory_select",
    "project_memory_discover",
    "project_memory_documents",
  ]);
});
it("refreshes the snapshot without carrying old content through a new load", async () => {
  await click("common.browse");
  let resolve!: (value: ReturnType<typeof reply>) => void;
  const pending = new Promise<ReturnType<typeof reply>>((yes) => {
    resolve = yes;
  });
  invoke.mockImplementationOnce(() => pending);
  await click("common.refresh");
  expect(container.querySelector("pre")).toBeNull();
  expect(button("common.refresh").disabled).toBe(true);
  expect(button("common.back").disabled).toBe(true);
  await act(async () => resolve(reply()));
  expect(container.querySelector("pre")?.textContent).toBe(text);
});
it("suppresses late document data after directory withdrawal and a round trip", async () => {
  let resolve!: (value: ReturnType<typeof reply>) => void;
  const pending = new Promise<ReturnType<typeof reply>>((yes) => {
    resolve = yes;
  });
  invoke.mockImplementationOnce(() => pending);
  await click("common.browse");
  await act(async () => root.render(<ProjectMemoryPanel target={null} />));
  await act(async () => root.render(<ProjectMemoryPanel target={target} />));
  await act(async () => resolve(reply()));
  expect(container.textContent).not.toContain(text);
  expect(
    [...container.querySelectorAll("button")].some(
      (element) => element.textContent === ".voktty/PROJECT.md",
    ),
  ).toBe(false);
  expect(container.textContent).toContain("projectMemory.found");
  expect(invoke).toHaveBeenCalledWith("project_memory_close", {
    handle: { id: 1, token: "owner" },
  });
});
it("rejects a different native root and permits an explicit retry", async () => {
  invoke.mockResolvedValueOnce({ ...reply(), root: "/other" });
  await click("common.browse");
  expect(container.textContent).toContain("projectMemory.error");
  expect(container.textContent).not.toContain(text);
  await click("common.refresh");
  expect(container.querySelector("pre")?.textContent).toBe(text);
});
it("offers no browser for incomplete observations or unsupported environments", async () => {
  invoke.mockResolvedValueOnce({
    schema: 1,
    root: "/canonical/project",
    blockedCount: 1,
    scope: { state: "incomplete", ancestryComplete: false },
  });
  await click("common.refresh");
  expect(container.textContent).not.toContain("common.browse");
  await act(async () =>
    root.render(
      <ProjectMemoryPanel
        target={{
          ...target,
          environment: { kind: "wsl", distro: "unavailable" },
        }}
      />,
    ),
  );
  expect(container.textContent).toContain("projectMemory.unsupported");
  expect(
    invoke.mock.calls.some(
      ([command]) => command === "project_memory_documents",
    ),
  ).toBe(false);
});

function completeReply() {
  const snapshot = reply();
  snapshot.complete = true;
  snapshot.blockedCount = 0;
  snapshot.files = snapshot.files.filter(({ fact }) => fact.kind !== "blocked");
  return snapshot;
}

it.each(["partial catalog", "truncated publication"])(
  "requires explicit selection for a %s even with one visible candidate",
  async (reason) => {
    const snapshot = reason === "partial catalog" ? reply() : completeReply();
    const body = "# Handoff v1 · T-4 · H2\n\n- id: abc\n- task: T-4\n- state: delivered\n";
    const content = reason === "partial catalog" ? `${body}- integratedAt: unknown\n` : body;
    snapshot.files.push({ path: handoff.path, fact: { kind: "file", text: content } });
    invoke.mockResolvedValueOnce(snapshot);
    await click("common.browse");
    expect(container.querySelector("pre")).toBeNull();
    await click(handoff.path);
    expect(container.querySelector("pre")?.textContent).toBe(content);
    expect(invoke).toHaveBeenCalledTimes(4);
  },
);

it("summarizes a handoff and opens only a reference in the same snapshot", async () => {
  const snapshot = completeReply();
  snapshot.files.push({
    path: handoff.path,
    fact: {
      kind: "file",
      text: "# Handoff v1 · T-42 · H3\r\n- state: blocked\r\n- next: <script>\r\n- references: .voktty/PROJECT.md\r\n- integratedAt: unknown\r\n",
    },
  });
  invoke.mockResolvedValueOnce(snapshot);
  await click("common.browse");
  const summary = container.querySelector("details");
  expect(summary?.textContent).toContain("state: blocked");
  expect(summary?.textContent).toContain("next: <script>");
  expect(container.querySelector("script")).toBeNull();
  await act(async () => summary?.querySelector("button")?.click());
  expect(container.querySelector("pre")?.textContent).toBe(text);
  expect(invoke).toHaveBeenCalledTimes(4);
});

it("requires a choice for tied handoffs and leaves unobserved links inert", async () => {
  const snapshot = completeReply();
  for (const name of ["2026-10-12-1230-a", "2026-10-12-1230-b", "2026-13-40-9999-c"]) {
    snapshot.files.push({
      path: `.voktty/continuity/handoffs/${name}.md`,
      fact: { kind: "file", text: "# Handoff v1 · T-42\n- references: ../private.md" },
    });
  }
  invoke.mockResolvedValueOnce(snapshot);
  await click("common.browse");
  expect(container.querySelector("pre")).toBeNull();
  await click("2026-10-12-1230-b.md");
  expect(container.querySelector("details")?.textContent).toContain("../private.md");
  expect(container.querySelector("details button, details a")).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(4);
});

it("selects only the requested task across parallel handoffs and keeps other hits browsable", async () => {
  const snapshot = completeReply();
  snapshot.files.push({
    path: ".voktty/plans/T-420.md",
    fact: { kind: "file", text: "T-420\nαT-4\nT-4-extra\nQ-70" },
  });
  for (const [minute, task, extra] of [
    ["1200", "T-4", "T-420 unrelated\nQ-7: pending\nQ-70 unrelated"],
    ["1210", "T-42", "- next: see T-4 and T-7"],
    ["1220", "T-4", "- task: T-7"],
  ]) {
    snapshot.files.push({
      path: `.voktty/continuity/handoffs/2026-10-12-${minute}-dev_api-2.md`,
      fact: {
        kind: "file",
        text: `# Handoff v1 · ${task} · H3\r\n- task: ${task}\r\n- agent: dev_api-2\r\n- revision: unknown\r\n${extra}`,
      },
    });
  }
  invoke.mockResolvedValueOnce(snapshot);
  await click("common.browse");
  const input = container.querySelector<HTMLInputElement>("input[type=search]");
  if (!input) throw new Error("Missing memory search input");
  const search = (value: string) => act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await search("T-4");
  expect(container.textContent).not.toContain("T-420.md");
  expect(container.textContent).toContain("common.search (2)");
  expect(container.querySelector("summary")?.textContent).toContain("T-4 · H3");
  expect(container.querySelector("details")?.textContent).toContain("agent: dev_api-2");
  expect(container.querySelector("details")?.textContent).toContain("revision: unknown");
  expect(container.querySelector("pre")?.textContent).not.toContain("T-7");
  await search("t-7");
  expect(container.querySelector("pre")).toBeNull();
  await click(".voktty/continuity/handoffs/2026-10-12-1210-dev_api-2.md");
  expect(container.querySelector("pre")?.textContent).toContain("T-42");
  await search("q-7");
  expect(container.textContent).not.toContain("T-420.md");
  expect(container.textContent).toContain("common.search (1)");
  expect(container.textContent).toContain("6 · Q-7: pending");
  expect(invoke).toHaveBeenCalledTimes(4);
});

it("shows the latest handoff and filters evidence without another native request", async () => {
  const snapshot = completeReply();
  snapshot.files.push({
    path: ".voktty/continuity/handoffs/2026-10-12-1230-dev.md",
    fact: { kind: "file", text: "# T-42" },
  });
  invoke.mockResolvedValueOnce(snapshot);
  await click("common.browse");
  expect(container.querySelector("pre")?.textContent).toBe("# T-42");
  const input = container.querySelector<HTMLInputElement>("input[type=search]");
  if (!input) throw new Error("Missing memory search input");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "CAFÉ");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(container.querySelector("pre")?.textContent).toBe(text);
  expect(container.querySelector("details")?.textContent).toContain("1 · café");
  expect(invoke).toHaveBeenCalledTimes(4);
});
