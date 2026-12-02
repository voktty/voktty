import type { AgentRoster } from "@/modules/workspace-kit/lib/configTypes";

export const ORCHESTRATOR_ROLE = "roles/orchestrator.md";

export function isOrchestratorRole(role?: string): boolean {
  return role === ORCHESTRATOR_ROLE;
}

/**
 * Checks whether a requested model identifier is forbidden according to team policies.
 *
 * Evaluation rules (case-insensitive, evaluated fail-closed):
 * 1. Global wildcard: "*" forbids all models.
 * 2. Wildcard pattern: patterns containing "*" (e.g. "gpt-4*") are converted to regex matching
 *    the entire model identifier.
 * 3. Exact and substring match: "haiku" matches exact "haiku" or any substring (e.g. "claude-3-haiku-20240307").
 *    Substring matching is intentional to prevent policy bypasses via provider-specific version suffixes.
 */
export function isModelForbidden(
  model: string,
  forbiddenOrRoster?:
    | readonly string[]
    | string[]
    | {
        forbiddenModels?: readonly string[] | string[];
        policies?: { forbiddenModels?: readonly string[] | string[] };
      },
): boolean {
  if (!model || !forbiddenOrRoster) return false;
  const forbiddenModels = Array.isArray(forbiddenOrRoster)
    ? forbiddenOrRoster
    : [
        ...("forbiddenModels" in forbiddenOrRoster && forbiddenOrRoster.forbiddenModels
          ? forbiddenOrRoster.forbiddenModels
          : []),
        ...("policies" in forbiddenOrRoster &&
        forbiddenOrRoster.policies?.forbiddenModels
          ? forbiddenOrRoster.policies.forbiddenModels
          : []),
      ];
  if (forbiddenModels.length === 0) return false;
  const m = model.toLowerCase();
  return forbiddenModels.some((pattern) => {
    const p = pattern.toLowerCase();
    if (p === "*") return true;
    if (p.includes("*")) {
      const regex = new RegExp(
        `^${p.replace(/[-\/\\^$+?.()|[\]{}]/g, "\\$&").replace(/\*/g, ".*")}$`,
      );
      return regex.test(m);
    }
    return m === p || m.includes(p);
  });
}

export const VALID_ADAPTERS = new Set([
  "antigravity",
  "claude",
  "claude-code",
  "codex",
  "cursor",
  "gemini",
  "generic",
  "grok",
  "hermes",
  "opencode",
  "pi",
]);

export const VALID_EFFORTS = new Set(["low", "medium", "high", "xhigh", "max"]);

export function isValidHost(host: unknown): boolean {
  if (host === undefined || host === "local") return true;
  if (typeof host !== "string") return false;
  if (!host.startsWith("ssh:")) return false;
  const name = host.slice(4).trim();
  if (name.length === 0 || name === "." || name === ".." || name.includes("..")) {
    return false;
  }
  return /^[a-zA-Z0-9_.-]+$/.test(name);
}

function normalizeKey(path: string): string {
  return path
    .replace(/\\/g, "/")
    .replace(/\/+$/, "")
    .split("/")
    .filter((part) => part && part !== ".")
    .join("/")
    .toLowerCase();
}

function pathsOverlap(a: string, b: string): boolean {
  if (!a || !b) return false;
  if (a === b) return true;
  return a.startsWith(`${b}/`) || b.startsWith(`${a}/`);
}

