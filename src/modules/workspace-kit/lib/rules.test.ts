import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { loadKitTemplate } from "@/modules/workspace-kit/lib/resources";
import {
  activateKitConfig,
  derivePolicyRules,
  detectRuleOverlaps,
  renderKitTemplateWithOptions,
} from "@/modules/workspace-kit/lib/rules";
import {
  migrateKitConfigV1ToV2,
  parseKitConfig,
} from "@/modules/workspace-kit/lib/validation";

describe("kit schema 2 policies, project-owned rules, and overlaps", () => {
  it("matches every shared conformance case in policies.json", () => {
    const raw = readFileSync(
      resolve(
        process.cwd(),
        "templates/workspace-kit/conformance/policies.json",
      ),
      "utf8",
    );
    const corpus = JSON.parse(raw) as {
      schema: number;
      derivedRules: Array<{
        name: string;
        pushPolicy: "owner" | "after-release" | "free";
        productionPolicy: string;
        ownerTitle: string;
        primaryBranch: string;
        expectedPushRule: string;
        expectedProductionRule: string;
      }>;
      overlaps: Array<{
        name: string;
        agentsMd: string;
        expected: Array<{ ruleId: string; agentsLine: number }>;
      }>;
    };
    expect(corpus.schema).toBe(1);
    for (const item of corpus.derivedRules) {
      const actual = derivePolicyRules(
        item.pushPolicy,
        item.productionPolicy,
        item.ownerTitle,
        item.primaryBranch,
      );
      expect(actual.pushRule, item.name).toBe(item.expectedPushRule);
      expect(actual.productionRule, item.name).toBe(
        item.expectedProductionRule,
      );
    }
    for (const item of corpus.overlaps) {
      const actual = detectRuleOverlaps(item.agentsMd).map((match) => ({
        ruleId: match.ruleId,
        agentsLine: match.agentsLine,
      }));
      expect(actual, item.name).toEqual(item.expected);
    }
  });

  it("migrates schema 1 to 2 preserving defaults and renders project-owned rules", async () => {
    const template = await loadKitTemplate();
    const files = renderKitTemplateWithOptions(
      template,
      {
        project_name: "Webserver",
        owner_title: "Carlos",
        primary_branch: "master",
        language: "es",
        created_at: "2026-12-02",
      },
      {
        pushPolicy: "after-release",
        productionPolicy: "delegated:deployer",
        plansDir: "PROMPTS/planes",
        rulesMode: "project-owned",
        activation: "pending",
      },
    );
    const kitText =
      files.find((file) => file.path === ".voktty/kit.json")?.text ?? "";
    const parsed = parseKitConfig(kitText);
    expect(parsed.schema).toBe(2);
    expect(parsed.activation).toBe("pending");
    expect(parsed.rules?.mode).toBe("project-owned");
    expect(activateKitConfig(kitText).activation).toBe("active");

    const schema1 = JSON.parse(kitText) as Record<string, unknown>;
    schema1.schema = 1;
    schema1.kitVersion = "1.3.0";
    (schema1.values as Record<string, unknown>).kit_version = "1.3.0";
    delete schema1.policies;
    delete schema1.plans;
    delete schema1.rules;
    delete schema1.activation;
    const upgraded = migrateKitConfigV1ToV2(JSON.stringify(schema1), "1.4.0");
    expect(upgraded.schema).toBe(2);
    expect(upgraded.kitVersion).toBe("1.4.0");
    expect(upgraded.policies?.push).toBe("owner");
    expect(upgraded.activation).toBe("active");
  });
});
