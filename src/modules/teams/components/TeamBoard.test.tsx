// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamBoard } from "./TeamBoard";
import * as teamFs from "../lib/teamFs";
import * as teamHosts from "../lib/teamHosts";
import { usePreferencesStore } from "@/modules/settings/preferences";
import type { AgentRoster } from "@/modules/workspace-kit/lib/configTypes";

vi.mock("@/modules/i18n", () => {
  const t = (key: string, params?: Record<string, unknown>) => {
    if (params?.model) return `${key}: ${params.model}`;
    if (params?.name) return `${key}: ${params.name}`;
    return key;
  };
  return {
    t,
    useTranslation: () => ({ t }),
  };
});

vi.mock("../lib/rosterEditor", () => ({
  deleteAgent: vi.fn().mockResolvedValue({ ok: true }),
}));

describe("TeamBoard", () => {
  let root: ReturnType<typeof createRoot>;
  let node: HTMLDivElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    node = document.createElement("div");
    root = createRoot(node);
    usePreferencesStore.setState({ sshConnections: [] });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it("shows inherited adapters, an unspecified model and roster-wide bans", async () => {
    const roster: AgentRoster = {
      version: 1,
      defaults: { runtime: { adapter: "codex" } },
      forbiddenModels: ["blocked-*"],
      agents: [
        { name: "worker", role: "roles/dev.md", start: "on-demand" },
        {
          name: "reviewer",
          role: "roles/review.md",
          start: "on-demand",
          runtime: { adapter: "opencode", model: "Blocked-test" },
        },
      ],
    };
    vi.spyOn(teamFs, "readRoster").mockResolvedValue({ roster });
    vi.spyOn(teamFs, "readTeamState").mockResolvedValue({
      version: 1, updatedAt: "", agents: {}, $schema: "urn:voktty:team-state:1",
    });
    vi.spyOn(teamFs, "readGenericApprovals").mockResolvedValue({});
    vi.spyOn(teamHosts, "readTeamHosts").mockResolvedValue({
      version: 1, updatedAt: "", hosts: {}, $schema: "urn:voktty:team-hosts:1",
    });
    await act(async () => {
      root.render(<TeamBoard projectPath="/repo" />);
    });
    expect(node.textContent).toContain("codex");
    expect(node.textContent).toContain("opencode");
    expect(node.textContent).toContain("common.default");
    expect(node.textContent).not.toContain("claude-3-7-sonnet");
    expect(node.textContent).toContain("teams.forbiddenModel: Blocked-test");
  });

  it("displays hostUnconfigured badge and link host button for unconfigured SSH host", async () => {
    const roster: AgentRoster = {
      version: 1,
      agents: [
        {
          name: "remote-worker",
          role: "roles/worker.md",
          start: "on-demand",
          host: "ssh:gpu-cluster",
          runtime: { adapter: "claude-code", model: "claude-3-7-sonnet" },
        },
      ],
    };

    vi.spyOn(teamFs, "readRoster").mockResolvedValue({ roster });
    vi.spyOn(teamFs, "readTeamState").mockResolvedValue({
      $schema: "urn:voktty:team-state:1",
      version: 1,
      updatedAt: new Date().toISOString(),
      agents: {},
    });
    vi.spyOn(teamFs, "readGenericApprovals").mockResolvedValue({});
    vi.spyOn(teamHosts, "readTeamHosts").mockResolvedValue({
      $schema: "urn:voktty:team-hosts:1",
      version: 1,
      updatedAt: new Date().toISOString(),
      hosts: {},
    });

    await act(async () => {
      root.render(<TeamBoard projectPath="/repo" />);
    });

    // Verify card rendered
    expect(node.textContent).toContain("remote-worker");
    // Verify hostUnconfigured badge
    expect(node.textContent).toContain("teams.hostUnconfigured");
    // Verify link button
    expect(node.textContent).toContain("teams.linkHost");
  });

  it("links host to an available SSH connection", async () => {
    const roster: AgentRoster = {
      version: 1,
      agents: [
        {
          name: "remote-worker",
          role: "roles/worker.md",
          start: "on-demand",
          host: "ssh:prod",
          runtime: { adapter: "claude-code", model: "claude-3-7-sonnet" },
        },
      ],
    };

    usePreferencesStore.setState({
      sshConnections: [
        {
          id: "conn-prod-1",
          name: "Production Server",
          host: "prod.example.com",
          port: 22,
          user: "admin",
        },
      ],
    });

    vi.spyOn(teamFs, "readRoster").mockResolvedValue({ roster });
    vi.spyOn(teamFs, "readTeamState").mockResolvedValue({
      $schema: "urn:voktty:team-state:1",
      version: 1,
      updatedAt: new Date().toISOString(),
      agents: {},
    });
    vi.spyOn(teamFs, "readGenericApprovals").mockResolvedValue({});
    vi.spyOn(teamHosts, "readTeamHosts").mockResolvedValue({
      $schema: "urn:voktty:team-hosts:1",
      version: 1,
      updatedAt: new Date().toISOString(),
      hosts: {},
    });
    const saveSpy = vi.spyOn(teamHosts, "saveTeamHostMapping").mockResolvedValue(undefined);

    await act(async () => {
      root.render(<TeamBoard projectPath="/repo" />);
    });

    expect(node.textContent).toContain("remote-worker");

    // Click link host button
    const buttons = Array.from(node.querySelectorAll("button"));
    const linkBtn = buttons.find((b) => b.textContent?.includes("teams.linkHost"));
    expect(linkBtn).toBeDefined();

    await act(async () => {
      linkBtn?.click();
    });

    // Find the select dropdown
    const select = document.querySelector("select");
    expect(select).toBeDefined();

    await act(async () => {
      if (select) {
        select.value = "conn-prod-1";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      }
    });

    const input = document.querySelector('input[type="text"]') as HTMLInputElement;
    expect(input).toBeDefined();

    const changeInput = (val: string) => {
      const nativeSetter = Object.getOwnPropertyDescriptor(
        window.HTMLInputElement.prototype,
        "value",
      )?.set;
      if (nativeSetter) {
        nativeSetter.call(input, val);
      } else {
        input.value = val;
      }
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    };

    // 1. Without remote project path, save button is disabled (R1)
    const dialogButtons = Array.from(document.querySelectorAll("button"));
    const saveBtn = dialogButtons.find((b) => b.textContent?.includes("teams.saveMapping"));
    expect(saveBtn).toBeDefined();
    expect(saveBtn?.disabled).toBe(true);

    // 2. With root directory "/", save button is disabled and error is displayed (R1)
    await act(async () => {
      if (input) {
        changeInput("/");
      }
    });
    const saveBtnAfterRoot = Array.from(document.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("teams.saveMapping"),
    );
    expect(saveBtnAfterRoot?.disabled).toBe(true);
    expect(document.body.textContent).toContain("teams.remotePathRootError");

    // 3. With valid remote path, confirmation preview shows connection and remote path (R1)
    await act(async () => {
      if (input) {
        changeInput("/srv/remote-app");
      }
    });
    const saveBtnAfterValid = Array.from(document.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("teams.saveMapping"),
    );
    expect(saveBtnAfterValid?.disabled).toBe(false);
    expect(document.body.textContent).toContain("teams.previewMapping");
    expect(document.body.textContent).toContain("/srv/remote-app");

    // 4. Click save mapping button and verify call with validated remote path
    await act(async () => {
      saveBtnAfterValid?.click();
    });

    expect(saveSpy).toHaveBeenCalledWith("/repo", "prod", "conn-prod-1", "/srv/remote-app");
  });
});
