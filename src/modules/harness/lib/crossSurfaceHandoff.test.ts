import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, it } from "vitest";
import { createHarnessMemoryDelivery } from "@/modules/harness/lib/harnessMemoryDelivery";
import {
  handoffSummary,
  latestHandoffs,
} from "@/modules/workspace-kit/lib/handoffSummary";
import { parseHandoffReply } from "@/modules/workspace-kit/lib/memoryHandoff";

const cli = process.env.VOKTTY_TEST_CLI;

it.skipIf(!cli)(
  "recovers a CLI handoff in Browse and isolates simulated adapter receipts",
  async () => {
    if (!cli) throw new Error("Missing test CLI");
    const cwd = mkdtempSync(join(tmpdir(), "voktty-handoff-"));
    try {
      const verdict = readFileSync(
        "scripts/memory/blocked-verdict.json",
        "utf8",
      );
      const memory = (...args: string[]) =>
        JSON.parse(
          execFileSync(resolve(cli), ["memory", ...args, "--json"], {
            cwd,
            env: { PATH: process.env.PATH, HOME: cwd },
            input: args[0] === "finish" ? verdict : undefined,
            encoding: "utf8",
            timeout: 5000,
          }),
        ).result;
      memory("init");
      const plan = memory("finish", "--preview");
      const saved = memory("finish", "--accept-review", plan.review);
      const { path, text } = parseHandoffReply(
        { ...saved, receipt: null },
        { kind: "preview", verdict },
      );
      const document = {
        path,
        fact: { kind: "file", text: readFileSync(join(cwd, path), "utf8") },
      } as const;
      expect(document.fact.text).toBe(text);
      expect(latestHandoffs([document], "t-42")).toEqual([document]);
      const summary = handoffSummary(document, [document]);
      if (!summary) throw new Error("Missing handoff summary");
      expect(summary.fields).toContain("- state: blocked");
      expect(summary.fields).toContain("- next: release lock and verify");
      expect(summary.reference).toBeUndefined();
      expect(existsSync(join(cwd, ".opencode"))).toBe(false);

      // Simulate explicit selection of the summary, independent of automatic context policy.
      const selected = summary.fields.join("\n");
      const delivery = createHarnessMemoryDelivery({
        projectCwd: cwd,
        cwd,
        isCurrent: () => true,
        status: () => "ready",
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
            projectKey: "a".repeat(64),
            instructionDigest: "b".repeat(64),
            digest: createHash("sha256").update(selected).digest("hex"),
            bytes: Buffer.byteLength(selected),
            text: selected,
            contentState: "available",
          },
        }),
      });
      const source = delivery.capture(() => {});
      const context = {};
      for (const adapter of ["codex", "claude"] as const) {
        const target =
          adapter === "codex"
            ? "session"
            : { adapter, providerSessionId: "session" };
        const prepare = () => source.prepare(context, target, () => {});
        const turn = await prepare();
        expect(turn?.prefix).toBe(selected);
        expect(turn?.acknowledge()).toBe(true);
        expect(delivery.receipt()?.adapter).toBe(adapter);
        const retry = await prepare();
        expect(retry?.prefix).toBeNull();
        expect(retry?.acknowledge()).toBe(true);
      }
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  },
  20000,
);
