import { remoteSessions } from "@/modules/remote/sessionManager";
import type { WorkspaceEnv } from "@/modules/workspace";
import { ownedPtyTargets, type OwnedPtyTarget } from "./ownedPtyTargets";

type SshWorkspace = Extract<WorkspaceEnv, { kind: "ssh" }>;

function inside(root: string, cwd: string) {
  const base = root.replace(/\/+$/, "");
  return cwd === base || cwd.startsWith(`${base}/`);
}

export function reserveDuplicateSshTarget(
  leafId: number,
  source: SshWorkspace,
  cwd: string | undefined,
) {
  if (!cwd?.startsWith("/") || !source.root || source.sessionId === undefined ||
      source.restoredProjectCwd !== undefined || inside(source.root, cwd)) return undefined;

  // A shell can cd beyond the helper's root. Keep the original helper scoped
  // and give the new leaf its own lease rooted at the requested directory.
  const connection = { ...source.connection };
  async function acquire(folder: string, root: string): Promise<OwnedPtyTarget> {
    if (!folder.startsWith("/") || folder.length > 32768 || /[\0\r\n]/.test(folder) ||
        folder.split("/").includes("..")) throw new Error("Invalid SSH terminal directory.");
    const lease = await remoteSessions.acquire({ profileId: connection.id, root }, connection);
    const { workspace_root, session_id } = lease.info;
    return {
      cwd: folder === root ? workspace_root : folder,
      workspace: { kind: "ssh", connection, root: workspace_root, sessionId: session_id },
      release: async () => {
        if (lease.releaseAndClose) await lease.releaseAndClose();
        else lease.release();
      },
      acquireSibling: (next) => acquire(next, inside(workspace_root, next) ? root : next),
    };
  }
  return ownedPtyTargets.reserve(leafId, (next = cwd) => acquire(next, next));
}
