import { createElement } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { useControlBridge } from "@/modules/control/useControlBridge";
import {
  captureTeamHistoryReader,
  generateAgentToken,
  registerLiveAgentWithControl,
} from "@/modules/teams/lib/agentRegistry";
import { beginTeamCompaction } from "@/modules/teams/lib/runtimeObservation";
import { createNativeMemoryPresentation } from "@/modules/workspace-kit/lib/nativeMemory";
import { TeamMemoryHistory } from "@/modules/workspace-kit/components/MemoryHistory";
import { createRemoteMemoryTransport } from "@/modules/workspace-kit/lib/remoteMemoryTransport";
import { remoteSessions } from "@/modules/remote/sessionManager";
import { ProjectMemoryButton } from "@/modules/workspace-kit/components/ProjectMemoryButton";
import { t } from "@/modules/i18n";
import { remotePath } from "@/modules/connections/model/remoteProjects";
import { listen } from "@tauri-apps/api/event";

async function waitForPanel(step, find, timeout = 9000) {
  stage = step;
  const deadline = performance.now() + timeout;
  while (performance.now() < deadline) {
    const result = find();
    if (result) return result;
    await new Promise((resolve) => setTimeout(resolve, 75));
  }
  throw new Error("Missing panel state");
}

async function checkHandoff(panel) {
  stage = "handoff";
  const evidence = await (await fetch("/evidence")).json();
  const input = () => panel.querySelector("input[type=search]");
  const search = (task) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(
      input(), task,
    );
    flushSync(() => input().dispatchEvent(new Event("input", { bubbles: true })));
  };
  function choose(candidate) {
    search(candidate.task);
    if (panel.querySelector('pre, fieldset button[aria-pressed="true"]'))
      throw new Error("Automatically selected an incomplete handoff");
    const option = [...panel.querySelectorAll("fieldset button")].find(
      (button) => button.textContent === candidate.path,
    );
    flushSync(() => option.click());
    if (panel.querySelector("pre")?.textContent !== candidate.text)
      throw new Error("Manual selection lost the observed document");
  }
  stage = "truncated";
  choose(evidence.cut);
  async function refreshCatalog(mode) {
    stage = mode;
    const response = await fetch("/" + mode, { method: "POST" });
    if (!response.ok) throw new Error("Cannot change temporary catalog");
    const previous = input();
    const refresh = [...panel.querySelectorAll("button")].find(
      (button) => button.textContent === t("common.refresh"),
    );
    refresh.click();
    await waitForPanel(mode, () => !previous.isConnected && input());
    if (panel.textContent.includes(t("projectMemory.incomplete")) !== (mode === "partial"))
      throw new Error("Incorrect snapshot coverage");
  }
  await refreshCatalog("partial");
  try {
    choose({ task: evidence.task, path: evidence.path, text: evidence.published });
  } finally {
    await refreshCatalog("restore");
  }
  stage = "tie";
  search(evidence.tiedTask);
  if (panel.querySelector('pre, fieldset button[aria-pressed="true"]'))
    throw new Error("Automatically selected a tied handoff");
  const choices = [...panel.querySelectorAll("button")].filter(
    (button) => !button.closest("fieldset") && button.textContent.endsWith(".md"),
  );
  if (choices.length !== evidence.choices.length)
    throw new Error("Unexpected handoff candidates");
  for (const { path, state } of evidence.choices) {
    const choice = choices.find((button) => button.textContent === path.split("/").pop());
    flushSync(() => choice.click());
    if (panel.querySelector('fieldset button[aria-pressed="true"]')?.textContent !== path ||
        !panel.querySelector("pre")?.textContent.includes("- state: " + state))
      throw new Error("Wrong handoff selected");
  }
  stage = "handoff";
  search(evidence.task);
  const selected = panel.querySelector('fieldset button[aria-pressed="true"]');
  const summary = [...panel.querySelectorAll("details")].find(
    (item) => item.querySelector("summary")?.textContent ===
      "Handoff v1 · " + evidence.task + " · " + evidence.milestone,
  );
  const fields = summary?.querySelector("p")?.textContent.split("\n");
  if (selected?.textContent !== evidence.path ||
      !evidence.fields.every((field) => fields?.includes(field)))
    throw new Error("Handoff differs from CLI brief");
  stage = "reference";
  const link = summary.querySelector("button");
  if (link?.textContent !== evidence.reference) throw new Error("Wrong reference");
  link.click();
  await waitForPanel("reference", () =>
    !input().value &&
    panel.querySelector('fieldset button[aria-pressed="true"]')?.textContent === evidence.reference &&
    panel.querySelector("pre")?.textContent === evidence.text,
  );
}

