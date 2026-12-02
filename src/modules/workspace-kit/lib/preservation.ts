import type { KitPathFact } from "@/modules/workspace-kit/lib/deployment";
import {
  inspectMemoryPlanText,
  inspectMemoryText,
  type MemoryText,
} from "@/modules/workspace-kit/lib/memory";
import { isUnicodeScalarText } from "@/modules/workspace-kit/lib/validation";

export const MAX_PRESERVATION_FILES = 2048;
export const MAX_PRESERVATION_BYTES = 16 * 1024 * 1024;
export type PreservationOptions = Readonly<{
  plansDir: string;
}>;
export const DEFAULT_PRESERVATION_OPTIONS: PreservationOptions = Object.freeze({
  plansDir: "plans",
});

function isSafePlansDir(dir: string): boolean {
  const trimmed = dir.replace(/^[ \t]+|[ \t]+$/gu, "");
  return (
    Boolean(trimmed) &&
    trimmed === dir &&
    !dir.startsWith("/") &&
    !dir.endsWith("/") &&
    !dir.includes("\\") &&
    !dir.includes(":") &&
    !/[\p{Cc}]/u.test(dir) &&
    !/\{[a-z_]+\}/u.test(dir) &&
    dir.split("/").every((part) => part && part !== "." && part !== "..") &&
    dir !== ".voktty" &&
    !dir.startsWith(".voktty/")
  );
}

