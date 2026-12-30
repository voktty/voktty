import { resolveSshCredentials } from "@/modules/ssh/credentials";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { currentWorkspaceEnv } from "@/modules/workspace";
import { t } from "@/modules/i18n";

type Options = {
  rootPath: string | null;
  isDir: (path: string) => boolean | undefined;
  onCopied: (destDir: string) => void;
};

/**
 * Upload through the native queue when the workspace opted into it, and fall
 * back to the scp path otherwise, so the default behaviour is unchanged.
 */
async function uploadToRemote(
  env: Extract<ReturnType<typeof currentWorkspaceEnv>, { kind: "ssh" }>,
  paths: string[],
  destDir: string,
): Promise<void> {
  const { enqueueUpload } = await import("@/modules/ssh-native/transferBridge");
  const queued = await enqueueUpload(env, paths, destDir);
  if (queued) {
    await queued.done;
    return;
  }
  await invoke("ssh_upload_files", {
    connection: await resolveSshCredentials(env.connection),
    sources: paths,
    destDir,
  });
}

function parentDir(path: string): string {
  const i = path.lastIndexOf("/");
  return i > 0 ? path.slice(0, i) : path;
}

// Tauri reports the drop point in physical pixels on some platforms; scale down
// only when it overflows the logical viewport (mirrors the terminal drop).
function dirAt(
  x: number,
  y: number,
  rootPath: string | null,
  isDir: (p: string) => boolean | undefined,
): string | null {
  if (typeof document === "undefined" || typeof window === "undefined")
    return null;
  let lx = x;
  let ly = y;
  if (x > window.innerWidth || y > window.innerHeight) {
    const dpr = window.devicePixelRatio || 1;
    lx = x / dpr;
    ly = y / dpr;
  }
  const el = document.elementFromPoint(lx, ly) as HTMLElement | null;
  if (!el) return null;
  const row = el.closest<HTMLElement>("[data-fs-path]");
  if (row) {
    const p = row.getAttribute("data-fs-path") as string;
    return isDir(p) ? p : parentDir(p);
  }
  if (el.closest("[data-explorer-drop]")) return rootPath;
  return null;
}

// Accepts files dropped from the OS onto an explorer folder (copy, not move),
// via Tauri's native drag-drop. Copies locally or uploads over SSH if in remote session.
export function useExplorerFileDrop({ rootPath, isDir, onCopied }: Options) {
  const [targetDir, setTargetDir] = useState<string | null>(null);
  const optsRef = useRef({ rootPath, isDir, onCopied });
  optsRef.current = { rootPath, isDir, onCopied };

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    void getCurrentWebview()
      .onDragDropEvent((e) => {
        const p = e.payload;
        const { rootPath, isDir, onCopied } = optsRef.current;
        if (p.type === "enter" || p.type === "over") {
          setTargetDir(dirAt(p.position.x, p.position.y, rootPath, isDir));
          return;
        }
        if (p.type === "leave") {
          setTargetDir(null);
          return;
        }
        if (p.type === "drop") {
          const dir = dirAt(p.position.x, p.position.y, rootPath, isDir);
          setTargetDir(null);
          if (!dir || p.paths.length === 0) return;
          const env = currentWorkspaceEnv();
          if (env.kind === "ssh") {
            const fileName =
              p.paths.length === 1
                ? p.paths[0].replace(/\\/g, "/").split("/").pop() || "file"
                : `${p.paths.length} files`;
            const toastId = toast.loading(
              t("feedback.uploadStarting", {
                fileName,
                host: env.connection.host,
              }),
            );
            void uploadToRemote(env, p.paths, dir)
              .then(() => {
                toast.success(t("feedback.uploadSuccess", { fileName, dir }), {
                  id: toastId,
                });
                onCopied(dir);
              })
              .catch((err) => {
                toast.error(t("feedback.sshUploadFailed", { error: String(err) }), {
                  id: toastId,
                });
              });
            return;
          }

          void invoke("fs_copy", {
            sources: p.paths,
            destDir: dir,
            workspace: env,
          })
            .then(() => onCopied(dir))
            .catch((err) =>
              toast.error(t("feedback.copyFailed", { error: String(err) })),
            );
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch((err) => console.error("[voktty] explorer drop listen failed:", err));

    return () => {
      disposed = true;
      setTargetDir(null);
      unlisten?.();
    };
  }, []);

  return { externalTargetDir: targetDir };
}
