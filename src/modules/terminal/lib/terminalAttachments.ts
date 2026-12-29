import { invoke } from "@tauri-apps/api/core";
import { remotePathPaste } from "./attachmentRoute";
import { formatDroppedPaths } from "./quoteShellPath";
import type { WorkspaceEnv } from "@/modules/workspace";

function isRemoteAttachment(path: string) {
  return /^\/tmp\/voktty-attachments-\d+\/[a-f0-9]{64}\.[a-zA-Z0-9]{1,16}$/.test(path);
}

export async function clipboardAttachment(
  env: WorkspaceEnv,
  current: () => boolean,
): Promise<string> {
  if (!current() || (env.kind !== "local" && env.kind !== "ssh")) return "";
  if (env.kind === "ssh" && env.sessionId === undefined) return "";
  const path = await invoke<string | null>("terminal_clipboard_attachment", {
    sessionId: env.kind === "ssh" ? env.sessionId : null,
  });
  if (!path || !current() || /[\r\n\x1b]/.test(path)) return "";
  if (env.kind === "local") return formatDroppedPaths([path]);
  return isRemoteAttachment(path) ? remotePathPaste([path]) : "";
}

export async function uploadAttachments(
  sessionId: number,
  paths: string[],
  current: () => boolean,
  paste: (text: string) => boolean,
): Promise<boolean> {
  const remote: string[] = [];
  for (const path of paths) {
    if (!current()) return false;
    const result = await invoke<string>("terminal_upload_attachment", { sessionId, path });
    if (!isRemoteAttachment(result)) {
      throw new Error("Invalid attachment response");
    }
    remote.push(result);
  }
  return current() && paste(remotePathPaste(remote));
}
