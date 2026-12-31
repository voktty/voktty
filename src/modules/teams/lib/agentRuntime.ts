import type {
  AgentDefinition,
  AgentRoster,
} from "@/modules/workspace-kit/lib/configTypes";

export function rosterAdapter(agent: AgentDefinition, roster?: AgentRoster | null) {
  return agent.runtime?.adapter ?? roster?.defaults?.runtime?.adapter ?? "claude-code";
}

export function resolveAgentModel(
  agent: AgentDefinition,
  roster?: AgentRoster | null,
  overrideModel?: string,
): string | undefined {
  return overrideModel || agent.runtime?.model || roster?.defaults?.runtime?.model || undefined;
}