async function checkMemoryPanel(target, snapshot, afterRead) {
  const host = document.body.appendChild(document.createElement("div"));
  const view = createRoot(host);
  const dialog = () => document.querySelector('[role="dialog"]');
  const render = (target) =>
    flushSync(() => view.render(createElement(ProjectMemoryButton, { target })));
  try {
    stage = "trigger";
    render(target);
    host.querySelector("button").click();
    const browse = await waitForPanel("browse", () =>
      [...(dialog()?.querySelectorAll("button") ?? [])].find(
        (button) => !button.disabled && button.textContent === t("common.browse"),
      ),
    );
    if (dialog().querySelector("dd")?.textContent !== target.path)
      throw new Error("Wrong memory directory");
    browse.click();
    const panel = await waitForPanel("catalog", () =>
      dialog()?.querySelector("fieldset button") && dialog(),
    );
    await checkHandoff(panel);
    if (snapshot && (
      !panel.textContent.includes(t("projectMemory.history.localOnly")) ||
      panel.textContent.includes(t("projectMemory.recordHandoff"))
    )) throw new Error("Incorrect SSH actions");
    const documents = snapshot?.files.filter(
      (file) => file.fact.kind === "file" && file.fact.text,
    ) ?? [];
    if (snapshot && documents.length < 2) throw new Error("Incomplete fixture");
    for (const file of documents.slice(0, 2)) {
      stage = "document";
      const option = [...panel.querySelectorAll("fieldset button")].find(
        (button) => button.textContent === file.path,
      );
      option.click();
      await waitForPanel("content", () =>
        option.getAttribute("aria-pressed") === "true" &&
        panel.querySelector("pre")?.textContent === file.fact.text,
      );
    }
    await afterRead?.(panel);
    render(null);
    await waitForPanel("withdraw", () => !dialog() && !panel.isConnected);
  } finally {
    view.unmount();
    host.remove();
  }
}

async function checkReadFault(panel, target) {
  stage = "fault";
  const session = () => remoteSessions.snapshot().find(
    (entry) => entry.key.profileId === target.environment.connection.id,
  );
  const id = session().sessionId;
  const expected = panel.querySelector("pre").textContent;
  let lost = false;
  const stop = await listen("voktty:ssh-channel-lost", ({ payload }) => {
    if (payload !== id) return;
    lost = true;
    remoteSessions.channelLost(payload);
  });
  const refresh = () => [...panel.querySelectorAll("button")].find(
    (button) => button.textContent === t("common.refresh"),
  ).click();
  try {
    const mode = await (await fetch("/fault", { method: "POST" })).text();
    if (mode !== "delay" && mode !== "drop") throw new Error("Missing fault");
    const started = performance.now();
    refresh();
    if (mode === "delay") {
      await waitForPanel("pending", () => panel.querySelector('[aria-busy="true"]'));
      await waitForPanel("timeout", () =>
        panel.querySelector("[role=alert] code")?.textContent === "timeout",
        68000,
      );
      if (performance.now() - started < 59500 || lost || panel.querySelector("pre"))
        throw new Error("Incorrect deadline");
      await reportLatency();
      refresh();
      await waitForPanel("retry", () => panel.querySelector("pre")?.textContent === expected);
      if (session()?.sessionId !== id) throw new Error("Unexpected reconnect");
    } else {
      await waitForPanel("loss", () =>
        lost && !session() && panel.querySelector("[role=alert]") && !panel.querySelector("pre"),
      );
      await reportLatency();
    }
    async function reportLatency() {
      const elapsed = Math.round(performance.now() - started);
      await fetch("/elapsed/" + elapsed, { method: "POST" });
    }
  } finally {
    stop();
  }
}

async function expectCancelled(operation) {
  try {
    await operation;
  } catch (error) {
    if (error?.code === "cancelled") return;
    throw error;
  }
  throw new Error("Unexpected memory result");
}

