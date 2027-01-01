import type { MemoryPanelTarget } from "@/modules/workspace-kit/lib/memoryPanel";
import type { MemoryTransport } from "@/modules/workspace-kit/lib/memoryTransport";
import {
  captureRemoteMemorySource,
  memoryFailure,
} from "@/modules/workspace-kit/lib/remoteMemorySource";
import {
  remoteMemoryError,
  remoteMemoryRequest,
  remoteMemoryResult,
} from "@/modules/workspace-kit/lib/remoteMemoryWire";
import { remoteSessions } from "@/modules/remote/sessionManager";
import {
  nextRemoteRequestId,
  REMOTE_PROTOCOL_VERSION,
  type RemoteResponse,
  requestRemote,
} from "@/modules/remote/client";
import type { RemoteSessionLease } from "@/modules/remote/sessionPool";

let owners = 0;
const cleanupCommands = new Set([
  "project_memory_close",
  "project_memory_context_close",
]);
const openCommands = new Set([
  "project_memory_open",
  "project_memory_context_open",
]);

export function createRemoteMemoryTransport(
  target: MemoryPanelTarget,
  onRetire?: () => void,
): MemoryTransport {
  if (owners >= 256) memoryFailure("busy");
  const source = captureRemoteMemorySource(target, onRetire);
  owners += 1;
  let references = 0;
  let opening: Promise<RemoteSessionLease> | null = null;
  let lease: RemoteSessionLease | null = null;
  let lost = false;
  let disposed = false;
  let requests = 0;
  const unsubscribe = remoteSessions.subscribe(checkMembership);
  function checkMembership() {
    if (lease && !lost && !member()) {
      lost = true;
      onRetire?.();
    }
  }
  function member() {
    return (
      lease !== null &&
      remoteSessions
        .snapshot()
        .some(
          (entry) =>
            entry.key.profileId === source.key.profileId &&
            entry.key.root === source.key.root &&
            entry.sessionId === lease?.info.session_id &&
            !entry.closing,
        )
    );
  }
  function checkSource() {
    if (lost || disposed) memoryFailure("cancelled");
    source.check();
    checkMembership();
    if (lost) memoryFailure("cancelled");
  }
  async function acquire() {
    opening ??= remoteSessions
      .acquire(source.key, source.connection)
      .then((value) => {
        lease = value;
        return value;
      });
    return opening;
  }
  function owner(): MemoryTransport {
    references += 1;
    let retired = false;
    let released = false;
    let closing: Promise<void> | null = null;
    const pending = new Set<Promise<unknown>>();
    const check = () => {
      if (retired) memoryFailure("cancelled");
      checkSource();
    };
    return Object.freeze({
      selectionKey: source.selectionKey,
      check,
      retain() {
        check();
        if (references >= 256) memoryFailure("busy");
        return owner();
      },
      invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        if (retired) return Promise.reject({ code: "unavailable" });
        if (requests >= 256) return Promise.reject({ code: "busy" });
        requests += 1;
        const cleanup = cleanupCommands.has(command);
        const operation = Promise.resolve().then(async () => {
          if (!cleanup) check();
          const params = remoteMemoryRequest(source, command, args);
          if (
            new TextEncoder().encode(JSON.stringify(params)).length >
            512 * 1024
          )
            memoryFailure("limit");
          // Cleanup always addresses the original helper; it cannot reopen a session.
          const captured = cleanup ? lease : await acquire();
          if (!captured) memoryFailure("unavailable");
          if (!cleanup) check();
          if (!captured.info.capabilities.includes("memory.manage"))
            memoryFailure("unsupported");
          if (
            command === "project_memory_detect_inputs" &&
            !captured.info.capabilities.includes("memory.detectInputs")
          ) {
            if (!cleanup) check();
            return {
              schema: 1,
              primaryBranch: "main",
              verifyCommands: null,
              agentsMdPath: null,
              warning: "olderHelper",
            } as T;
          }
          if (!cleanup) source.bindRoot(captured.info.workspace_root);
          const mapped = remoteMemoryRequest(source, command, args);
          if (
            new TextEncoder().encode(JSON.stringify(mapped)).length >
            512 * 1024
          )
            memoryFailure("limit");
          const id = nextRemoteRequestId();
          let response: RemoteResponse;
          try {
            response = await requestRemote(captured.info.session_id, {
              protocol: REMOTE_PROTOCOL_VERSION,
              id,
              method: "memory.manage",
              params: mapped,
            });
          } catch (error) {
            if (
              command === "project_memory_documents" &&
              typeof error === "string" &&
              /^remote helper did not reply within \d+ seconds$/.test(error)
            ) {
              check();
              memoryFailure("timeout");
            }
            // A disconnected helper has already retired all of its handles.
            if (cleanup && lost && error === "remote session not found")
              memoryFailure("cancelled");
            throw error;
          }
          if (
            response?.protocol !== REMOTE_PROTOCOL_VERSION ||
            response.id !== id ||
            typeof response.ok !== "boolean"
          )
            memoryFailure("unavailable");
          if (!response.ok) {
            const mappedError = remoteMemoryError(response.error);
            if (
              command === "project_memory_detect_inputs" &&
              "code" in mappedError &&
              (mappedError.code === "unsupported" ||
                mappedError.code === "invalidInput")
            ) {
              if (!cleanup) check();
              return {
                schema: 1,
                primaryBranch: "main",
                verifyCommands: null,
                agentsMdPath: null,
                warning: "olderHelper",
              } as T;
            }
            throw mappedError;
          }
          if (
            new TextEncoder().encode(JSON.stringify(response.result) ?? "")
              .length >
            8 * 1024 * 1024
          )
            memoryFailure("limit");
          const result = remoteMemoryResult(source, response.result);
          // Keep late open handles addressable so the original client can close them.
          if (!cleanup && !openCommands.has(command)) check();
          return result as T;
        });
        pending.add(operation);
        const settled = () => {
          requests -= 1;
          pending.delete(operation);
        };
        void operation.then(settled, settled);
        return operation;
      },
      release() {
        if (released) return Promise.resolve();
        if (closing) return closing;
        retired = true;
        closing = Promise.resolve()
          .then(async () => {
            await Promise.allSettled([...pending]);
            if (references === 1) {
              if (opening) {
                try {
                  await opening;
                } catch {
                  // Failed acquisition created no lease owned by this transport.
                }
              }
              if (lease) {
                if (!lease.releaseAndClose) memoryFailure("unavailable");
                await lease.releaseAndClose();
              }
              disposed = true;
              unsubscribe();
              source.dispose();
              owners -= 1;
            }
            references -= 1;
            released = true;
          })
          .catch((error: unknown) => {
            closing = null;
            throw error;
          });
        return closing;
      },
    });
  }
  return owner();
}
