import { subscribeApiMemoryTarget } from "@/modules/harness/lib/apiMemoryTarget";
import { createAiMemoryDelivery } from "@/modules/ai/lib/aiMemoryDelivery";
import { createHarnessMemoryDelivery, type HarnessMemoryTurnSource } from "@/modules/harness/lib/harnessMemoryDelivery";
import type { MemoryConversation } from "@/modules/workspace-kit/lib/memoryConversation";
import {
  createMemoryConversations,
  qualifyMemoryConversation,
} from "@/modules/workspace-kit/lib/memoryConversations";
import {
  harnessProjectEnvironmentFor,
  useHarnessProjectEnvStore,
} from "@/modules/harness/lib/harnessEnvStore";
import { supportsRemoteAgent } from "@/modules/harness/lib/harness/remoteAgents";
import type { HarnessId } from "@/modules/harness/lib/session";

export type HarnessMemorySession = MemoryConversation;

export function createHarnessMemorySessions() {
  const manager = createMemoryConversations<HarnessMemoryTurnSource>(
    (conversation, receipt, channel) => {
      if (channel === "managed-turn")
        return createHarnessMemoryDelivery(conversation, receipt);
      const delivery = createAiMemoryDelivery(conversation, receipt);
      return {
        capture(check) {
          const modelSource = delivery.capture(check);
          return {
            modelSource,
            cwd: conversation.cwd,
            assertCurrent: modelSource.assertCurrent,
            async prepare() {
              throw new Error("KIT_MEMORY_CONTEXT_UNSUPPORTED");
            },
          };
        },
      };
    },
  );
  const captures = new Map<
    object,
    {
      project: string;
      api: boolean;
      key: string;
      retired: boolean;
      session: HarnessMemorySession | null;
    }
  >();
  const environment = (project: string) =>
    harnessProjectEnvironmentFor(
      project,
      useHarnessProjectEnvStore.getState().projects,
    );
  const unsubscribeApi = subscribeApiMemoryTarget(() => {
    for (const capture of captures.values()) {
      if (!capture.api || capture.retired) continue;
      capture.retired = true;
      void capture.session?.close().catch(() => undefined);
    }
  });
  const unsubscribe = useHarnessProjectEnvStore.subscribe(() => {
    for (const capture of captures.values()) {
      if (
        !capture.retired &&
        JSON.stringify(environment(capture.project)) !== capture.key
      ) {
        capture.retired = true;
        void capture.session?.close().catch(() => undefined);
      }
    }
  });
  return {
    ...manager,
    capture(
      owner: object,
      projectCwd: string,
      cwd: string,
      isOwnerCurrent: () => boolean,
      supportsDelivery = false,
      harness?: HarnessId,
    ) {
      const selected = environment(projectCwd);
      if (selected.connecting || selected.error)
        throw Object.assign(new Error("Memory conversation cancelled"), {
          code: "cancelled",
        });
      const key = JSON.stringify(selected);
      const previous = captures.get(owner);
      if (previous && (previous.key !== key || previous.project !== projectCwd || previous.api !== (harness === "api")))
        previous.retired = true;
      const capture =
        previous && !previous.retired
          ? previous
          : {
              project: projectCwd,
              api: harness === "api",
              key,
              retired: false,
              session: null as HarnessMemorySession | null,
            };
      const session = manager.capture(
        owner,
        projectCwd,
        cwd,
        () =>
          !capture.retired &&
          isOwnerCurrent() &&
          JSON.stringify(environment(projectCwd)) === key,
        supportsDelivery &&
          (cwd.startsWith("remote://")
            ? harness !== undefined && supportsRemoteAgent(harness)
            : selected.env.kind === "local" &&
              (harness !== "api" || /^(?:\/(?![/\\])|[A-Za-z]:[/\\])/.test(cwd))),
        selected.env,
        harness === "api" ? "model-response" : "managed-turn",
      );
      capture.session = session;
      captures.set(owner, capture);
      return session;
    },
    reconcile(owners: Iterable<object>) {
      const current = new Set(owners);
      manager.reconcile(current);
      for (const owner of captures.keys())
        if (!current.has(owner)) captures.delete(owner);
    },
    dispose() {
      unsubscribe();
      unsubscribeApi();
      captures.clear();
      manager.dispose();
    },
  };
}

export const qualifyHarnessMemorySession = qualifyMemoryConversation;
