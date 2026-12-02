import { describe, expect, it } from "vitest";
import {
  acquireResourceSlots,
  checkReservationConflict,
  normalizeReservationPath,
  parseMailboxNote,
  parseWorkReservation,
  pathsOverlap,
  type WorkReservation,
} from "./coordination";

describe("workspace-kit coordination", () => {
  it("normalizes reservation paths and strips leading slashes or dots", () => {
    expect(normalizeReservationPath("src/editor/")).toBe("src/editor");
    expect(normalizeReservationPath("./src/editor/retry.ts")).toBe(
      "src/editor/retry.ts",
    );
    expect(normalizeReservationPath("src\\editor\\retry.ts")).toBe(
      "src/editor/retry.ts",
    );
    expect(normalizeReservationPath("")).toBeNull();
    expect(normalizeReservationPath("../sneaky")).toBeNull();
    expect(normalizeReservationPath("src/../sneaky")).toBeNull();
  });

  it("detects path overlaps for nested directories and files", () => {
    expect(pathsOverlap("src/editor/", "src/editor/retry.ts")).toBe(true);
    expect(pathsOverlap("src/editor", "src/editor/retry.ts")).toBe(true);
    expect(pathsOverlap("src/editor/retry.ts", "src/editor/")).toBe(true);
    expect(pathsOverlap("src/", "src/editor/")).toBe(true);
    expect(pathsOverlap("src/editor/retry.ts", "src/editor/retry.ts")).toBe(
      true,
    );

    // Disjoint
    expect(pathsOverlap("src/editor/", "src/search/")).toBe(false);
    expect(pathsOverlap("src/editor_extra", "src/editor/")).toBe(false);
    expect(pathsOverlap("docs/", "src/")).toBe(false);
  });

  it("detects reservation conflicts on overlapping paths and shared resources", () => {
    const existing: WorkReservation[] = [
      {
        agent: "developer-a",
        owner: "owner-a-1",
        task: "T-1: edit editor",
        paths: ["src/editor/"],
        resources: ["memory"],
        updatedAt: "2030-01-01T12:00:00Z",
      },
    ];

    // Conflict on child path
    const candPath: WorkReservation = {
      agent: "developer-b",
      owner: "owner-b-1",
      task: "T-2: edit retry",
      paths: ["src/editor/retry.ts"],
      resources: [],
      updatedAt: "2030-01-01T12:05:00Z",
    };
    const conflictPath = checkReservationConflict(existing, candPath);
    expect(conflictPath).toEqual({
      type: "path",
      existingPath: "src/editor/",
      candidatePath: "src/editor/retry.ts",
      holderAgent: "developer-a",
      holderOwner: "owner-a-1",
    });

    // Conflict on shared resource "memory"
    const candRes: WorkReservation = {
      agent: "developer-c",
      owner: "owner-c-1",
      task: "T-3: docs",
      paths: ["docs/"],
      resources: ["memory"],
      updatedAt: "2030-01-01T12:06:00Z",
    };
    const conflictRes = checkReservationConflict(existing, candRes);
    expect(conflictRes).toEqual({
      type: "resource",
      resource: "memory",
      holderAgent: "developer-a",
      holderOwner: "owner-a-1",
    });

    // Disjoint succeeds
    const candFree: WorkReservation = {
      agent: "developer-b",
      owner: "owner-b-1",
      task: "T-4: search",
      paths: ["src/search/"],
      resources: [],
      updatedAt: "2030-01-01T12:10:00Z",
    };
    expect(checkReservationConflict(existing, candFree)).toBeNull();

    // Same owner updating does not conflict with themselves
    const candSelf: WorkReservation = {
      agent: "developer-a",
      owner: "owner-a-1",
      task: "T-1: edit more",
      paths: ["src/editor/", "src/editor/extra/"],
      resources: ["memory"],
      updatedAt: "2030-01-01T12:15:00Z",
    };
    expect(checkReservationConflict(existing, candSelf)).toBeNull();
  });

  it("parses and validates reservation JSON matching MESSAGING.md format", () => {
    const json = JSON.stringify({
      agent: "developer-a",
      owner: "developer-a-session-20300101T120000Z-claim-1",
      task: "T-2: editor retry",
      paths: ["src/editor/"],
      resources: [],
      updatedAt: "2030-01-01T12:00:00Z",
    });
    const parsed = parseWorkReservation(json);
    expect(parsed.agent).toBe("developer-a");
    expect(parsed.paths).toEqual(["src/editor/"]);

    // Invalid timestamp rejected
    expect(() =>
      parseWorkReservation(
        JSON.stringify({
          agent: "dev",
          owner: "owner",
          task: "task",
          paths: ["src/"],
          resources: [],
          updatedAt: "not-a-timestamp",
        }),
      ),
    ).toThrow();
  });

  it("parses and validates mailbox notes", () => {
    const json = JSON.stringify({
      from: "developer-a",
      to: "developer-b",
      kind: "verdict",
      text: "Verdict: T-2 passes on abc1234. Review src/editor/retry.ts",
      sentAt: "2030-01-01T12:00:00Z",
    });
    const note = parseMailboxNote(json);
    expect(note.from).toBe("developer-a");
    expect(note.to).toBe("developer-b");
    expect(note.kind).toBe("verdict");

    // Invalid kind rejected
    expect(() =>
      parseMailboxNote(
        JSON.stringify({
          from: "a",
          to: "b",
          kind: "invalid-kind",
          text: "hello",
          sentAt: "2030-01-01T12:00:00Z",
        }),
      ),
    ).toThrow();
  });

  it("handles multi-slot resource acquisition and reports exhaustion reasons", () => {
    const policies = [{ name: "browser", slots: 2, minFreeMemGb: 4 }];
    const existing: WorkReservation[] = [];

    const res1 = acquireResourceSlots(
      existing,
      {
        agent: "panel-crm",
        owner: "owner-1",
        task: "T-10: ui suite",
        paths: ["panel/"],
        resources: ["browser"],
        updatedAt: "2030-01-01T12:00:00Z",
      },
      policies,
      8,
    );
    expect(res1.ok).toBe(true);
    if (!res1.ok) return;
    expect(res1.assignments[0].slot).toBe(1);
    existing.push(res1.reservation);

    const res2 = acquireResourceSlots(
      existing,
      {
        agent: "web",
        owner: "owner-2",
        task: "T-11: landing check",
        paths: ["servicios/web/"],
        resources: ["browser"],
        updatedAt: "2030-01-01T12:01:00Z",
      },
      policies,
      6,
    );
    expect(res2.ok).toBe(true);
    if (!res2.ok) return;
    expect(res2.assignments[0].slot).toBe(2);
    existing.push(res2.reservation);

    const res3 = acquireResourceSlots(
      existing,
      {
        agent: "nodo",
        owner: "owner-3",
        task: "T-12: extra browser",
        paths: ["core/"],
        resources: ["browser"],
        updatedAt: "2030-01-01T12:02:00Z",
      },
      policies,
      6,
    );
    expect(res3.ok).toBe(false);
    if (res3.ok) return;
    expect(res3.conflict.kind).toBe("resource");
    if (res3.conflict.kind === "resource") {
      expect(res3.conflict.slotsTotal).toBe(2);
      expect(res3.conflict.occupiedSlots).toEqual([1, 2]);
      expect(res3.conflict.holders).toEqual(["panel-crm", "web"]);
      expect(res3.conflict.reason).toContain("slot 1: panel-crm");
      expect(res3.conflict.reason).toContain("slot 2: web");
    }
  });
});
