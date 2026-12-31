import { useSyncExternalStore } from "react";
import { onRemoteSessionRecovered, remoteSessions } from "./sessionManager";
import type { RemoteSessionSnapshot } from "./sessionPool";

let current: RemoteSessionSnapshot[] = [];

function snapshot(): RemoteSessionSnapshot[] {
  const next = remoteSessions.snapshot();
  if (
    next.length !== current.length ||
    next.some((entry, index) => {
      const previous = current[index];
      return (
        entry.key.profileId !== previous.key.profileId ||
        entry.key.root !== previous.key.root ||
        entry.sessionId !== previous.sessionId ||
        entry.leases !== previous.leases ||
        entry.closing !== previous.closing ||
        entry.state.phase !== previous.state.phase ||
        entry.state.attempt !== previous.state.attempt ||
        entry.state.error !== previous.state.error
      );
    })
  )
    current = next;
  return current;
}

function subscribe(listener: () => void) {
  const unsubscribe = remoteSessions.subscribe(listener);
  const stop = onRemoteSessionRecovered(() => {
    // The replacement alias is recorded after the ready snapshot was published.
    current = [];
    listener();
  });
  return () => {
    unsubscribe();
    stop();
  };
}

/** Stable external-store snapshots keep native pool reads outside React memoization. */
export function useRemoteSessionSnapshots(): RemoteSessionSnapshot[] {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}
