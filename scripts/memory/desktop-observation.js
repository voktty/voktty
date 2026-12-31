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
register().catch(() => fetch("/failed", { method: "POST" }));
