import type { TeamAgentState } from "@/modules/teams/types";

export function requiresAssignmentReview(
  saved: TeamAgentState | undefined,
  liveSessionId: string | undefined,
): boolean {
  if (!saved) return false;
  if (saved.status === "quota_paused") return true;
  return (
    !!saved.sessionId &&
    saved.sessionId !== liveSessionId &&
    ["working", "waiting_approval", "awaiting_owner"].includes(saved.status)
  );
}
