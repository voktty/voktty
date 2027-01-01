import cases from "@/../scripts/memory/retrieval-cases.json";
import corpus from "@/../templates/workspace-kit/conformance/memory-context.json";
import { createHarnessMemoryDelivery } from "@/modules/harness/lib/harnessMemoryDelivery";
import { buildMemoryContext } from "@/modules/workspace-kit/lib/context";
import { expect, it } from "vitest";

const adapters = ["codex", "claude", "agy"] as const;
const matrix = cases.flatMap(([task, path, fact], index) =>
  adapters.map((adapter) => ({ task, path, fact, adapter, index })),
);

it.each(matrix)(
  "delivers selected $task evidence across $adapter reuse and context loss",
  async ({ task, path, fact, adapter, index }) => {
    const snapshot = structuredClone(corpus.baseline);
    const cwd = snapshot.identity.canonicalRoot;
    const reads: number[] = [];
    const delivery = createHarnessMemoryDelivery({
      projectCwd: cwd,
      cwd,
      isCurrent: () => true,
      status: () => "ready",
      subscribe: () => () => {},
      bind: async () => {},
      close: async () => {},
      async read() {
        const result = await buildMemoryContext(JSON.stringify(snapshot));
        if (!result.packet) throw new Error(result.decision.reason);
        reads.push(result.packet.bytes);
        return result;
      },
    });
    const source = delivery.capture(() => {});
    const target =
      adapter === "codex"
        ? "provider"
        : { adapter, providerSessionId: "provider" };
    const send = async (context: object) => {
      const prepared = await source.prepare(context, target, () => {});
      if (!prepared) throw new Error("Missing prepared memory");
      expect(prepared.acknowledge()).toBe(true);
      return prepared.prefix;
    };

    // The test explicitly selects an excerpt, as a caller could after a query.
    const context = {};
    const selected = `.voktty/${path}\n## ${task}\n${fact}`;
    snapshot.context.text = selected;
    const first = await send(context);
    if (!first) throw new Error("Missing initial prefix");
    expect(first).toContain(JSON.stringify(snapshot.context.text));
    const size = new TextEncoder().encode(first).length;
    expect(size).toBeLessThanOrEqual(24 * 1024);
    expect(await send(context)).toBe(adapter === "agy" ? first : null);
    const resumed = {};
    expect(await send(resumed)).toBe(first);
    expect(reads).toEqual([size, size, size]);

    const [other, otherPath, otherFact] = cases[(index + 1) % cases.length];
    snapshot.context.text = `.voktty/${otherPath}\n## ${other}\n${otherFact}`;
    const updated = await send(resumed);
    expect(updated).toContain(JSON.stringify(snapshot.context.text));
    expect(updated).not.toContain(JSON.stringify(selected));
  },
);
