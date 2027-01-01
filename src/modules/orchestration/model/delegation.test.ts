import { describe, expect, it } from "vitest";
import { assessDelegation, type DelegationEvidence } from "./delegation";

const ui = { id: "ui", files: ["src/ui"], dependsOn: [] };
const parser = { id: "parser", files: ["src/parser"], dependsOn: [] };
const base: DelegationEvidence = {
  tasks: [ui, parser],
  work: "clear",
  freeSlots: 1,
  launchAvailable: true,
  costKnown: true,
};

describe("delegation assessment", () => {
  it.each([
    ["A1", { tasks: [ui] }, "solo", "single-task"],
    ["A2", {}, "propose", "independent"],
    [
      "A3",
      { tasks: [ui, { ...parser, files: ["src/ui/view"] }] },
      "solo",
      "shared-scope",
    ],
    [
      "A3",
      { tasks: [ui, { ...parser, dependsOn: ["ui"] }] },
      "solo",
      "sequential",
    ],
    ["A4", { work: "active" }, "recover", "active"],
    ["A4", { work: "reserved" }, "recover", "reserved"],
    ["A5", { decision: "Which target?" }, "ask", "decision"],
    ["missing", { work: null }, "recover", "unknown-work"],
    ["stale", { work: "stale" }, "recover", "stale"],
    ["duplicate", { tasks: [ui, ui] }, "recover", "invalid-evidence"],
    [
      "cycle",
      { tasks: [{ ...ui, dependsOn: ["ui"] }, parser] },
      "recover",
      "invalid-evidence",
    ],
    ["capacity", { freeSlots: -1 }, "recover", "invalid-evidence"],
  ] as const)("%s returns %s", (_, changes, action, reason) => {
    const evidence = { ...base, ...changes };
    const result = assessDelegation(evidence);
    expect(result).toMatchObject({ action, reason });
    expect(assessDelegation(evidence)).toEqual(result);
  });

  it("A5 carries only the unresolved decision", () => {
    expect(assessDelegation({ ...base, decision: " Which target? " })).toEqual({
      action: "ask",
      reason: "decision",
      question: "Which target?",
    });
  });

  it("A6 preserves the opportunity and reports every limit", () => {
    expect(
      assessDelegation({
        ...base,
        freeSlots: 0,
        launchAvailable: false,
        costKnown: false,
      }),
    ).toEqual({
      action: "propose",
      reason: "independent",
      pair: ["ui", "parser"],
      limits: ["launch-unavailable", "no-slots", "unknown-cost"],
    });
  });
});
