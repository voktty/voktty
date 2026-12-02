export type ProjectFactInputs = Readonly<{
  gitHead?: string | null;
  packageJson?: string | null;
  cargoToml?: string | null;
  pyprojectToml?: string | null;
  goMod?: string | null;
  agentsMdExists?: boolean;
}>;

export type DetectedProjectDefaults = Readonly<{
  primaryBranch: string | null;
  verifyCommands: string | null;
  agentsMdPath: string | null;
}>;

const MAX_HEAD_BYTES = 1024;
const MAX_MANIFEST_BYTES = 256 * 1024;
const MAX_COMMANDS_BYTES = 8 * 1024;
const PLACEHOLDER_REGEX = /\{([a-z][a-z0-9_]*)\}/;
const HAS_CONTROL = /[\x00-\x1f\x7f]/;
const HAS_WHITESPACE = /\s/;
const utf8 = new TextEncoder();

export function detectProjectDefaults(
  facts: ProjectFactInputs,
): DetectedProjectDefaults {
  return {
    primaryBranch: facts.gitHead ? detectPrimaryBranch(facts.gitHead) : null,
    verifyCommands: detectVerifyCommands(facts),
    agentsMdPath: facts.agentsMdExists ? "AGENTS.md" : null,
  };
}

function detectPrimaryBranch(raw: string): string | null {
  if (utf8.encode(raw).length > MAX_HEAD_BYTES || raw.includes("\0")) {
    return null;
  }
  const cleaned = raw.startsWith("\ufeff") ? raw.slice(1) : raw;
  const lines = cleaned
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  if (lines.length !== 1) return null;
  const line = lines[0];
  if (!line.startsWith("ref:")) return null;
  const target = line.slice(4).trim();
  if (!target.startsWith("refs/heads/")) return null;
  const branch = target.slice("refs/heads/".length).trim();
  if (
    !branch ||
    utf8.encode(branch).length > 256 ||
    branch.startsWith("/") ||
    branch.endsWith("/") ||
    branch.startsWith(".") ||
    branch.endsWith(".") ||
    branch.includes("..") ||
    HAS_WHITESPACE.test(branch) ||
    HAS_CONTROL.test(branch) ||
    PLACEHOLDER_REGEX.test(branch)
  ) {
    return null;
  }
  return branch;
}

function detectVerifyCommands(facts: ProjectFactInputs): string | null {
  const seen = new Set<string>();
  const commands: string[] = [];
  const push = (command: string) => {
    if (
      command &&
      !command.includes("\0") &&
      !HAS_CONTROL.test(command) &&
      !PLACEHOLDER_REGEX.test(command) &&
      !seen.has(command)
    ) {
      seen.add(command);
      commands.push(command);
    }
  };
  if (facts.packageJson) {
    for (const command of detectPackageJsonCommands(facts.packageJson)) {
      push(command);
    }
  }
  if (facts.cargoToml) {
    for (const command of detectCargoCommands(facts.cargoToml)) {
      push(command);
    }
  }
  if (facts.pyprojectToml) {
    for (const command of detectPyprojectCommands(facts.pyprojectToml)) {
      push(command);
    }
  }
  if (facts.goMod) {
    for (const command of detectGoCommands(facts.goMod)) {
      push(command);
    }
  }
  if (commands.length === 0) return null;
  const joined = commands.join("\n");
  if (
    utf8.encode(joined).length > MAX_COMMANDS_BYTES ||
    PLACEHOLDER_REGEX.test(joined)
  ) {
    return null;
  }
  return joined;
}

function detectPackageJsonCommands(raw: string): string[] {
  if (utf8.encode(raw).length > MAX_MANIFEST_BYTES || raw.includes("\0")) {
    return [];
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return [];
  }
  const obj = parsed as Record<string, unknown>;
  const scripts = obj.scripts;
  if (!scripts || typeof scripts !== "object" || Array.isArray(scripts)) {
    return [];
  }
  const pm =
    typeof obj.packageManager === "string"
      ? obj.packageManager.split("@")[0].trim().toLowerCase()
      : null;
  const commands: string[] = [];
  for (const script of [
    "check-types",
    "typecheck",
    "type-check",
    "check",
    "lint",
    "test",
  ]) {
    const body = (scripts as Record<string, unknown>)[script];
    if (typeof body !== "string" || body.trim().length === 0) continue;
    if (pm === "pnpm") commands.push(`pnpm ${script}`);
    else if (pm === "yarn") commands.push(`yarn ${script}`);
    else if (pm === "bun") commands.push(`bun run ${script}`);
    else if (script === "test") commands.push("npm test");
    else commands.push(`npm run ${script}`);
  }
  return commands;
}

function detectCargoCommands(raw: string): string[] {
  if (utf8.encode(raw).length > MAX_MANIFEST_BYTES || raw.includes("\0")) {
    return [];
  }
  const hasCargo = raw.split(/\r?\n/).some((line) => {
    const trimmed = line.trim();
    return trimmed === "[package]" || trimmed === "[workspace]";
  });
  return hasCargo ? ["cargo check", "cargo test"] : [];
}

function hasTomlSection(raw: string, headers: readonly string[]): boolean {
  return raw.split(/\r?\n/).some((line) => {
    const trimmed = line.trim();
    return (
      !trimmed.startsWith("#") &&
      headers.some(
        (header) =>
          trimmed === header ||
          trimmed.startsWith(`${header}.`) ||
          trimmed.startsWith(`${header}]`),
      )
    );
  });
}

function hasQuotedDep(raw: string, name: string): boolean {
  for (const quote of ['"', "'"]) {
    const needle = `${quote}${name}`;
    let index = raw.indexOf(needle);
    while (index !== -1) {
      const next = raw[index + needle.length];
      if (
        next === quote ||
        (next !== undefined && "<>=!~;[ ".includes(next))
      ) {
        return true;
      }
      index = raw.indexOf(needle, index + needle.length);
    }
  }
  return false;
}

function detectPyprojectCommands(raw: string): string[] {
  if (utf8.encode(raw).length > MAX_MANIFEST_BYTES || raw.includes("\0")) {
    return [];
  }
  const body = raw
    .split(/\r?\n/)
    .filter((line) => !line.trim().startsWith("#"))
    .join("\n");
  const commands: string[] = [];
  if (hasTomlSection(body, ["[tool.ruff"]) || hasQuotedDep(body, "ruff")) {
    commands.push("ruff check .");
  }
  if (hasTomlSection(body, ["[tool.mypy"]) || hasQuotedDep(body, "mypy")) {
    commands.push("mypy .");
  }
  if (hasTomlSection(body, ["[tool.pytest"]) || hasQuotedDep(body, "pytest")) {
    commands.push("pytest");
  }
  return commands;
}

function detectGoCommands(raw: string): string[] {
  if (utf8.encode(raw).length > MAX_MANIFEST_BYTES || raw.includes("\0")) {
    return [];
  }
  const hasModule = raw.split(/\r?\n/).some((line) => {
    const trimmed = line.trim();
    return (
      trimmed.length > 0 &&
      !trimmed.startsWith("//") &&
      trimmed.startsWith("module ") &&
      trimmed.slice(7).trim().length > 0
    );
  });
  return hasModule ? ["go test ./..."] : [];
}
