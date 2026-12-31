const kinds = ["branch", "tracking", "log", "handoff"] as const;
export const teamKinds = [
  "approval",
  "messages",
  "verdict",
  "resolved",
  "compaction",
  "test",
] as const;
export type TeamKind = (typeof teamKinds)[number];
export type TeamStream = {
  reader: import("@/modules/teams/lib/agentRegistry").TeamHistoryReader;
  kind: TeamKind;
  target: string;
  consumer: string;
};
export type HistoryRead = (
  cursor: string | null,
  stream?: TeamStream,
) => Promise<HistoryPage>;
type Observation = {
  id: string;
  sequence: number;
  observedAt: number;
  kind: (typeof kinds)[number] | TeamKind;
};
export type HistoryPage = {
  items: Observation[];
  cursor: string | null;
  retained: number;
  discarded: number;
};

function invalid(): never {
  throw new Error("Invalid memory history page");
}

export function checkOlderPage(current: HistoryPage, next: HistoryPage) {
  const last = current.items[current.items.length - 1];
  if (
    !last ||
    !current.cursor ||
    (next.cursor && next.cursor.slice(0, 64) !== current.cursor.slice(0, 64)) ||
    next.items.some(
      (item) =>
        item.sequence >= last.sequence ||
        current.items.some((previous) => previous.id === item.id),
    )
  )
    invalid();
}

function count(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

export function parseHistoryPage(value: unknown, kind?: TeamKind): HistoryPage {
  if (!value || typeof value !== "object") invalid();
  const page = value as Record<string, unknown>;
  if (
    page.schema !== 1 ||
    page.history !== true ||
    page.scope !== (kind ? `team-${kind}` : "worktree") ||
    !count(page.retained) ||
    page.retained > 4096 ||
    !count(page.discarded) ||
    !Array.isArray(page.items) ||
    page.items.length > Math.min(8, page.retained)
  )
    invalid();
  const seen = new Set<string>();
  let previous = Infinity;
  const items = page.items.map((row: Observation) => {
    if (
      !row ||
      (kind ? row.kind !== kind : !kinds.some((item) => item === row.kind)) ||
      typeof row.id !== "string" ||
      !/^[a-f0-9]{64}$/i.test(row.id) ||
      seen.has(row.id) ||
      !count(row.sequence) ||
      row.sequence === 0 ||
      row.sequence >= previous ||
      !count(row.observedAt) ||
      row.observedAt > 8640000000000
    )
      invalid();
    seen.add(row.id);
    previous = row.sequence;
    return {
      kind: row.kind,
      id: row.id,
      observedAt: row.observedAt,
      sequence: row.sequence,
    };
  });
  const last = items[items.length - 1];
  if (
    page.cursor !== null &&
    (typeof page.cursor !== "string" ||
      !last ||
      !/^[a-f0-9]{64}:/i.test(page.cursor) ||
      page.cursor.slice(64) !== `:${last.sequence}:${last.id}`)
  )
    invalid();
  return {
    items,
    cursor: page.cursor,
    retained: page.retained,
    discarded: page.discarded,
  };
}
