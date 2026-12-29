import type { WorkspaceEnv } from "@/modules/workspace";
import { formatDroppedPaths } from "./quoteShellPath";

export type AttachmentRoute =
  | { kind: "paste"; text: string }
  | { kind: "upload"; sessionId: number }
  | { kind: "blocked" };

export function remotePathPaste(paths: string[]): string {
  return paths.map((path) =>
    /^[\w@%+=:,./-]+$/.test(path) ? path : "'" + path.replace(/'/g, "'\\''") + "'",
  ).join(" ") + " ";
}

export function attachmentRoute(
  source: WorkspaceEnv,
  target: WorkspaceEnv | undefined,
  paths: string[],
): AttachmentRoute {
  if (!target || !paths.length || paths.some((p) => !p || /[\x00-\x1f\x7f]/.test(p))) {
    return { kind: "blocked" };
  }
  if (target.kind !== "ssh") {
    return source.kind === "ssh"
      ? { kind: "blocked" }
      : { kind: "paste", text: formatDroppedPaths(paths) };
  }
  if (source.kind === "local") {
    return target.sessionId !== undefined && paths.length <= 10
      ? { kind: "upload", sessionId: target.sessionId }
      : { kind: "blocked" };
  }
  if (source.kind === "ssh" && paths.every((path) => path.startsWith("/"))) {
    const a = source.connection;
    const b = target.connection;
    if (a.id === b.id && a.host === b.host && a.user === b.user &&
        (a.port ?? 22) === (b.port ?? 22) && a.extraArgs === b.extraArgs) {
      return { kind: "paste", text: remotePathPaste(paths) };
    }
  }
  return { kind: "blocked" };
}
