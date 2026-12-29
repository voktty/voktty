import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { t } from "@/modules/i18n";
import { remotePathPaste } from "./attachmentRoute";
import { formatDroppedPaths } from "./quoteShellPath";
import type { WorkspaceEnv } from "@/modules/workspace";

function isRemoteAttachment(path: string) {
  return /^\/tmp\/voktty-attachments-\d+\/[a-f0-9]{64}\.[a-zA-Z0-9]{1,16}$/.test(path);
}

async function transfer(
  sessionId: number,
  host: string,
  progress: string,
  current: () => boolean,
  path?: string,
): Promise<string | null> {
  const transferId = crypto.randomUUID();
  let cancelled = false;
  const cancel = () => {
    if (cancelled) return;
    cancelled = true;
    void invoke("terminal_cancel_attachment", { transferId }).catch(() => {});
  };
  const id = toast.loading(t("feedback.uploadStarting", {
    fileName: progress, dir: host, host,
  }), { cancel: { label: t("common.cancel"), onClick: cancel } });
  const timer = setInterval(() => {
    if (!current()) cancel();
  }, 250);
  try {
    const result = path === undefined
      ? await invoke<string | null>("terminal_clipboard_attachment", { sessionId, transferId })
      : await invoke<string>("terminal_upload_attachment", { sessionId, transferId, path });
    return cancelled ? null : result;
  } catch (error) {
    if (cancelled) return null;
    throw error;
  } finally {
    clearInterval(timer);
    toast.dismiss(id);
  }
}

export async function clipboardAttachment(
  env: WorkspaceEnv,
  current: () => boolean,
): Promise<string> {
  if (!current() || (env.kind !== "local" && env.kind !== "ssh")) return "";
  const path = env.kind === "local"
    ? await invoke<string | null>("terminal_clipboard_attachment", { sessionId: null })
    : env.sessionId === undefined ? null
    : await transfer(env.sessionId, env.connection.host, "PNG", current);
  if (!path || !current() || /[\r\n\x1b]/.test(path)) return "";
  if (env.kind === "local") return formatDroppedPaths([path]);
  return isRemoteAttachment(path) ? remotePathPaste([path]) : "";
}

export async function uploadAttachments(
  sessionId: number,
  paths: string[],
  current: () => boolean,
  paste: (text: string) => boolean,
  host = "SSH",
): Promise<boolean> {
  const remote: string[] = [];
  const files = [...new Set(paths)];
  for (const path of files) {
    if (!current()) return false;
    const result = await transfer(sessionId, host, `${remote.length + 1}/${files.length}`, current, path);
    if (!result) return false;
    if (!isRemoteAttachment(result)) {
      throw new Error("Invalid attachment response");
    }
    remote.push(result);
  }
  return remote.length > 0 && current() && paste(remotePathPaste(remote));
}