export function validateRoster(raw: string): {
  roster: AgentRoster | null;
  error?: string;
} {
  let doc: unknown;
  try {
    doc = JSON.parse(raw);
  } catch (err) {
    return {
      roster: null,
      error: `Invalid JSON: ${err instanceof Error ? err.message : String(err)}`,
    };
  }

  if (!doc || typeof doc !== "object" || Array.isArray(doc)) {
    return { roster: null, error: "Roster must be a JSON object" };
  }

  const obj = doc as Record<string, unknown>;
  if (obj.version !== 1) {
    return { roster: null, error: "Field 'version': expected 1" };
  }

  if (!Array.isArray(obj.agents)) {
    return { roster: null, error: "Field 'agents': must be an array" };
  }

  const defaultAdapter =
    obj.defaults &&
    typeof obj.defaults === "object" &&
    "runtime" in obj.defaults &&
    obj.defaults.runtime &&
    typeof obj.defaults.runtime === "object" &&
    "adapter" in obj.defaults.runtime &&
    typeof (obj.defaults.runtime as Record<string, unknown>).adapter === "string"
      ? ((obj.defaults.runtime as Record<string, unknown>).adapter as string)
      : undefined;

  if (obj.defaults && typeof obj.defaults === "object") {
    const defRuntime = (obj.defaults as Record<string, unknown>).runtime;
    if (defRuntime && typeof defRuntime === "object") {
      const defEffort = (defRuntime as Record<string, unknown>).effort;
      if (
        defEffort !== undefined &&
        (typeof defEffort !== "string" || !VALID_EFFORTS.has(defEffort))
      ) {
        return {
          roster: null,
          error:
            "Field 'defaults.runtime.effort': must be one of low, medium, high, xhigh, max",
        };
      }
    }
    const defHost = (obj.defaults as Record<string, unknown>).host;
    if (defHost !== undefined && !isValidHost(defHost)) {
      return {
        roster: null,
        error: "Field 'defaults.host': must be 'local' or 'ssh:<connection_name>'",
      };
    }
    const defPerms = (obj.defaults as Record<string, unknown>).permissions;
    if (defPerms !== undefined) {
      if (!defPerms || typeof defPerms !== "object" || Array.isArray(defPerms)) {
        return {
          roster: null,
          error: "Field 'defaults.permissions': must be an object",
        };
      }
      const p = defPerms as Record<string, unknown>;
      if (
        p.mode !== undefined &&
        p.mode !== "supervised" &&
        p.mode !== "automatic"
      ) {
        return {
          roster: null,
          error: "Field 'defaults.permissions.mode': must be 'supervised' or 'automatic'",
        };
      }
      if (p.canOpenAgents !== undefined && typeof p.canOpenAgents !== "boolean") {
        return {
          roster: null,
          error: "Field 'defaults.permissions.canOpenAgents': must be a boolean",
        };
      }
    }
  }

  if (obj.forbiddenModels !== undefined) {
    if (
      !Array.isArray(obj.forbiddenModels) ||
      obj.forbiddenModels.some((m) => typeof m !== "string" || !m)
    ) {
      return {
        roster: null,
        error: "Field 'forbiddenModels': must be an array of non-empty strings",
      };
    }
  }

  const names = new Set<string>();
  const allNames = new Set<string>(
    obj.agents
      .filter((x): x is Record<string, unknown> => !!x && typeof x === "object")
      .map((x) => (typeof x.name === "string" ? x.name : ""))
      .filter(Boolean),
  );
  const ownershipEntries: Array<{ key: string; agentIndex: number; offset: number }> = [];
  const usedPorts = new Map<number, number>();

  for (let index = 0; index < obj.agents.length; index++) {
    const agent = obj.agents[index];
    if (!agent || typeof agent !== "object") {
      return {
        roster: null,
        error: `Field 'agents.${index}': must be an object`,
      };
    }
    const a = agent as Record<string, unknown>;
    if (typeof a.name !== "string" || !a.name.trim()) {
      return {
        roster: null,
        error: `Field 'agents.${index}.name': name is required`,
      };
    }
    if (names.has(a.name)) {
      return {
        roster: null,
        error: `Field 'agents.${index}.name': duplicate agent name '${a.name}'`,
      };
    }
    names.add(a.name);

    // I2: roster cannot declare names that collide with copy pattern of another agent
    const copyMatch = /^(.*?)-(\d+)$/.exec(a.name);
    if (copyMatch) {
      const baseCandidate = copyMatch[1];
      const copyNum = parseInt(copyMatch[2], 10);
      if (copyNum >= 2 && copyNum <= 6 && allNames.has(baseCandidate)) {
        return {
          roster: null,
          error: `Field 'agents.${index}.name': '${a.name}' collides with copy pattern of '${baseCandidate}'`,
        };
      }
    }

    if (typeof a.role !== "string" || !a.role.trim()) {
      return {
        roster: null,
        error: `Field 'agents.${index}.role': role path is required`,
      };
    }

    if (a.supervised !== undefined && typeof a.supervised !== "boolean") {
      return {
        roster: null,
        error: `Field 'agents.${index}.supervised': must be a boolean`,
      };
    }

    const runtime = (
      a.runtime && typeof a.runtime === "object" ? a.runtime : {}
    ) as Record<string, unknown>;
    const adapter =
      typeof runtime.adapter === "string" ? runtime.adapter : defaultAdapter;

    if (!adapter || !VALID_ADAPTERS.has(adapter)) {
      return {
        roster: null,
        error: `Field 'agents.${index}.runtime.adapter': invalid or missing adapter`,
      };
    }

    if (
      adapter === "generic" &&
      (typeof runtime.command !== "string" || !runtime.command.trim())
    ) {
      return {
        roster: null,
        error: `Field 'agents.${index}.runtime.command': generic adapter requires a command`,
      };
    }

    if (runtime.command !== undefined && adapter !== "generic") {
      return {
        roster: null,
        error: `Field 'agents.${index}.runtime.command': command is only valid for generic adapter`,
      };
    }

    if (
      runtime.effort !== undefined &&
      (typeof runtime.effort !== "string" || !VALID_EFFORTS.has(runtime.effort))
    ) {
      return {
        roster: null,
        error: `Field 'agents.${index}.runtime.effort': must be one of low, medium, high, xhigh, max`,
      };
    }

    if (a.host !== undefined && !isValidHost(a.host)) {
      return {
        roster: null,
        error: `Field 'agents.${index}.host': must be 'local' or 'ssh:<connection_name>'`,
      };
    }

    // Validate path fields (owns, reads)
    const checkPaths = (list: unknown, fieldName: "owns" | "reads") => {
      if (list === undefined) return null;
      if (!Array.isArray(list)) {
        return `Field 'agents.${index}.${fieldName}': must be an array of paths`;
      }
      for (let offset = 0; offset < list.length; offset++) {
        const p = list[offset];
        if (typeof p !== "string") {
          return `Field 'agents.${index}.${fieldName}.${offset}': path must be a string`;
        }
        if (p.includes("..") || p.startsWith("/") || p.startsWith("\\")) {
          return `Field 'agents.${index}.${fieldName}.${offset}': path must not contain '..' or start with '/'`;
        }
        if (/[\u0000-\u001f\u007f]/.test(p)) {
          return `Field 'agents.${index}.${fieldName}.${offset}': path contains control characters`;
        }
      }
      return null;
    };

    const ownsErr = checkPaths(a.owns, "owns");
    if (ownsErr) return { roster: null, error: ownsErr };

    const readsErr = checkPaths(a.reads, "reads");
    if (readsErr) return { roster: null, error: readsErr };

    // Check ownership overlap across different agents
    if (Array.isArray(a.owns)) {
      for (let offset = 0; offset < a.owns.length; offset++) {
        const rawPath = a.owns[offset] as string;
        const key = normalizeKey(rawPath);
        for (const existing of ownershipEntries) {
          if (existing.agentIndex !== index && pathsOverlap(existing.key, key)) {
            return {
              roster: null,
              error: `Field 'agents.${index}.owns.${offset}': ownership overlaps with another agent`,
            };
          }
        }
        ownershipEntries.push({ key, agentIndex: index, offset });
      }
    }

    if (a.permissions !== undefined) {
      if (
        !a.permissions ||
        typeof a.permissions !== "object" ||
        Array.isArray(a.permissions)
      ) {
        return {
          roster: null,
          error: `Field 'agents.${index}.permissions': must be an object`,
        };
      }
      const p = a.permissions as Record<string, unknown>;
      if (
        p.mode !== undefined &&
        p.mode !== "supervised" &&
        p.mode !== "automatic"
      ) {
        return {
          roster: null,
          error: `Field 'agents.${index}.permissions.mode': must be 'supervised' or 'automatic'`,
        };
      }
      if (p.canOpenAgents !== undefined && typeof p.canOpenAgents !== "boolean") {
        return {
          roster: null,
          error: `Field 'agents.${index}.permissions.canOpenAgents': must be a boolean`,
        };
      }
    }

    if (a.copies !== undefined) {
      if (
        !a.copies ||
        typeof a.copies !== "object" ||
        Array.isArray(a.copies)
      ) {
        return {
          roster: null,
          error: `Field 'agents.${index}.copies': must be an object`,
        };
      }
      const c = a.copies as Record<string, unknown>;
      if (
        typeof c.max !== "number" ||
        !Number.isInteger(c.max) ||
        c.max < 1 ||
        c.max > 16
      ) {
        return {
          roster: null,
          error: `Field 'agents.${index}.copies.max': must be an integer between 1 and 16`,
        };
      }
      if (typeof c.worktree !== "boolean") {
        return {
          roster: null,
          error: `Field 'agents.${index}.copies.worktree': must be a boolean`,
        };
      }
    }

    if (a.taskModels !== undefined) {
      if (
        !a.taskModels ||
        typeof a.taskModels !== "object" ||
        Array.isArray(a.taskModels)
      ) {
        return {
          roster: null,
          error: `Field 'agents.${index}.taskModels': must be an object`,
        };
      }
      for (const [taskKey, modelVal] of Object.entries(
        a.taskModels as Record<string, unknown>,
      )) {
        if (
          typeof modelVal !== "string" ||
          !modelVal.trim() ||
          /[\u0000-\u001f\u007f]/.test(modelVal)
        ) {
          return {
            roster: null,
            error: `Field 'agents.${index}.taskModels.${taskKey}': model must be a valid string`,
          };
        }
      }
    }

    if (a.mcpConfig !== undefined) {
      if (typeof a.mcpConfig !== "string" || !a.mcpConfig.trim()) {
        return {
          roster: null,
          error: `Field 'agents.${index}.mcpConfig': must be a non-empty path string`,
        };
      }
      const cleanMcp = a.mcpConfig.replace(/\\/g, "/");
      const safeMcp =
        !/[\u0000-\u001f\u007f]/.test(a.mcpConfig) &&
        !cleanMcp.startsWith("/") &&
        !cleanMcp.includes(":") &&
        cleanMcp
          .split("/")
          .every((part) => Boolean(part) && part !== "." && part !== "..") &&
        (cleanMcp.startsWith(".voktty/state/") || cleanMcp.startsWith(".local/"));
      if (!safeMcp) {
        return {
          roster: null,
          error: `Field 'agents.${index}.mcpConfig': must stay outside Git under '.voktty/state/' or '.local/'`,
        };
      }
    }

    if (a.ports !== undefined) {
      if (!Array.isArray(a.ports)) {
        return {
          roster: null,
          error: `Field 'agents.${index}.ports': must be an array of integers`,
        };
      }
      for (let offset = 0; offset < a.ports.length; offset++) {
        const port = a.ports[offset];
        if (
          typeof port !== "number" ||
          !Number.isInteger(port) ||
          port < 1 ||
          port > 65535
        ) {
          return {
            roster: null,
            error: `Field 'agents.${index}.ports.${offset}': port must be an integer between 1 and 65535`,
          };
        }
        const holder = usedPorts.get(port);
        if (holder !== undefined && holder !== index) {
          return {
            roster: null,
            error: `Field 'agents.${index}.ports.${offset}': port ${port} conflicts with another agent`,
          };
        }
        usedPorts.set(port, index);
      }
    }
  }

  return { roster: doc as AgentRoster };
}
