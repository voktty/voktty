import { expect, it, vi } from "vitest";
import { createHarnessMemorySessions } from "@/modules/harness/lib/harnessMemorySessions";
import { sameHarnessPreparationContext } from "@/modules/harness/lib/harnessSessionEngineState";
import { createMemoryConversations } from "@/modules/workspace-kit/lib/memoryConversations";
import { createAiMemoryDelivery } from "@/modules/ai/lib/aiMemoryDelivery";
import type { MemoryConversation } from "@/modules/workspace-kit/lib/memoryConversation";
import { usePreferencesStore } from "@/modules/settings/preferences";
import { apiAdapter, forgetApiSession } from "./apiAdapter";
import { registerHarness, sendHarnessTurn } from "./registry";

const run = vi.hoisted(() => vi.fn());
vi.mock("./apiAgentLoop", () => ({ runApiAgentLoop: run }));
vi.mock("@/modules/ai/lib/keyring", () => ({
  getAllKeys: async () => ({ deepseek: "fixture" }),
  getCustomEndpointKey: async () => null,
}));
vi.mock("@/modules/ai/lib/agent", () => ({
  buildConfiguredLanguageModel: () => ({}),
  buildStableSystem: () => "system",
}));
vi.mock("./apiTools", () => ({
  localApiToolTarget: (root: string) => ({
    root,
    workspace: { kind: "local" },
    shell: true,
  }),
  apiToolContext: () => null,
  forgetApiTools: async () => {},
}));

function fixture(model: string) {
  registerHarness(apiAdapter);
  usePreferencesStore.setState({
    ollamaModelId: "fixture",
    customEndpoints: [],
  });
  run.mockReset().mockResolvedValue([{ role: "assistant", content: "answer" }]);
  const receipt = vi.fn();
  let active = true;
  const conversation: MemoryConversation = {
    projectCwd: "/project",
    cwd: "/project",
    status: () => "ready",
    isCurrent: () => active,
    subscribe: () => () => {},
    bind: async () => {},
    close: async () => {},
    read: async () => ({
      schema: 1,
      decision: {
        schema: 1,
        policy: "manual",
        contextAllowed: true,
        captureAllowed: false,
        reason: "KIT_MEMORY_READY",
      },
      packet: {
        schema: 1,
        text: "memory",
        bytes: 6,
        digest: "c".repeat(64),
        instructionDigest: "b".repeat(64),
        projectKey: "a".repeat(64),
        contentState: "available",
      },
    }),
  };
  const modelSource = createAiMemoryDelivery(conversation, receipt).capture(
    () => {},
  );
  const projectMemory = {
    cwd: conversation.cwd,
    assertCurrent: modelSource.assertCurrent,
    modelSource,
    prepare: async () => {
      throw new Error("managed input");
    },
  };
  const input = {
    harness: "api" as const,
    sessionId: crypto.randomUUID(),
    cwd: conversation.cwd,
    model,
    runtimeMode: "supervised" as const,
    text: "continue",
    onEvent: () => {},
    projectMemory,
  };
  return {
    input,
    receipt,
    retire: () => {
      active = false;
    },
  };
}

it.each(["apikey:ollama:ollama-local", "apikey:deepseek:deepseek-flash"])(
  "delivers %s only in the current user message",
  async (model) => {
    const { input, receipt } = fixture(model);
    await sendHarnessTurn(input);
    expect(run.mock.calls[0][0]).toMatchObject({
      system: "system",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: "memory" },
            { type: "text", text: "continue" },
          ],
        },
      ],
      showApprovals: true,
    });
    expect(receipt).toHaveBeenCalledOnce();
    await sendHarnessTurn({ ...input, projectMemory: undefined });
    expect(run.mock.calls[1][0].messages).toEqual([
      { role: "user", content: "continue" },
      { role: "assistant", content: "answer" },
      { role: "user", content: "continue" },
    ]);
    await forgetApiSession(input.sessionId);
  },
);

it("refuses a missing endpoint and another root before sending memory", async () => {
  const { input, receipt } = fixture("api:missing:model");
  await expect(sendHarnessTurn(input)).rejects.toThrow(
    "KIT_MEMORY_MODEL_UNSUPPORTED",
  );
  await expect(sendHarnessTurn({ ...input, cwd: "/other" })).rejects.toThrow(
    "cancelled",
  );
  expect(run).not.toHaveBeenCalled();
  expect(receipt).not.toHaveBeenCalled();
  await forgetApiSession(input.sessionId);
});

it("does not turn a remote environment into a local model source", () => {
  const conversations = createMemoryConversations();
  for (const env of [
    { kind: "wsl", distro: "fixture" },
    {
      kind: "docker",
      connection: { containerId: "1", containerName: "test", image: "fixture" },
    },
  ] as const) {
    expect(() =>
      conversations.capture({}, "/project", "/project", () => true, true, env),
    ).toThrow("cancelled");
  }
  conversations.dispose();
  const manager = createHarnessMemorySessions();
  for (const root of ["//server/share", "\\\\server\\share", "~", "relative"]) {
    const scope = manager.capture({}, root, root, () => true, true, "api");
    expect(scope.delivery?.getSnapshot().supported).toBe(false);
  }
  manager.dispose();
});

it("requires a fresh owner after switching API models", () => {
  const session = {
    id: "test",
    title: "",
    cwd: "/project",
    model: "api:one",
    harness: "api" as const,
    runtimeMode: "supervised" as const,
    modelSettings: {},
    blocks: [],
  };
  expect(
    sameHarnessPreparationContext(session, { ...session, model: "api:two" }),
  ).toBe(false);
});

it("does not acknowledge errors or retired turns", async () => {
  const { input, receipt, retire } = fixture("apikey:ollama:ollama-local");
  run.mockRejectedValueOnce(new Error("offline"));
  await expect(sendHarnessTurn(input)).rejects.toThrow("offline");
  run.mockImplementationOnce(async () => {
    retire();
    return [{ role: "assistant", content: "late" }];
  });
  await sendHarnessTurn(input);
  expect(receipt).not.toHaveBeenCalled();
  await forgetApiSession(input.sessionId);
});
