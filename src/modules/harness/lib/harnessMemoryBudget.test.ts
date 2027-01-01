import { expect, it } from "vitest";
import corpus from "@/../templates/workspace-kit/conformance/memory-context.json";
import { createHarnessMemoryDelivery } from "@/modules/harness/lib/harnessMemoryDelivery";
import {
  buildMemoryContext,
  instructionFingerprint,
} from "@/modules/workspace-kit/lib/context";
import { memoryProjectKey } from "@/modules/workspace-kit/lib/identity";

const cwd = `/work/project${"/directory".repeat(110)}`;

async function largeSnapshot() {
  const input = structuredClone(corpus.baseline);
  input.identity.canonicalRoot = cwd;
  const key = await memoryProjectKey(JSON.stringify(input.identity));
  input.use.projectKey = key;
  input.use.session.projectKey = key;
  input.use.trust.projectKey = key;
  const role = ".voktty/team/roles/developer.md";
  const instructions = { ...input.instructions, role };
  for (const file of instructions.files) {
    if (file.path === ".voktty/INIT.md") file.fact.text = "a".repeat(12286);
    if (file.path === role) file.fact.text = "b".repeat(4094);
  }
  const { digest } = await instructionFingerprint(JSON.stringify(instructions));
  input.use.instructionDigest = digest;
  input.use.trust.instructionDigest = digest;
  input.project.text = '漢"'.repeat(4096);
  input.context.text = "x".repeat(4096);
  return JSON.stringify({ ...input, instructions });
}

it.each(["codex", "claude", "agy"] as const)(
  "accounts for UTF-8 packet reads and prefixes across %s resume",
  async (adapter) => {
    const snapshot = await largeSnapshot();
    const reads: number[] = [];
    const prefixes: number[] = [];
    const bytes = (text: string) => new TextEncoder().encode(text).length;
    const delivery = createHarnessMemoryDelivery({
      projectCwd: cwd,
      cwd,
      isCurrent: () => true,
      status: () => "ready",
      subscribe: () => () => {},
      bind: async () => {},
      close: async () => {},
      async read() {
        const result = await buildMemoryContext(snapshot);
        if (!result.packet) throw new Error(result.decision.reason);
        expect(result.packet.bytes).toBe(bytes(result.packet.text));
        expect(result.packet.bytes).toBeLessThanOrEqual(24 * 1024);
        reads.push(result.packet.bytes);
        return result;
      },
    });
    const target =
      adapter === "codex"
        ? "provider"
        : { adapter, providerSessionId: "provider" };
    for (const context of [{}, {}]) {
      const source = delivery.capture(() => {});
      for (let turn = 0; turn < 2; turn++) {
        const prepared = await source.prepare(context, target, () => {});
        expect(prepared?.acknowledge()).toBe(true);
        prefixes.push(bytes(prepared?.prefix ?? ""));
      }
    }
    const size = 24 * 1024;
    expect(reads).toEqual([size, size, size, size]);
    const repeat = adapter === "agy" ? size : 0;
    expect(prefixes).toEqual([size, repeat, size, repeat]);
  },
);
