import { handoffCreatedAtMs } from "@/modules/workspace-kit/lib/handoff";
import {
  inspectMemoryIdDefinitions,
  inspectMemoryPlanText,
  visibleMemoryLines,
} from "@/modules/workspace-kit/lib/memory";
import { scalarCompare } from "@/modules/workspace-kit/lib/preservation";

export const MAX_MIGRATION_SOURCE_FILES = 8192;
export const MAX_MIGRATION_CHUNK_BYTES = 192 * 1024;
export const MAX_MIGRATION_REFERENCES = 512;

export type LegacySourceInput = Readonly<{
  path: string;
  bytes: number;
  text: string | null;
  binary: boolean;
}>;

export type ProjectFileInput = Readonly<{
  path: string;
  text: string;
}>;

export type MigrationOptions = Readonly<{
  projectName: string;
  ownerTitle: string;
  language: string;
  plansDir: string;
  archiveAfterDays: number;
  today: string;
  fromLabel: string;
}>;

export type LegacyClassification = Readonly<{
  sourcePath: string;
  category:
    | "cache"
    | "tracking"
    | "plan-index"
    | "context"
    | "project"
    | "team"
    | "handoff"
    | "plan"
    | "changelog"
    | "domain"
    | "architecture"
    | "ritual"
    | "external"
    | "archive"
    | "script"
    | "asset";
  action: "transform" | "copy" | "split-archive" | "link-in-place" | "skip";
  destination: string;
  reason: string;
}>;

export type ExtractedMigrationItem = Readonly<{
  id: string;
  text: string;
  sourcePath: string;
  assigned: boolean;
}>;

export type LegacyReferenceHit = Readonly<{
  path: string;
  line: number;
  matched: string;
  excerpt: string;
  suggestedTarget: string;
}>;

export type GeneratedMigrationFile = Readonly<{
  path: string;
  text: string;
  bytes: number;
  sha256: string;
}>;

export type MigrationStats = Readonly<{
  totalSourceFiles: number;
  classifiedFiles: number;
  unclassifiedFiles: number;
  assignedTIds: number;
  assignedDIds: number;
  assignedQIds: number;
  generatedFileCount: number;
  legacyReferenceCount: number;
}>;

export type LegacyMigrationPlan = Readonly<{
  schema: 1;
  fromLabel: string;
  plansDir: string;
  defaultArchiveMonth: string;
  entries: readonly LegacyClassification[];
  trackingItems: readonly ExtractedMigrationItem[];
  decisions: readonly ExtractedMigrationItem[];
  ownerWaiting: readonly ExtractedMigrationItem[];
  legacyReferences: readonly LegacyReferenceHit[];
  generatedFiles: readonly GeneratedMigrationFile[];
  stats: MigrationStats;
  planDigest: string;
}>;

const encoder = new TextEncoder();

function jsTrim(text: string): string {
  return text.replace(/^[ \t]+|[ \t]+$/gu, "");
}

