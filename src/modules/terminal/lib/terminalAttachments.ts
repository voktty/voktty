import { invoke } from "@tauri-apps/api/core";
import { remotePathPaste } from "./attachmentRoute";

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
    if (!/^\/tmp\/voktty-attachments-\d+\/[a-f0-9]{64}\.[a-zA-Z0-9]{1,16}$/.test(result)) {
      throw new Error("Invalid attachment response");
    }
    remote.push(result);
  }
  return current() && paste(remotePathPaste(remote));
}