let stage = "registration";
async function checkRemote(path) {
  stage = "selection";
  const connection = {
    id: "fixture",
    name: "Fixture",
    host: "127.0.0.1",
    user: "memoryfixture",
    port: 22,
  };
  const environment = { kind: "ssh", connection, root: path };
  const target = {
    path,
    environment,
    source: "terminal:fixture",
  };
  const transport = createRemoteMemoryTransport(target);
  let disconnect = false;
  let received = false;
  let snapshot;
  const client = createNativeMemoryPresentation({
    ...transport,
    async invoke(command, args) {
      const reply = await transport.invoke(command, args);
      if (disconnect && command === "project_memory_documents") {
        // Retire the real session between the SSH reply and presentation.
        received = true;
        await remoteSessions.closeProfile(connection.id);
      }
      return reply;
    },
  });
  try {
    const selection = await client.select(path, environment, {
      inspectAncestors: true,
    });
    await client.inspect(selection);
    stage = "documents";
    snapshot = await client.documents(selection, path);
    if (!snapshot.filesRead || snapshot.root !== path)
      throw new Error("Missing kit");
    stage = "history";
    await expectCancelled(client.history(selection, path, null));
    await checkMemoryPanel(target, snapshot);
    await checkMemoryPanel(
      {
        ...target,
        path: remotePath("voktty-ssh-" + connection.id, path),
        source: "harness:fixture",
      },
      snapshot,
      async (panel) => {
        stage = "disconnect";
        disconnect = true;
        await expectCancelled(client.documents(selection, path));
        await waitForPanel("disconnected", () =>
          panel.querySelector("[role=alert]") && !panel.querySelector("pre"),
        );
      },
    );
    stage = "retired";
    if (!received) throw new Error("Missing late reply");
    await expectCancelled(client.documents(selection, path));
    stage = "cleanup";
  } finally {
    await client.close();
  }
  if (remoteSessions.snapshot().some((entry) => entry.key.profileId === connection.id))
    throw new Error("SSH session reopened");
  await checkMemoryPanel(target, snapshot, (panel) => checkReadFault(panel, target));
  stage = "registration";
}

async function checkView(reader, read, expected) {
  const host = document.body.appendChild(document.createElement("div"));
  const view = createRoot(host);
  try {
    flushSync(() =>
      view.render(createElement(TeamMemoryHistory, { reader, read })),
    );
    host.querySelector("details").open = true;
    const select = host.querySelector("select");
    select.value = "compaction";
    flushSync(() =>
      select.dispatchEvent(new Event("change", { bubbles: true })),
    );
    const target = host.querySelector("input");
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    ).set.call(target, "worker");
    flushSync(() =>
      target.dispatchEvent(new Event("input", { bubbles: true })),
    );
    host.querySelector("button").click();
    for (let attempt = 0; attempt < 100; attempt++) {
      if (host.querySelector("code")?.title === expected) return;
      if (host.querySelector("[role=alert]")) break;
      await new Promise((resolve) => setTimeout(resolve, 75));
    }
    throw new Error("Missing observation in the history view");
  } finally {
    view.unmount();
    host.remove();
  }
}

async function checkHistory(project) {
  const expected = await (await fetch("/prior")).text();
  const reader = captureTeamHistoryReader(
    "reader",
    project,
    () => true,
    () => () => {},
  );
  const client = createNativeMemoryPresentation();
  try {
    const selection = await client.select(
      project,
      { kind: "local" },
      { inspectAncestors: true },
    );
    const stream = {
      reader,
      kind: "compaction",
      consumer: "reviewer",
      target: "worker",
    };
    const page = await client.history(selection, project, null, stream);
    if (
      page.retained !== Number(Boolean(expected)) ||
      (page.items[0]?.id ?? "") !== expected
    )
      throw new Error("Incorrect team history");
    const other = await client.history(selection, project, null, {
      ...stream,
      consumer: "other",
    });
    const shared = await client.history(selection, project, null);
    if (other.retained || shared.retained)
      throw new Error("History crossed scopes");
    if (expected) {
      await checkView(
        reader,
        (cursor, query) => client.history(selection, project, cursor, query),
        expected,
      );
    }
  } finally {
    await client.close();
  }
}

function Bridge() {
  useControlBridge({
    ready: true,
    tabsRef: { current: [] },
    activeTabIdRef: { current: 0 },
    activeSpaceIdRef: { current: null },
    onOpen: () => null,
  });
  return null;
}

async function register() {
  const projectPath = await (await fetch("/project")).text();
  await checkMemoryPanel({
    path: projectPath, environment: { kind: "local" }, source: "terminal:local",
  });
  if ((await (await fetch("/ssh")).text()) === "yes") await checkRemote(projectPath);
  for (const name of ["worker", "reader"]) {
    const agentToken = generateAgentToken();
    const registered = await registerLiveAgentWithControl({
      sessionId: name,
      agentName: name,
      agentToken,
      projectPath,
      role: "roles/dev.md",
      isOrchestrator: false,
      permissions: { canManageAgents: false },
      launchedAt: new Date().toISOString(),
    });
    if (!registered) throw new Error("Fixture registration failed");
    if (name === "worker") {
      beginTeamCompaction(name, () => true);
    } else {
      await checkHistory(projectPath);
      await fetch("/ready", { method: "POST", body: agentToken });
    }
  }
}

createRoot(document.getElementById("root")).render(createElement(Bridge));
register().catch(() => fetch("/failed/" + stage, { method: "POST" }));
