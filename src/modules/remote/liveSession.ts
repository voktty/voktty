import { liveRemoteSessionId } from "./sessionAliases";
import type { RemoteSessionSnapshot } from "./sessionPool";

export function isLiveSession(entry: RemoteSessionSnapshot): boolean {
  return entry.sessionId !== undefined && entry.state.phase === "ready" &&
    entry.leases > 0 && !entry.closing;
}

export function hasLiveSession(
  env: { connection: { id: string }; sessionId?: number },
  pool: readonly RemoteSessionSnapshot[],
): boolean {
  if (env.sessionId === undefined) return false;
  const id = liveRemoteSessionId(env.sessionId);
  return pool.some((entry) => entry.key.profileId === env.connection.id &&
    entry.sessionId === id && isLiveSession(entry));
}
