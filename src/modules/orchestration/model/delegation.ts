import type { ProposedTask } from "./orchestrationPlan";

type Deliverable = {
  readonly id: ProposedTask["id"];
  /** Canonical project-relative comparison keys, with "." for the entire project. */
  readonly files: readonly string[];
  readonly dependsOn: readonly string[];
};

export type DelegationEvidence = {
  tasks: readonly Deliverable[];
  /** Current work or reservations relevant to this scope only. */
  work: "clear" | "active" | "reserved" | "stale" | null;
  decision?: string;
  freeSlots: number | null;
  launchAvailable: boolean;
  costKnown: boolean;
};

function validGraph(tasks: readonly Deliverable[]) {
  const remaining = new Set(tasks.map((task) => task.id));
  if (remaining.size !== tasks.length || !tasks.length || tasks.length > 40)
    return false;
  for (const task of tasks) {
    if (
      !task.id.trim() ||
      !task.files.length ||
      task.files.some(
        (key) =>
          key !== "." &&
          (!key.trim() ||
            key.includes("\\") ||
            key
              .split("/")
              .some((part) => !part || part === "." || part === "..")),
      ) ||
      task.dependsOn.some((id) => !remaining.has(id))
    )
      return false;
  }
  while (remaining.size) {
    const before = remaining.size;
    for (const task of tasks) {
      if (task.dependsOn.every((id) => !remaining.has(id)))
        remaining.delete(task.id);
    }
    if (before === remaining.size) return false;
  }
  return true;
}

function sharedScope(left: Deliverable, right: Deliverable) {
  return left.files.some((a) =>
    right.files.some(
      (b) =>
        a === "." ||
        b === "." ||
        a === b ||
        a.startsWith(`${b}/`) ||
        b.startsWith(`${a}/`),
    ),
  );
}

export function assessDelegation(evidence: DelegationEvidence) {
  const { tasks, work, freeSlots } = evidence;
  if (work !== "clear")
    return { action: "recover", reason: work ?? "unknown-work" } as const;
  const question = evidence.decision?.trim();
  if (question) return { action: "ask", reason: "decision", question } as const;
  if (
    !validGraph(tasks) ||
    (freeSlots !== null && (!Number.isSafeInteger(freeSlots) || freeSlots < 0))
  )
    return { action: "recover", reason: "invalid-evidence" } as const;
  if (tasks.length === 1)
    return { action: "solo", reason: "single-task" } as const;

  const ready = tasks.filter((task) => !task.dependsOn.length);
  for (const [index, left] of ready.entries()) {
    for (const right of ready.slice(index + 1)) {
      if (sharedScope(left, right)) continue;
      const limits = [];
      if (!evidence.launchAvailable) limits.push("launch-unavailable");
      if (freeSlots === null) limits.push("unknown-capacity");
      else if (!freeSlots) limits.push("no-slots");
      if (!evidence.costKnown) limits.push("unknown-cost");
      return {
        action: "propose",
        reason: "independent",
        pair: [left.id, right.id],
        limits,
      } as const;
    }
  }
  return {
    action: "solo",
    reason: ready.length < 2 ? "sequential" : "shared-scope",
  } as const;
}
