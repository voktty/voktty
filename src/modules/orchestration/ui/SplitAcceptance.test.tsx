// @vitest-environment happy-dom
import { invoke } from "@tauri-apps/api/core";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import {
  clearLiveAgentRegistry,
  registerLiveAgent,
} from "@/modules/teams/lib/agentRegistry";
import SplitAcceptance from "./SplitAcceptance";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/modules/i18n", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const owner = {
  sessionId: "lead",
  agentName: "lead",
  projectPath: "/team",
  agentToken: "a".repeat(32),
  role: "roles/orchestrator.md",
  launchedAt: "",
  isOrchestrator: true,
  permissions: { canManageAgents: true },
};

function fixture() {
  const node = document.createElement("div");
  const root = createRoot(node);
  const render = (scope: string) =>
    act(() =>
      root.render(
        <SplitAcceptance project="/team" sessionId="lead" scope={scope} />,
      ),
    );
  const click = () => act(() => node.querySelector("button")?.click());
  const close = () => act(() => root.unmount());
  render("first proposal");
  return { node, render, click, close };
}

afterEach(() => {
  clearLiveAgentRegistry();
  vi.resetAllMocks();
});

it("offers no consent for absent, remote or non-orchestrator registrations", () => {
  const { node, close } = fixture();
  expect(node.textContent).toBe("");
  act(() => registerLiveAgent({ ...owner, isRemote: true }));
  expect(node.textContent).toBe("");
  act(() => clearLiveAgentRegistry());
  act(() => registerLiveAgent({ ...owner, isOrchestrator: false }));
  expect(node.textContent).toBe("");
  expect(invoke).not.toHaveBeenCalled();
  close();
});

it.each(["revoke", "scope", "replace"])(
  "withdraws only the accepted review on %s",
  async (change) => {
    registerLiveAgent(owner);
    vi.mocked(invoke).mockResolvedValue("receipt");
    const { click, render, node, close } = fixture();
    expect(invoke).not.toHaveBeenCalled();
    click();
    await vi.waitFor(() =>
      expect(node.textContent).toContain("reviewSplit.accepted"),
    );
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(invoke).toHaveBeenNthCalledWith(1, "control_review_split", {
      input: {
        sessionId: "lead",
        project: "/team",
        agentToken: owner.agentToken,
        digest: expect.stringMatching(/^[a-f0-9]{64}$/),
        action: "accept",
      },
    });
    if (change === "revoke") click();
    if (change === "scope") render("second proposal");
    if (change === "replace") act(() => registerLiveAgent({ ...owner }));
    expect(node.textContent).not.toContain("reviewSplit.accepted");
    expect(invoke).toHaveBeenLastCalledWith("control_review_split", {
      input: expect.objectContaining({ action: { revoke: "receipt" } }),
    });
    close();
  },
);

it("reports native withdrawal failure without exposing the error", async () => {
  registerLiveAgent(owner);
  vi.mocked(invoke).mockResolvedValue("receipt");
  const { click, node, close } = fixture();
  click();
  await vi.waitFor(() =>
    expect(node.textContent).toContain("reviewSplit.accepted"),
  );
  vi.mocked(invoke).mockRejectedValueOnce(new Error("private diagnostic"));
  click();
  await vi.waitFor(() =>
    expect(node.querySelector("[role=alert]")?.textContent).toBe(
      "common.error",
    ),
  );
  expect(node.textContent).not.toContain("private diagnostic");
  close();
});

it("retires a late acknowledgement after cancellation", async () => {
  registerLiveAgent(owner);
  let finish!: (value: string) => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise<string>((resolve) => {
      finish = resolve;
    }),
  );
  const { click, node, close } = fixture();
  click();
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
  click();
  await act(async () => finish("late"));
  expect(node.textContent).not.toContain("reviewSplit.accepted");
  expect(invoke).toHaveBeenLastCalledWith("control_review_split", {
    input: expect.objectContaining({ action: { revoke: "late" } }),
  });
  close();
});