function validRelPath(path: string): boolean {
  if (
    !path ||
    encoder.encode(path).length > 4096 ||
    path.startsWith("/") ||
    /[\0\\:%?#]/u.test(path)
  )
    return false;
  return path.split("/").every((seg) => Boolean(seg) && seg !== "." && seg !== "..");
}

function isSafePlansDir(dir: string): boolean {
  const trimmed = jsTrim(dir);
  return (
    Boolean(trimmed) &&
    trimmed === dir &&
    !dir.startsWith("/") &&
    !dir.endsWith("/") &&
    !dir.includes("\\") &&
    !dir.includes(":") &&
    !/[\p{Cc}]/u.test(dir) &&
    !/\{[a-z_]+\}/u.test(dir) &&
    dir.split("/").every((part) => Boolean(part) && part !== "." && part !== "..") &&
    dir !== ".voktty" &&
    !dir.startsWith(".voktty/")
  );
}

function validMonthPrefix(today: string): string | null {
  if (today.length < 7) return null;
  const month = today.slice(0, 7);
  return /^(?:[2-9][0-9]{3}|19[7-9][0-9])-(?:0[1-9]|1[0-2])$/.test(month)
    ? month
    : null;
}

function extractMonth(path: string, text: string | null, fallback: string): string {
  const pathMatch = /\b((?:20|19)[0-9]{2})-(0[1-9]|1[0-2])\b/.exec(path);
  if (pathMatch) return `${pathMatch[1]}-${pathMatch[2]}`;
  if (text !== null) {
    const lines = text.split("\n").slice(0, 24);
    for (const line of lines) {
      const m = /\b((?:20|19)[0-9]{2})-(0[1-9]|1[0-2])\b/.exec(line);
      if (m) return `${m[1]}-${m[2]}`;
    }
  }
  return fallback;
}

function daysBetween(older: string, newer: string): number | null {
  const oldMs = handoffCreatedAtMs(`${older}-0000-check.md`);
  const newMs = handoffCreatedAtMs(`${newer}-0000-check.md`);
  if (oldMs === null || newMs === null || newMs < oldMs) return null;
  return Math.floor((newMs - oldMs) / 86_400_000);
}

function sanitizeMdName(stem: string): string {
  let out = "";
  for (const ch of stem) {
    if (/[A-Za-z0-9\-_.]/.test(ch)) out += ch;
    else if (!out.endsWith("-")) out += "-";
  }
  const trimmed = out.replace(/^-+|-+$/g, "");
  let base = trimmed || "item";
  if (base.endsWith(".md")) base = base.slice(0, -3);
  else if (base.endsWith(".txt")) base = base.slice(0, -4);
  else if (base.endsWith(".log")) base = base.slice(0, -4);
  return `${base}.md`;
}

function kebabRoleName(name: string): string {
  const stem = name.endsWith(".md") ? name.slice(0, -3) : name;
  let out = "";
  for (const ch of stem) {
    if (/[A-Za-z0-9]/.test(ch)) out += ch.toLowerCase();
    else if (!out.endsWith("-") && out.length > 0) out += "-";
  }
  const clean = out.replace(/^-+|-+$/g, "");
  return clean ? `${clean}.md` : "member.md";
}

function sanitizeMarkdownChunk(text: string): string {
  let out = text.replace(/\0/g, "");
  if (!out.endsWith("\n")) out += "\n";
  const visible = visibleMemoryLines(out);
  for (const _ of visible.lines) {
    // advance
  }
  const warnings = visible.warnings();
  if (warnings.includes("unclosed-comment")) out += "-->\n";
  if (warnings.includes("unclosed-fence")) out += "```\n";
  return out;
}

function splitChunks(text: string): string[] {
  if (encoder.encode(text).length <= MAX_MIGRATION_CHUNK_BYTES)
    return [sanitizeMarkdownChunk(text)];
  const chunks: string[] = [];
  const rawLines = text.split("\n");
  let current = "";
  let currentBytes = 0;
  for (let i = 0; i < rawLines.length; i += 1) {
    const line = i + 1 < rawLines.length ? `${rawLines[i]}\n` : rawLines[i];
    const lineBytes = encoder.encode(line).length;
    if (lineBytes > MAX_MIGRATION_CHUNK_BYTES) {
      if (current) {
        chunks.push(sanitizeMarkdownChunk(current));
        current = "";
        currentBytes = 0;
      }
      let slice = "";
      let sliceBytes = 0;
      for (const ch of line) {
        const chBytes = encoder.encode(ch).length;
        if (sliceBytes + chBytes > MAX_MIGRATION_CHUNK_BYTES && slice) {
          chunks.push(sanitizeMarkdownChunk(slice));
          slice = "";
          sliceBytes = 0;
        }
        slice += ch;
        sliceBytes += chBytes;
      }
      if (slice) chunks.push(sanitizeMarkdownChunk(slice));
      continue;
    }
    if (currentBytes + lineBytes > MAX_MIGRATION_CHUNK_BYTES && current) {
      chunks.push(sanitizeMarkdownChunk(current));
      current = "";
      currentBytes = 0;
    }
    current += line;
    currentBytes += lineBytes;
  }
  if (current) chunks.push(sanitizeMarkdownChunk(current));
  return chunks;
}

function insertUniqueGenerated(
  map: Map<string, string>,
  desiredPath: string,
  content: string,
): string {
  const occupied = (path: string) => {
    const folded = path.toLowerCase();
    for (const key of map.keys()) {
      if (key.toLowerCase() === folded) return true;
    }
    return false;
  };
  if (!occupied(desiredPath)) {
    map.set(desiredPath, content);
    return desiredPath;
  }
  const stem = desiredPath.endsWith(".md")
    ? desiredPath.slice(0, -3)
    : desiredPath;
  for (let index = 2; index <= 999; index += 1) {
    const candidate = `${stem}-${index}.md`;
    if (!occupied(candidate)) {
      map.set(candidate, content);
      return candidate;
    }
  }
  return desiredPath;
}

function pushArchiveParts(
  generated: Map<string, string>,
  month: string,
  filename: string,
  rawText: string,
): [string, "copy" | "split-archive"] {
  const chunks = splitChunks(rawText);
  if (chunks.length === 1) {
    const desired = `.voktty/archive/${month}/${sanitizeMdName(filename)}`;
    return [insertUniqueGenerated(generated, desired, chunks[0]), "copy"];
  }
  const clean = sanitizeMdName(filename);
  const stem = clean.endsWith(".md") ? clean.slice(0, -3) : clean;
  let first = "";
  chunks.forEach((chunk, idx) => {
    const partPath = `.voktty/archive/${month}/${stem}.part-${String(idx + 1).padStart(2, "0")}.md`;
    const assigned = insertUniqueGenerated(generated, partPath, chunk);
    if (idx === 0) first = assigned;
  });
  return [first, "split-archive"];
}

function extractedItem(
  id: string,
  formatted: string,
  sourcePath: string,
  assigned: boolean,
): ExtractedMigrationItem {
  return { id, text: formatted, sourcePath, assigned };
}

function cleanBulletBody(line: string): string | null {
  const trimmed = jsTrim(line);
  for (const prefix of ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "]) {
    if (trimmed.startsWith(prefix)) return jsTrim(trimmed.slice(prefix.length));
  }
  return null;
}

async function sha256Hex(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", encoder.encode(text));
  return [...new Uint8Array(digest)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export function scanLegacyReferences(
  projectFiles: readonly ProjectFileInput[],
  fromLabel: string,
): readonly LegacyReferenceHit[] {
  const normalizedFrom = fromLabel.replace(/^\/+|\/+$/g, "");
  const needles: readonly [string, string][] = [
    ["iniciar.txt", ".voktty/INIT.md"],
    ["SEGUIMIENTO.md", ".voktty/plans/TRACKING.md"],
    ["INDICE.md", ".voktty/plans/INDEX.md"],
    ["SNAPSHOT_ACTUAL.md", ".voktty/CONTEXT.md"],
    ["CONTEXTO_ACTUAL.md", ".voktty/CONTEXT.md"],
    ["agentes.json", ".voktty/team/agents.json"],
  ];
  const hits: LegacyReferenceHit[] = [];
  for (const file of projectFiles) {
    if (!validRelPath(file.path)) continue;
    const lines = file.text.split("\n");
    for (let idx = 0; idx < lines.length; idx += 1) {
      const line = lines[idx].replace(/\r$/, "");
      let matched: [string, string] | null = null;
      if (normalizedFrom) {
        const marker = `${normalizedFrom}/`;
        if (line.includes(marker)) matched = [marker, ".voktty/"];
      }
      if (!matched) {
        for (const pair of needles) {
          if (line.includes(pair[0])) {
            matched = [...pair];
            break;
          }
        }
      }
      if (matched) {
        hits.push(
          Object.freeze({
            path: file.path,
            line: idx + 1,
            matched: matched[0],
            excerpt: [...jsTrim(line)].slice(0, 160).join(""),
            suggestedTarget: matched[1],
          }),
        );
        if (hits.length >= MAX_MIGRATION_REFERENCES) return Object.freeze(hits);
      }
    }
  }
  return Object.freeze(hits);
}

export async function planLegacyMigration(
  inputs: readonly LegacySourceInput[],
  projectFiles: readonly ProjectFileInput[],
  options: MigrationOptions,
): Promise<LegacyMigrationPlan> {
  if (inputs.length > MAX_MIGRATION_SOURCE_FILES)
    throw new Error("KIT_MIGRATION_FILE_LIMIT");
  if (!isSafePlansDir(options.plansDir))
    throw new Error("KIT_MIGRATION_PATH_INVALID");
  const defaultMonth = validMonthPrefix(options.today);
  if (!defaultMonth) throw new Error("KIT_MIGRATION_DATE_INVALID");

  const seenPaths = new Set<string>();
  const sorted = [...inputs];
  for (const item of sorted) {
    if (!validRelPath(item.path) || seenPaths.has(item.path))
      throw new Error("KIT_MIGRATION_PATH_INVALID");
    seenPaths.add(item.path);
  }
  sorted.sort((a, b) => scalarCompare(a.path, b.path));

  const idRegex = /\[([TDQ])-([1-9][0-9]*)( done)?\]/g;
  let maxT = 0,
    maxD = 0,
    maxQ = 0;
  for (const item of sorted) {
    if (item.text === null) continue;
    for (const match of item.text.matchAll(idRegex)) {
      const num = Number.parseInt(match[2], 10);
      if (match[1] === "T") maxT = Math.max(maxT, num);
      else if (match[1] === "D") maxD = Math.max(maxD, num);
      else if (match[1] === "Q") maxQ = Math.max(maxQ, num);
    }
  }

  let nextT = maxT + 1,
    nextD = maxD + 1,
    nextQ = maxQ + 1;
  let assignedT = 0,
    assignedD = 0,
    assignedQ = 0;

  const plansDirPrefix = `${options.plansDir.replace(/\/+$/g, "")}/`;
  const plansDirLower = plansDirPrefix.toLowerCase();
  const seenLiveIds = new Set<string>();
  const seenQueueIds = new Set<string>();
  for (const item of sorted) {
    const lower = item.path.toLowerCase();
    const fname = lower.split("/").pop() ?? lower;
    const isLivePlanOrDomain =
      (lower.startsWith("planes/") ||
        lower.startsWith("plans/") ||
        lower.startsWith("encargos/") ||
        (options.plansDir !== "plans" && lower.startsWith(plansDirLower)) ||
        lower.startsWith("dominios/") ||
        lower.startsWith("arquitectura/") ||
        lower.startsWith("rituales/")) &&
      lower.endsWith(".md") &&
      ![
        "seguimiento.md",
        "tracking.md",
        "seguimiento-historico.md",
        "indice.md",
        "index.md",
      ].includes(fname);
    if (isLivePlanOrDomain && item.text !== null) {
      try {
        const defs = inspectMemoryIdDefinitions(item.text);
        for (const def of defs.defined) seenLiveIds.add(def.id);
      } catch {
        // ignore oversized plan before splitting
      }
    }
  }

  const trackingItems: ExtractedMigrationItem[] = [];
  const decisions: ExtractedMigrationItem[] = [];
  const ownerWaiting: ExtractedMigrationItem[] = [];
  const entries: LegacyClassification[] = [];
  const generated = new Map<string, string>();
  const openPlanLinks: [string, string][] = [];
  const contextSnippets: string[] = [];
  const projectSnippets: string[] = [];
  const changelogSnippets: string[] = [];

  for (const item of sorted) {
    const path = item.path;
    const lower = path.toLowerCase();
    const filename = path.split("/").pop() ?? path;
    const lowerName = filename.toLowerCase();
    const month = extractMonth(path, item.text, defaultMonth);
    const body = item.text;

    if (
      lower.includes("/__pycache__/") ||
      lower.startsWith("__pycache__/") ||
      lower.endsWith(".pyc") ||
      lower.endsWith(".pyo") ||
      lower.endsWith("/.ds_store") ||
      lower === ".ds_store" ||
      lower.endsWith("/thumbs.db") ||
      lower === "thumbs.db"
    ) {
      entries.push({
        sourcePath: path,
        category: "cache",
        action: "skip",
        destination: "(excluded)",
        reason: "build or runtime cache artifact excluded from memory",
      });
      continue;
    }

    if (
      [".py", ".ps1", ".sh", ".bat", ".cmd", ".mjs", ".ts", ".js"].some((ext) =>
        lower.endsWith(ext),
      )
    ) {
      entries.push({
        sourcePath: path,
        category: "script",
        action: "link-in-place",
        destination: `(in-place) ${path}`,
        reason:
          "executable script remains outside .voktty/ and is tracked via legacy references",
      });
      continue;
    }

    if (
      (item.binary ||
        !(
          lower.endsWith(".md") ||
          lower.endsWith(".txt") ||
          lower.endsWith(".log")
        )) &&
      !lowerName.endsWith(".json")
    ) {
      entries.push({
        sourcePath: path,
        category: "asset",
        action: "link-in-place",
        destination: `(in-place) ${path}`,
        reason:
          "non-Markdown binary asset remains outside .voktty/ to preserve text-only memory",
      });
      continue;
    }

    if (lower === "sesiones/agentes.json" || lowerName === "agentes.json") {
      entries.push({
        sourcePath: path,
        category: "team",
        action: "transform",
        destination: ".voktty/team/agents.json",
        reason: "legacy roster candidate mapped to .voktty/team/agents.json",
      });
      continue;
    }

    if (lower.startsWith("sesiones/roles/") && lower.endsWith(".md")) {
      const dest = `.voktty/team/roles/${kebabRoleName(filename)}`;
      if (body !== null)
        insertUniqueGenerated(generated, dest, sanitizeMarkdownChunk(body));
      entries.push({
        sourcePath: path,
        category: "team",
        action: "copy",
        destination: dest,
        reason: "legacy role instructions mapped into .voktty/team/roles/",
      });
      continue;
    }

    if (
      (lowerName === "seguimiento.md" || lowerName === "tracking.md") &&
      !lower.includes("archivo")
    ) {
      if (body !== null) {
        let section = "";
        for (const line of body.split("\n")) {
          const trimmed = jsTrim(line);
          const heading = /^ {0,3}#{1,6}[ \t]+(.+)$/.exec(trimmed);
          if (heading) {
            section = heading[1].toLowerCase();
            continue;
          }
          const bullet = cleanBulletBody(line);
          if (!bullet) continue;
          const waitingSection =
            section.includes("dueño") ||
            section.includes("owner") ||
            section.includes("waiting");
          const cap = /\[([TDQ])-([1-9][0-9]*)( done)?\]/.exec(bullet);
          if (cap) {
            const id = `${cap[1]}-${cap[2]}`;
            const isDone =
              Boolean(cap[3]) ||
              bullet.toLowerCase().includes("[done]") ||
              line.trimStart().startsWith("- [x]");
            if (!seenLiveIds.has(id)) {
              seenLiveIds.add(id);
              const cleaned = jsTrim(
                bullet.replace(/\[([TDQ])-([1-9][0-9]*)( done)?\]/, ""),
              );
              const formatted = isDone
                ? `[${id} done] ${cleaned}`
                : `[${id}] ${cleaned}`;
              (cap[1] === "Q" ? ownerWaiting : trackingItems).push(
                extractedItem(id, formatted, path, false),
              );
              seenQueueIds.add(id);
            } else if (cap[1] === "T" && !seenQueueIds.has(id)) {
              seenQueueIds.add(id);
              const cleaned = jsTrim(
                bullet.replace(/\[([TDQ])-([1-9][0-9]*)( done)?\]/, ""),
              );
              trackingItems.push(
                extractedItem(id, `\`${id}\` ${cleaned}`, path, false),
              );
            }
          } else if (waitingSection) {
            const id = `Q-${nextQ++}`;
            assignedQ += 1;
            seenLiveIds.add(id);
            ownerWaiting.push(
              extractedItem(id, `[${id}] ${bullet}`, path, true),
            );
          } else if (
            !line.trimStart().startsWith("- [x]") &&
            !line.trimStart().startsWith("- [X]")
          ) {
            const id = `T-${nextT++}`;
            assignedT += 1;
            seenLiveIds.add(id);
            trackingItems.push(
              extractedItem(id, `[${id}] ${bullet}`, path, true),
            );
          }
        }
        pushArchiveParts(generated, month, filename, body);
      }
      entries.push({
        sourcePath: path,
        category: "tracking",
        action: "transform",
        destination: ".voktty/plans/TRACKING.md",
        reason:
          "tracking items consolidated into .voktty/plans/TRACKING.md with [T-n] and [Q-n] IDs",
      });
      continue;
    }

    if (
      (lowerName === "indice.md" || lowerName === "index.md") &&
      !lower.includes("archivo")
    ) {
      if (body !== null)
        pushArchiveParts(generated, month, `legacy-${filename}`, body);
      entries.push({
        sourcePath: path,
        category: "plan-index",
        action: "transform",
        destination: ".voktty/plans/INDEX.md",
        reason:
          "plan index regenerated in .voktty/plans/INDEX.md from active plans",
      });
      continue;
    }

    if (
      ["iniciar.txt", "contexto_actual.md", "context.md", "snapshot_actual.md"].includes(
        lowerName,
      ) &&
      !lower.includes("archivo")
    ) {
      if (body !== null) {
        let section = "";
        for (const line of body.split("\n").slice(0, 250)) {
          const trimmed = jsTrim(line);
          const heading = /^ {0,3}#{1,6}[ \t]+(.+)$/.exec(trimmed);
          if (heading) {
            section = heading[1].toLowerCase();
            continue;
          }
          const cap = /\[([TDQ])-([1-9][0-9]*)( done)?\]/.exec(trimmed);
          if (cap) {
            const id = `${cap[1]}-${cap[2]}`;
            if (cap[1] === "D" && !seenLiveIds.has(id)) {
              seenLiveIds.add(id);
              const cleaned = jsTrim(
                trimmed.replace(/\[([TDQ])-([1-9][0-9]*)( done)?\]/, ""),
              );
              decisions.push(
                extractedItem(id, `[${id}] ${cleaned}`, path, false),
              );
            } else if (cap[1] === "Q" && !seenLiveIds.has(id)) {
              seenLiveIds.add(id);
              const cleaned = jsTrim(
                trimmed.replace(/\[([TDQ])-([1-9][0-9]*)( done)?\]/, ""),
              );
              ownerWaiting.push(
                extractedItem(id, `[${id}] ${cleaned}`, path, false),
              );
            }
          } else if (section.includes("decisi") || section.includes("regla")) {
            const bullet = cleanBulletBody(line);
            if (bullet) {
              const id = `D-${nextD++}`;
              assignedD += 1;
              seenLiveIds.add(id);
              decisions.push(
                extractedItem(id, `[${id}] ${bullet}`, path, true),
              );
            }
          } else if (section.includes("dueño") || section.includes("waiting")) {
            const bullet = cleanBulletBody(line);
            if (bullet) {
              const id = `Q-${nextQ++}`;
              assignedQ += 1;
              seenLiveIds.add(id);
              ownerWaiting.push(
                extractedItem(id, `[${id}] ${bullet}`, path, true),
              );
            }
          }
        }
        const excerpt = body.split("\n").slice(0, 24).join("\n");
        if (jsTrim(excerpt))
          contextSnippets.push(`### From \`${path}\`\n\n${excerpt}`);
        pushArchiveParts(generated, month, filename, body);
      }
      entries.push({
        sourcePath: path,
        category: "context",
        action: "transform",
        destination: ".voktty/CONTEXT.md",
        reason:
          "current operational context summarized into .voktty/CONTEXT.md and full legacy history archived",
      });
      continue;
    }

    if (
      ["proyectos.md", "proyectotecnico.txt", "project.md"].includes(lowerName)
    ) {
      if (body !== null) {
        const excerpt = body.split("\n").slice(0, 30).join("\n");
        if (jsTrim(excerpt))
          projectSnippets.push(`### From \`${path}\`\n\n${excerpt}`);
        pushArchiveParts(generated, month, filename, body);
      }
      entries.push({
        sourcePath: path,
        category: "project",
        action: "transform",
        destination: ".voktty/PROJECT.md",
        reason:
          "project technical summary mapped into .voktty/PROJECT.md and historical doc archived",
      });
      continue;
    }

    if (lowerName.includes("changelog") && !lower.includes("archivo")) {
      if (body !== null) {
        const excerpt = body.split("\n").slice(0, 25).join("\n");
        if (jsTrim(excerpt))
          changelogSnippets.push(`### From \`${path}\`\n\n${excerpt}`);
        pushArchiveParts(generated, month, filename, body);
      }
      entries.push({
        sourcePath: path,
        category: "changelog",
        action: "transform",
        destination: ".voktty/continuity/CHANGELOG.md",
        reason:
          "impact changelog mapped to .voktty/continuity/CHANGELOG.md and full history archived",
      });
      continue;
    }

    if (
      lower.startsWith("archivo/") ||
      lower.includes("-historico") ||
      lower.includes("bitacora") ||
      lowerName.endsWith(".log") ||
      lower.startsWith("sesiones/") ||
      lower.startsWith("referencias/") ||
      lower.startsWith("continuidad/evidencias/") ||
      lowerName === "readme.md"
    ) {
      const flatName = path.replace(/\//g, "--");
      if (body !== null) {
        const [dest, act] = pushArchiveParts(generated, month, flatName, body);
        entries.push({
          sourcePath: path,
          category: "archive",
          action: act,
          destination: dest,
          reason: "historical record or log archived under archive/YYYY-MM/",
        });
      } else {
        entries.push({
          sourcePath: path,
          category: "archive",
          action: "copy",
          destination: `.voktty/archive/${month}/${sanitizeMdName(flatName)}`,
          reason: "historical record queued for archive/YYYY-MM/",
        });
      }
      continue;
    }

    if (
      lower.startsWith("continuidad/relevos/") ||
      lower.startsWith("continuity/handoffs/") ||
      lowerName.startsWith("relevo_") ||
      lowerName.includes("_relevo")
    ) {
      const dateMatch =
        /\b((?:20|19)[0-9]{2})-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])\b/.exec(
          path,
        );
      const isOld =
        dateMatch !== null &&
        (() => {
          const days = daysBetween(
            `${dateMatch[1]}-${dateMatch[2]}-${dateMatch[3]}`,
            options.today,
          );
          return days !== null && days > options.archiveAfterDays;
        })();
      const handoffName = sanitizeMdName(filename);
      if (isOld || item.bytes > MAX_MIGRATION_CHUNK_BYTES) {
        const dest =
          body !== null
            ? pushArchiveParts(generated, month, handoffName, body)[0]
            : `.voktty/archive/${month}/${handoffName}`;
        entries.push({
          sourcePath: path,
          category: "handoff",
          action:
            item.bytes > MAX_MIGRATION_CHUNK_BYTES ? "split-archive" : "copy",
          destination: dest,
          reason:
            "closed handoff older than archive.afterDays or oversized archived under archive/YYYY-MM/",
        });
      } else {
        const desired = `.voktty/continuity/handoffs/${handoffName}`;
        const dest =
          body !== null
            ? insertUniqueGenerated(
                generated,
                desired,
                sanitizeMarkdownChunk(body),
              )
            : desired;
        entries.push({
          sourcePath: path,
          category: "handoff",
          action: "copy",
          destination: dest,
          reason: "recent handoff placed in .voktty/continuity/handoffs/",
        });
      }
      continue;
    }

    if (
      (lower.startsWith("planes/") ||
        lower.startsWith("plans/") ||
        lower.startsWith("encargos/") ||
        (options.plansDir !== "plans" && lower.startsWith(plansDirLower))) &&
      lower.endsWith(".md")
    ) {
      const relUnder = path.startsWith(plansDirPrefix)
        ? path.slice(plansDirPrefix.length)
        : path.startsWith("planes/")
          ? path.slice(7)
          : path.startsWith("plans/")
            ? path.slice(6)
            : path;
      let dest: string;
      let action: LegacyClassification["action"];
      let linkTarget: string;
      if (options.plansDir === "plans") {
        const flat = sanitizeMdName(relUnder.replace(/\//g, "--"));
        const desired = `.voktty/plans/${flat}`;
        if (body !== null) {
          if (encoder.encode(body).length > MAX_MIGRATION_CHUNK_BYTES) {
            const [arch, act] = pushArchiveParts(generated, month, flat, body);
            entries.push({
              sourcePath: path,
              category: "archive",
              action: act,
              destination: arch,
              reason:
                "oversized legacy plan archived to stay under per-file ceiling",
            });
            continue;
          }
          dest = insertUniqueGenerated(
            generated,
            desired,
            sanitizeMarkdownChunk(body),
          );
        } else {
          dest = desired;
        }
        action = "copy";
        linkTarget = dest.startsWith(".voktty/plans/") ? dest.slice(14) : flat;
      } else {
        if (path.startsWith(plansDirPrefix)) {
          dest = path;
        } else {
          const fromBase = options.fromLabel.replace(/\/+$/g, "");
          const candidateFrom = fromBase ? `${fromBase}/${path}` : path;
          dest = candidateFrom.startsWith(plansDirPrefix)
            ? candidateFrom
            : `${options.plansDir}/${relUnder}`;
        }
        action = "link-in-place";
        linkTarget = `../../${dest}`;
      }
      const closed =
        body !== null &&
        ((() => {
          try {
            return inspectMemoryPlanText(body).planState === "closed";
          } catch {
            return false;
          }
        })() ||
          body
            .split("\n")
            .slice(0, 12)
            .some((line) => {
              const lowerLine = line.trim().toLowerCase();
              if (!lowerLine.startsWith("estado:")) return false;
              const state = lowerLine.slice("estado:".length).trim();
              return state === "cerrado" || state === "closed";
            }));
      if (!closed) openPlanLinks.push([filename, linkTarget]);
      entries.push({
        sourcePath: path,
        category: "plan",
        action,
        destination: dest,
        reason:
          "plan mapped to configured plans.dir and indexed in .voktty/plans/INDEX.md when open",
      });
      continue;
    }

    if (lower.startsWith("dominios/") && lower.endsWith(".md")) {
      const flat = sanitizeMdName(path.slice(9).replace(/\//g, "--"));
      const desired = `.voktty/domains/${flat}`;
      if (body !== null && encoder.encode(body).length > MAX_MIGRATION_CHUNK_BYTES) {
        const [arch, act] = pushArchiveParts(generated, month, flat, body);
        entries.push({
          sourcePath: path,
          category: "archive",
          action: act,
          destination: arch,
          reason: "oversized domain file split into archive/YYYY-MM/",
        });
        continue;
      }
      const dest =
        body !== null
          ? insertUniqueGenerated(generated, desired, sanitizeMarkdownChunk(body))
          : desired;
      entries.push({
        sourcePath: path,
        category: "domain",
        action: "copy",
        destination: dest,
        reason: "domain card placed under .voktty/domains/",
      });
      continue;
    }

    if (lower.startsWith("arquitectura/") && lower.endsWith(".md")) {
      const flat = sanitizeMdName(path.slice(13).replace(/\//g, "--"));
      const desired = `.voktty/architecture/${flat}`;
      const dest =
        body !== null
          ? insertUniqueGenerated(generated, desired, sanitizeMarkdownChunk(body))
          : desired;
      entries.push({
        sourcePath: path,
        category: "architecture",
        action: "copy",
        destination: dest,
        reason: "architecture document placed under .voktty/architecture/",
      });
      continue;
    }

    if (lower.startsWith("rituales/") && lower.endsWith(".md")) {
      const flat = sanitizeMdName(path.slice(9).replace(/\//g, "--"));
      const desired = `.voktty/rituals/${flat}`;
      const dest =
        body !== null
          ? insertUniqueGenerated(generated, desired, sanitizeMarkdownChunk(body))
          : desired;
      entries.push({
        sourcePath: path,
        category: "ritual",
        action: "copy",
        destination: dest,
        reason: "operational ritual document placed under .voktty/rituals/",
      });
      continue;
    }

    if (
      (lower.startsWith("externa/") || lower.startsWith("external/")) &&
      lower.endsWith(".md")
    ) {
      const flat = sanitizeMdName(path.replace(/\//g, "--"));
      if (item.bytes > MAX_MIGRATION_CHUNK_BYTES) {
        const [dest, act] =
          body !== null
            ? pushArchiveParts(generated, month, flat, body)
            : [`.voktty/archive/${month}/${flat}`, "split-archive" as const];
        entries.push({
          sourcePath: path,
          category: "archive",
          action: act,
          destination: dest,
          reason: "oversized external file archived under archive/YYYY-MM/",
        });
      } else {
        const desired = `.voktty/external/${flat}`;
        const dest =
          body !== null
            ? insertUniqueGenerated(
                generated,
                desired,
                sanitizeMarkdownChunk(body),
              )
            : desired;
        entries.push({
          sourcePath: path,
          category: "external",
          action: "copy",
          destination: dest,
          reason: "external audit/report mapped to .voktty/external/",
        });
      }
      continue;
    }

    const flat = sanitizeMdName(path.replace(/\//g, "--"));
    const [dest, act] =
      body !== null
        ? pushArchiveParts(generated, month, flat, body)
        : [`.voktty/archive/${month}/${flat}`, "copy" as const];
    entries.push({
      sourcePath: path,
      category: "archive",
      action: act,
      destination: dest,
      reason:
        "legacy text document classified into archive/YYYY-MM/ to guarantee zero unclassified files",
    });
  }

  generated.set(
    ".voktty/PROJECT.md",
    projectSnippets.length === 0
      ? `# ${options.projectName}\n\nMigrated from \`${options.fromLabel}\`.\n`
      : sanitizeMarkdownChunk(
          `# ${options.projectName}\n\nMigrated from \`${options.fromLabel}\`.\n\n${projectSnippets.join("\n\n")}`,
        ),
  );

  const decisionsBlock =
    decisions.length === 0
      ? "- None migrated yet."
      : decisions.map((d) => `- ${d.text}`).join("\n");
  const contextBase = `# Current context\n\nLast review: ${options.today}.\n\n## Decisions that shape the work\n\n${decisionsBlock}`;
  let rawContext = contextBase;
  if (contextSnippets.length > 0) {
    const fullContext = `${contextBase}\n\n## Migrated notes\n\n${contextSnippets.join("\n\n")}`;
    if (fullContext.length <= 3800) {
      rawContext = fullContext;
    } else {
      let bounded = `${contextBase}\n\n## Migrated notes\n\nFull historical snapshots were archived under \`archive/\`.`;
      for (const snippet of contextSnippets) {
        const candidate = `${bounded}\n\n${snippet}`;
        if (candidate.length <= 3800) {
          bounded = candidate;
        } else {
          break;
        }
      }
      rawContext = bounded;
    }
  }
  generated.set(".voktty/CONTEXT.md", sanitizeMarkdownChunk(rawContext));

  const trackingUpNext =
    trackingItems.length === 0
      ? "- None yet."
      : trackingItems.slice(0, 20).map((t) => `- ${t.text}`).join("\n");
  const backlog = trackingItems.slice(20);
  const backlogBlock = backlog.length
    ? `\n## Backlog\n\n${backlog.map((t) => `- ${t.text}`).join("\n")}\n`
    : "";
  const ownerBlock =
    ownerWaiting.length === 0
      ? "- None yet."
      : ownerWaiting.map((q) => `- ${q.text}`).join("\n");
  generated.set(
    ".voktty/plans/TRACKING.md",
    sanitizeMarkdownChunk(
      `# Tracking board\n\n## Up next\n\n${trackingUpNext}\n${backlogBlock}\n## Waiting on ${options.ownerTitle}\n\n${ownerBlock}\n`,
    ),
  );

  const indexRows =
    openPlanLinks.length === 0
      ? "| Plan | State |\n|---|---|\n| (none yet) | - |\n"
      : [
          "| Plan | Link |",
          "|---|---|",
          ...openPlanLinks.map(([title, link]) => {
            const safeTitle = title.replace(/[[\]<>|]/g, "-");
            return `| ${safeTitle} | [${safeTitle}](${link}) |`;
          }),
        ].join("\n");
  generated.set(
    ".voktty/plans/INDEX.md",
    sanitizeMarkdownChunk(
      `# Plans index\n\nConfigured plans.dir: \`${options.plansDir}\`.\n\n${indexRows}`,
    ),
  );

  generated.set(
    ".voktty/continuity/CHANGELOG.md",
    changelogSnippets.length === 0
      ? `# Changelog\n\n## ${options.today}\n\n- Migrated legacy memory from \`${options.fromLabel}\`.\n`
      : sanitizeMarkdownChunk(
          `# Changelog\n\n## ${options.today}\n\n- Migrated legacy memory from \`${options.fromLabel}\`.\n\n${changelogSnippets.join("\n\n")}`,
        ),
  );

  generated.set(".voktty/archive/LOG.md", "# Archive log\n");

  const legacyReferences = scanLegacyReferences(
    projectFiles,
    options.fromLabel,
  );

  const generatedFiles: GeneratedMigrationFile[] = await Promise.all(
    [...generated.entries()]
      .sort(([a], [b]) => scalarCompare(a, b))
      .map(async ([path, text]) => ({
        path,
        text,
        bytes: encoder.encode(text).length,
        sha256: await sha256Hex(text),
      })),
  );

  const stats: MigrationStats = {
    totalSourceFiles: sorted.length,
    classifiedFiles: entries.length,
    unclassifiedFiles: sorted.length - entries.length,
    assignedTIds: assignedT,
    assignedDIds: assignedD,
    assignedQIds: assignedQ,
    generatedFileCount: generatedFiles.length,
    legacyReferenceCount: legacyReferences.length,
  };

  const digestPayload = {
    entries: entries.map((e) => ({
      action: e.action,
      category: e.category,
      destination: e.destination,
      reason: e.reason,
      sourcePath: e.sourcePath,
    })),
    fromLabel: options.fromLabel,
    generatedFiles: generatedFiles.map((f) => [f.path, f.sha256, f.bytes]),
    legacyReferences: legacyReferences.map((r) => ({
      excerpt: r.excerpt,
      line: r.line,
      matched: r.matched,
      path: r.path,
      suggestedTarget: r.suggestedTarget,
    })),
    plansDir: options.plansDir,
    schema: 1,
  };
  const planDigest = await sha256Hex(JSON.stringify(digestPayload));

  return Object.freeze({
    schema: 1,
    fromLabel: options.fromLabel,
    plansDir: options.plansDir,
    defaultArchiveMonth: defaultMonth,
    entries: Object.freeze(entries),
    trackingItems: Object.freeze(trackingItems),
    decisions: Object.freeze(decisions),
    ownerWaiting: Object.freeze(ownerWaiting),
    legacyReferences,
    generatedFiles: Object.freeze(generatedFiles),
    stats: Object.freeze(stats),
    planDigest,
  });
}
