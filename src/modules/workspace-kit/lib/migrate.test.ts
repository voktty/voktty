import { expect, it } from "vitest";
import corpus from "@/../templates/workspace-kit/conformance/migrate.json";
import { planLegacyMigration } from "@/modules/workspace-kit/lib/migrate";
import { checkMemoryPreservation } from "@/modules/workspace-kit/lib/check";
import {
  memoryProtectedPaths,
  snapshotMemoryProtected,
} from "@/modules/workspace-kit/lib/protected";
import type { KitPathFact } from "@/modules/workspace-kit/lib/deployment";

it.each(corpus.cases)(
  "matches conformance migration plan for $name",
  async (testCase) => {
    const plan = await planLegacyMigration(
      testCase.inputs,
      testCase.projectFiles,
      testCase.options,
    );
    expect(plan.stats.unclassifiedFiles).toBe(0);
    for (const entry of plan.entries) {
      expect(entry.destination.length).toBeGreaterThan(0);
      expect(entry.reason.length).toBeGreaterThan(0);
      expect(entry.category).toBe(
        (testCase.expectedCategories as Record<string, string>)[
          entry.sourcePath
        ],
      );
    }
    expect(plan.stats.totalSourceFiles).toBe(
      testCase.expectedStats.totalSourceFiles,
    );
    expect(plan.stats.classifiedFiles).toBe(
      testCase.expectedStats.classifiedFiles,
    );
    expect(plan.stats.assignedTIds).toBe(testCase.expectedStats.assignedTIds);
    expect(plan.stats.assignedDIds).toBe(testCase.expectedStats.assignedDIds);
    expect(plan.stats.assignedQIds).toBe(testCase.expectedStats.assignedQIds);
    expect(plan.stats.legacyReferenceCount).toBe(
      testCase.expectedStats.legacyReferenceCount,
    );
    expect(plan.planDigest).toMatch(/^[0-9a-f]{64}$/);
  },
);

it("supports external plans.dir with 340+ open plans and passes checkMemoryPreservation", async () => {
  const inputs = [
    {
      path: "planes/SEGUIMIENTO.md",
      bytes: 80,
      binary: false,
      text: "# Seguimiento\n- [T-1] Active check\n",
    },
    ...Array.from({ length: 340 }, (_, i) => ({
      path: `planes/encargos/plan-${String(i).padStart(3, "0")}.md`,
      bytes: 32,
      binary: false,
      text: `# Plan ${i}\nState: open\n`,
    })),
  ];
  const plan = await planLegacyMigration(inputs, [], {
    projectName: "Fixture",
    ownerTitle: "owner",
    language: "es",
    plansDir: "PROMPTS/planes",
    archiveAfterDays: 30,
    today: "2026-12-02",
    fromLabel: "PROMPTS",
  });
  expect(plan.stats.unclassifiedFiles).toBe(0);

  const docs = new Map<string, KitPathFact>();
  for (const file of plan.generatedFiles) {
    if (file.path.startsWith(".voktty/"))
      docs.set(file.path.slice(8), { kind: "file", text: file.text });
  }
  for (const item of inputs) {
    if (item.path !== "planes/SEGUIMIENTO.md" && item.text !== null) {
      docs.set(`PROMPTS/${item.path}`, { kind: "file", text: item.text });
    }
  }
  const protDocs = new Map<string, KitPathFact>(
    memoryProtectedPaths().map((p) => [p, { kind: "file", text: "" }]),
  );
  const prot = await snapshotMemoryProtected(protDocs, true);
  const report = await checkMemoryPreservation(
    docs,
    docs,
    prot,
    prot,
    1_796_200_000_000,
    30,
    { plansDir: "PROMPTS/planes" },
  );
  expect(report.issues).toEqual([]);
});
