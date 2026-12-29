import { liveRemoteSessionId } from "@/modules/remote/sessionAliases";
import type { Tab } from "@/modules/tabs";
import {
  isPathWithinRemoteRoot,
  type RemoteSessionInfo,
  type RemoteSshConnection,
} from "@/modules/remote";
import { type WorkspaceEnv, workspaceScopeKey } from "@/modules/workspace";

type OpenRemoteWorkspace = (
  connection: RemoteSshConnection,
  workspaceRoot?: string,
) => Promise<RemoteSessionInfo>;

export type PendingExplorerNavigation = {
  leafId: number;
  env: WorkspaceEnv;
  root: string;
  result: Promise<boolean>;
};

function openingRoot(env: WorkspaceEnv, cwd: string) {
  if (env.kind !== "ssh") return undefined;
  if (env.sessionId === undefined) return cwd || "/";
  // Expand once so subsequent moves on this host reuse the same session.
  return isPathWithinRemoteRoot(env, cwd) ? undefined : "/";
}

export function prepareExplorerNavigation(
  pending: Map<number, PendingExplorerNavigation>,
  tabId: number,
  leafId: number,
  env: WorkspaceEnv,
  cwd: string,
  open: OpenRemoteWorkspace,
  publish: (next: WorkspaceEnv) => boolean,
  release: (unused: WorkspaceEnv) => void,
): Promise<boolean> {
  const root = openingRoot(env, cwd);
  if (root === undefined) {
    pending.delete(tabId);
    return Promise.resolve(false);
  }
  const previous = pending.get(tabId);
  if (
    previous?.leafId === leafId &&
    previous.env === env &&
    previous.root === root
  ) return previous.result;

  const isCurrent = () => pending.get(tabId)?.result === result;
  const result: Promise<boolean> = prepareRemoteExplorerEnv(env, cwd, open)
    .then(({ workspaceEnv }) => {
      if (isCurrent() && publish(workspaceEnv)) return true;
      release(workspaceEnv);
      return false;
    }, (error) => {
      if (isCurrent()) throw error;
      return false;
    })
    .finally(() => {
      if (isCurrent()) pending.delete(tabId);
    });
  pending.set(tabId, { leafId, env, root, result });
  return result;
}

export async function prepareRemoteExplorerEnv(
  workspaceEnv: WorkspaceEnv,
  cwd: string,
  openRemoteWorkspace: OpenRemoteWorkspace,
): Promise<{ workspaceEnv: WorkspaceEnv; opened: boolean }> {
  const root = openingRoot(workspaceEnv, cwd);
  if (workspaceEnv.kind !== "ssh" || root === undefined) {
    return { workspaceEnv, opened: false };
  }
  const session = await openRemoteWorkspace(workspaceEnv.connection, root);
  return {
    workspaceEnv: {
      ...workspaceEnv,
      root: session.workspace_root,
      sessionId: session.session_id,
    },
    opened: true,
  };
}

export function explorerNavigationScopeKey(env: WorkspaceEnv): string {
  if (env.kind === "ssh") return `ssh:${env.connection.id}`;
  return workspaceScopeKey(env);
}

export function planRemoteExplorerSessionRelease(
  environments: ReadonlyMap<number, WorkspaceEnv>,
  closingTabIds: readonly number[],
  tabs?: readonly Tab[],
  spaces?: readonly { env?: WorkspaceEnv }[],
  retired?: WorkspaceEnv,
): number[] {
  const closing = new Set(closingTabIds);
  const survivingSessions = new Set<number>();
  const closingSessions = new Set<number>();
  if (retired?.kind === "ssh" && retired.sessionId !== undefined) {
    closingSessions.add(liveRemoteSessionId(retired.sessionId));
  }
  for (const [tabId, environment] of environments) {
    if (environment.kind !== "ssh" || environment.sessionId === undefined) {
      continue;
    }
    (closing.has(tabId) ? closingSessions : survivingSessions).add(
      liveRemoteSessionId(environment.sessionId),
    );
  }
  if (tabs) {
    for (const tab of tabs) {
      if (closing.has(tab.id)) continue;
      if (
        "workspaceEnv" in tab &&
        tab.workspaceEnv?.kind === "ssh" &&
        tab.workspaceEnv.sessionId !== undefined
      ) {
        survivingSessions.add(liveRemoteSessionId(tab.workspaceEnv.sessionId));
      }
    }
  }
  if (spaces) {
    for (const space of spaces) {
      if (space.env?.kind === "ssh" && space.env.sessionId !== undefined) {
        survivingSessions.add(liveRemoteSessionId(space.env.sessionId));
      }
    }
  }
  return [...closingSessions].filter(
    (sessionId) => !survivingSessions.has(sessionId),
  );
}