export function isPlanPath(
  path: string,
  options: PreservationOptions = DEFAULT_PRESERVATION_OPTIONS,
): boolean {
  if (
    !isSafePlansDir(options.plansDir) ||
    path.length > 4096 ||
    !isUnicodeScalarText(path) ||
    encoder.encode(path).length > 4096 ||
    /[\p{Cc}\\:%?#]/u.test(path) ||
    !path.endsWith(".md")
  )
    return false;
  const parts = path.split("/");
  if (parts.length > 64 || parts.some((p) => !p || p === "." || p === ".."))
    return false;
  const filename = parts[parts.length - 1] ?? "";
  if (
    parts.length === 2 &&
    parts[0] === "plans" &&
    !["plans/INDEX.md", "plans/TRACKING.md"].includes(path) &&
    !["README.md", "_TEMPLATE.md"].includes(filename)
  )
    return true;
  if (
    options.plansDir !== "plans" &&
    path.startsWith(`${options.plansDir}/`) &&
    !["README.md", "_TEMPLATE.md", "INDEX.md", "TRACKING.md"].includes(filename)
  )
    return true;
  return false;
}

const encoder = new TextEncoder();
export type MemoryPreservationFile = Readonly<{
  path: string;
  kind: "live" | "history" | "archive" | "record";
  sha256: string;
  bytes: number;
  items: MemoryText["ids"];
  planState: MemoryText["planState"] | null;
}>;
export type MemoryPreservationSnapshot = Readonly<{
  schema: 1;
  files: readonly MemoryPreservationFile[];
}>;
export type MemoryPreservationComparison = Readonly<{
  missingLiveItems: readonly string[];
  missingItems: readonly string[];
  missingLivePlans: readonly string[];
}>;

function kind(
  path: string,
  options: PreservationOptions = DEFAULT_PRESERVATION_OPTIONS,
): MemoryPreservationFile["kind"] | null {
  if (
    path.length > 4096 ||
    !isUnicodeScalarText(path) ||
    encoder.encode(path).length > 4096 ||
    /[\p{Cc}\\:%?#]/u.test(path)
  )
    return null;
  const parts = path.split("/");
  if (
    parts.length > 64 ||
    parts.some((part) => !part || part === "." || part === "..") ||
    !path.endsWith(".md")
  )
    return null;
  if (
    [
      "PROJECT.md",
      "CONTEXT.md",
      "plans/INDEX.md",
      "plans/TRACKING.md",
      "continuity/CHANGELOG.md",
    ].includes(path)
  )
    return "live";
  if (path === "archive/LOG.md") return "record";
  if (isPlanPath(path, options)) return "live";
  if (
    parts.length === 2 &&
    ["domains", "architecture", "rituals", "external"].includes(parts[0]) &&
    !["README.md", "_TEMPLATE.md"].includes(parts[1])
  )
    return "live";
  if (
    parts.length === 3 &&
    parts[0] === "continuity" &&
    parts[1] === "handoffs" &&
    parts[2] !== "README.md"
  )
    return "history";
  if (
    parts.length >= 3 &&
    parts[0] === "archive" &&
    /^(?:[2-9][0-9]{3}|19[7-9][0-9])-(?:0[1-9]|1[0-2])$/.test(parts[1])
  )
    return "archive";
  return null;
}

export function scalarCompare(left: string, right: string): number {
  const a = [...left];
  const b = [...right];
  for (let i = 0; i < Math.min(a.length, b.length); i += 1) {
    const difference =
      (a[i].codePointAt(0) ?? -1) - (b[i].codePointAt(0) ?? -1);
    if (difference) return difference;
  }
  return a.length - b.length;
}

/** The native reader must establish completeness and supply actual bytes. */
export async function snapshotMemoryPreservation(
  documents: ReadonlyMap<string, KitPathFact>,
  inventoryComplete: boolean,
  options: PreservationOptions = DEFAULT_PRESERVATION_OPTIONS,
): Promise<MemoryPreservationSnapshot> {
  if (!inventoryComplete) throw new Error("KIT_PRESERVATION_INCOMPLETE");
  if (!isSafePlansDir(options.plansDir))
    throw new Error("KIT_PRESERVATION_PATH_INVALID");
  if (documents.size > MAX_PRESERVATION_FILES)
    throw new Error("KIT_PRESERVATION_FILE_LIMIT");
  for (const required of [
    "PROJECT.md",
    "CONTEXT.md",
    "plans/INDEX.md",
    "plans/TRACKING.md",
    "continuity/CHANGELOG.md",
    "archive/LOG.md",
  ]) {
    if (!documents.has(required))
      throw new Error("KIT_PRESERVATION_INCOMPLETE");
  }
  let total = 0;
  let occurrences = 0;
  const captured = [...documents]
    .sort(([a], [b]) => scalarCompare(a, b))
    .map(([path, fact]) => {
      const fileKind = kind(path, options);
      if (!fileKind) throw new Error("KIT_PRESERVATION_PATH_INVALID");
      if (fact.kind !== "file") throw new Error("KIT_PRESERVATION_INCOMPLETE");
      if (fact.text.length > MAX_PRESERVATION_BYTES)
        throw new Error("KIT_PRESERVATION_BYTE_LIMIT");
      const bytes = encoder.encode(fact.text);
      total += bytes.length;
      if (total > MAX_PRESERVATION_BYTES)
        throw new Error("KIT_PRESERVATION_BYTE_LIMIT");
      const plan = fileKind === "live" && isPlanPath(path, options);
      const inspected = plan
        ? inspectMemoryPlanText(fact.text)
        : inspectMemoryText(fact.text);
      if (!inspected.complete)
        throw new Error("KIT_PRESERVATION_TEXT_INCOMPLETE");
      occurrences += inspected.ids.length;
      if (
        occurrences > 8192 ||
        inspected.ids.some((item) => item.id.length > 64)
      )
        throw new Error("KIT_PRESERVATION_ITEM_LIMIT");
      return {
        path,
        kind: fileKind,
        bytes,
        items: inspected.ids,
        planState: plan ? inspected.planState : null,
      };
    });
  const files = await Promise.all(
    captured.map(async (file) => {
      const digest = await crypto.subtle.digest("SHA-256", file.bytes);
      const sha256 = [...new Uint8Array(digest)]
        .map((byte) => byte.toString(16).padStart(2, "0"))
        .join("");
      return Object.freeze({ ...file, bytes: file.bytes.length, sha256 });
    }),
  );
  return Object.freeze({ schema: 1, files: Object.freeze(files) });
}

/** Syntactic item/plan preservation, without index, archive-byte or LOG checks. */
export function compareMemoryPreservation(
  before: MemoryPreservationSnapshot,
  after: MemoryPreservationSnapshot,
): MemoryPreservationComparison {
  const live = new Set(
    after.files
      .filter((file) => file.kind === "live")
      .flatMap((file) => file.items.map((item) => item.id)),
  );
  const all = new Set(
    after.files
      .filter((file) => file.kind === "live" || file.kind === "archive")
      .flatMap((file) => file.items.map((item) => item.id)),
  );
  const missingLiveItems = new Set<string>();
  const missingItems = new Set<string>();
  const missingLivePlans = new Set<string>();
  for (const file of before.files) {
    if (file.kind === "live" || file.kind === "archive") {
      for (const item of file.items) {
        if (file.kind === "live" && item.state === "open" && !live.has(item.id))
          missingLiveItems.add(item.id);
        if (!all.has(item.id)) missingItems.add(item.id);
      }
    }
    if (
      file.planState !== null &&
      file.planState !== "closed" &&
      !after.files.some(
        (current) => current.path === file.path && current.kind === "live",
      )
    )
      missingLivePlans.add(file.path);
  }
  return Object.freeze({
    missingLiveItems: Object.freeze([...missingLiveItems].sort(scalarCompare)),
    missingItems: Object.freeze([...missingItems].sort(scalarCompare)),
    missingLivePlans: Object.freeze([...missingLivePlans].sort(scalarCompare)),
  });
}
