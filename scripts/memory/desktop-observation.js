import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { useControlBridge } from "@/modules/control/useControlBridge";
import {
  generateAgentToken,
  registerLiveAgentWithControl,
} from "@/modules/teams/lib/agentRegistry";
import { beginTeamCompaction } from "@/modules/teams/lib/runtimeObservation";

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
      await fetch("/ready", { method: "POST", body: agentToken });
    }
  }
}

createRoot(document.getElementById("root")).render(createElement(Bridge));
register().catch(() => fetch("/failed", { method: "POST" }));
