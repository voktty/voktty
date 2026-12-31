import type { TeamAgentState } from "@/modules/teams/types";

export function currentVerdict(agent: TeamAgentState | undefined) {
  const verdict = agent?.lastVerdict;
  if (
    !verdict ||
    typeof verdict.text !== "string" ||
    typeof verdict.timestamp !== "string"
  ) {
    return undefined;
  }
  const timestamp = Date.parse(verdict.timestamp);
  if (!Number.isFinite(timestamp)) return undefined;
  const start = agent?.currentTaskStartedAt;
  if (start === undefined) return verdict;
  return typeof start === "string" && timestamp >= Date.parse(start)
    ? verdict
    : undefined;
}
