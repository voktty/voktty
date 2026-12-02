import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { detectProjectDefaults } from "@/modules/workspace-kit/lib/detect";

describe("project input detection conformance", () => {
  it("matches every shared conformance fixture case", () => {
    const raw = readFileSync(
      resolve(
        process.cwd(),
        "templates/workspace-kit/conformance/detection.json",
      ),
      "utf8",
    );
    const corpus = JSON.parse(raw) as {
      schema: number;
      cases: Array<{
        name: string;
        facts: Parameters<typeof detectProjectDefaults>[0];
        expected: ReturnType<typeof detectProjectDefaults>;
      }>;
    };
    expect(corpus.schema).toBe(1);
    for (const item of corpus.cases) {
      expect(detectProjectDefaults(item.facts), item.name).toEqual(
        item.expected,
      );
    }
  });
});
