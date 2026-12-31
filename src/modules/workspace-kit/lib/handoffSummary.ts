import { handoffCreatedAtMs } from "@/modules/workspace-kit/lib/handoff";
import type { MemoryDocument } from "@/modules/workspace-kit/lib/nativeMemoryDocuments";

const directory = ".voktty/continuity/handoffs/";

function timestamp(path: string) {
  return path.startsWith(directory)
    ? handoffCreatedAtMs(path.slice(directory.length))
    : null;
}

export function latestHandoffs(files: readonly MemoryDocument[], task?: string) {
  const latest: MemoryDocument[] = [];
  let newest = -1;
  for (const file of files) {
    if (file.fact.kind !== "file") continue;
    const time = timestamp(file.path);
    if (time === null || time < newest) continue;
    if (task) {
      const tasks = file.fact.text.match(/(?:^|\n)- task: [^\r\n]*(?=\r?\n|$)/g);
      if (tasks?.length !== 1 || tasks[0].trimStart().toLowerCase() !== `- task: ${task}`) continue;
    }
    if (time > newest) latest.length = 0;
    newest = time;
    latest.push(file);
  }
  return latest;
}

export function handoffSummary(file: MemoryDocument, files: readonly MemoryDocument[]) {
  if (file.fact.kind !== "file" || timestamp(file.path) === null) return null;
  const [title, ...lines] = file.fact.text.split(/\r?\n/);
  if (!title.startsWith("# Handoff v1 ")) return null;
  const fields = lines.filter((line) =>
    /^- (agent|revision|state|tested|skipped|risks|next|integration|references): /.test(line),
  );
  const refs = fields.filter((line) => line.startsWith("- references: "));
  const path = refs.length === 1 ? refs[0].slice("- references: ".length) : null;
  const reference = files.find(
    (item) => item.path === path && item !== file && item.fact.kind === "file",
  );
  return { title: title.slice(2), fields, reference };
}
