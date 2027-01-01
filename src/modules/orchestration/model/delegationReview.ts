import { z } from "zod";
import type { Session } from "@/modules/harness/lib/session";
import { assessDelegation } from "./delegation";

const line = z
  .string()
  .trim()
  .min(1)
  .max(512)
  .regex(/^[^\x00-\x1f\x7f]+$/);
const path = line.refine(
  (value) =>
    value === "." ||
    (!/[:\\*?]/.test(value) &&
      value
        .split("/")
        .every(
          (part) =>
            part.trim() === part && !!part && part !== "." && part !== "..",
        )),
);
const assignment = z.strictObject({
  id: line.max(64),
  goal: line,
  owner: line.max(128).nullable(),
  model: line.max(128).nullable(),
  reads: z.array(path).max(32),
  files: z.array(path).min(1).max(32),
  dependsOn: z.array(line).max(6),
  output: line,
  check: line,
  done: line,
});
const schema = z.strictObject({
  task: line,
  revision: line,
  work: z.enum(["clear", "active", "reserved", "stale"]).nullable(),
  integrate: line,
  retain: line,
  solo: line,
  tasks: z.array(assignment).min(2).max(6),
});
export type ReviewDraft = z.infer<typeof schema>;

export function parseReview(text: string) {
  if (text.length > 16384) return null;
  try {
    const result = schema.safeParse(JSON.parse(text));
    if (!result.success) return null;
    const { tasks } = result.data;
    return new Set(tasks.map((task) => task.id)).size === tasks.length
      ? result.data
      : null;
  } catch {
    return null;
  }
}

export function reviewSource(session: Session) {
  if (session.busy || session.pendingSwitch || !session.cwd) return null;
  let index = session.blocks.length - 1;
  while (
    index >= 0 &&
    !["assistant", "user"].includes(session.blocks[index].role)
  )
    index--;
  const block = session.blocks[index];
  if (
    block?.role !== "assistant" ||
    block.streaming ||
    block.text.length > 32768
  )
    return null;
  const marker = "```voktty-proposal";
  const start = block.text.indexOf(marker);
  if (start < 0 || start !== block.text.lastIndexOf(marker)) return null;
  const match = /(?:^|\n)```voktty-proposal\r?\n([^\x60]+)\r?\n```\s*$/.exec(
    block.text,
  );
  if (!match) return null;
  return { id: block.id, text: match[1] };
}

export function reviewIdentity(
  session: Session,
  checkout: string,
  registry: string,
) {
  return JSON.stringify([
    session.cwd,
    checkout,
    session.id,
    session.providerSessionId,
    session.providerAccountId,
    session.harness,
    session.model,
    session.modelSettings,
    session.runtimeMode,
    session.networkSandbox,
    registry,
  ]);
}

export function reviewAssessment(
  draft: ReviewDraft,
  slots: number,
  live: readonly string[],
) {
  const occupied = draft.tasks.some(
    ({ owner }) => owner && live.includes(owner),
  );
  return assessDelegation({
    tasks: draft.tasks,
    work: occupied ? "active" : draft.work,
    freeSlots: slots,
    launchAvailable: false,
    costKnown: false,
  });
}

export function rejectedScope(project: string, draft: ReviewDraft) {
  return JSON.stringify([
    project,
    draft.task,
    draft.tasks
      .map((task) => JSON.stringify([task.goal, [...task.files].sort()]))
      .sort(),
  ]);
}
