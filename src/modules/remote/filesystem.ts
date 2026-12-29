import { IS_WINDOWS } from "@/lib/platform";
import {
  RemoteRequestError,
  requestRemoteResult,
  type RemoteSshConnection,
} from "./client";
import { isWslWorkspacePath, type WorkspaceEnv } from "@/modules/workspace";
import { toDirEntries, toFileStat } from "@/modules/ssh-native/adapt";
import { nativeHandleFor } from "@/modules/ssh-native/handles";
import { SshNativeCallError } from "@/modules/ssh-native/client";
import { parseRemotePath } from "@/modules/connections/model/remoteProjects";
import { liveRemoteSessionId } from "./sessionAliases";
import { recoverLostRemoteSession } from "./sessionManager";
import { isSessionLostError } from "./sessionPool";
import {
  sftpCanonicalize,
  sftpCreateDir,
  sftpCreateFile,
  sftpDelete,
  sftpReadBinary,
  sftpReadDir,
  sftpReadText,
  sftpRename,
  sftpStat,
  sftpWriteText,
} from "@/modules/ssh-native/client";

const REMOTE_LIST_DIR = "fs.readDir";
const REMOTE_READ_FILE = "fs.readFile";
const REMOTE_READ_BINARY_FILE = "fs.readBinaryFile";
const REMOTE_WRITE_FILE = "fs.writeFile";
const REMOTE_STAT = "fs.stat";
const REMOTE_CREATE_FILE = "fs.createFile";
const REMOTE_CREATE_DIR = "fs.createDir";
const REMOTE_RENAME = "fs.rename";
const REMOTE_DELETE = "fs.delete";

export type RemoteDirEntry = {
  name: string;
  kind: "file" | "dir" | "symlink";
  size: number;
  mtime: number;
};

export type RemoteFileText = {
  content: string;
  size: number;
  mtime: number;
};

export type RemoteFileBinary = {
  bytes: Uint8Array;
  size: number;
  mtime: number;
};

export type RemoteDocumentRead =
  | ({ kind: "text" } & RemoteFileText)
  | { kind: "binary"; size: number };

export type RemoteFileStat = {
  size: number;
  mtime: number;
  kind: "file" | "dir";
};

export type RemoteWorkspaceEnv = Extract<WorkspaceEnv, { kind: "ssh" }>;

function requireSession(env: RemoteWorkspaceEnv): number {
  if (env.sessionId === undefined) {
    throw new Error("remote workspace is not connected");
  }
  return env.sessionId;
}

function normalizePath(path: string): string {
  if (path.startsWith("remote://")) {
    const parsed = parseRemotePath(path);
    if (parsed) {
      return parsed.hostPath.replace(/\\/g, "/").replace(/\/+/g, "/");
    }
  }
  return path.replace(/\\/g, "/").replace(/\/+/g, "/");
}

export function isWindowsLocalPath(path: string): boolean {
  return /^[a-zA-Z]:[/\\]|^\\\\/.test(path);
}

const SSH_ENVIRONMENT_PREFIX = "voktty-ssh-";

/**
 * Whether a `remote://` path names this SSH workspace's host. A path that
 * belongs to another saved connection must never be resolved against the
 * active one, or a host path is read or written on the wrong machine. Legacy
 * environment ids that do not encode a connection id keep the old behavior.
 */
export function remotePathBelongsTo(
  env: RemoteWorkspaceEnv,
  path: string,
): boolean {
  const parsed = parseRemotePath(path);
  if (!parsed) return false;
  if (!parsed.environmentId.startsWith(SSH_ENVIRONMENT_PREFIX)) return true;
  try {
    return (
      decodeURIComponent(
        parsed.environmentId.slice(SSH_ENVIRONMENT_PREFIX.length),
      ) === env.connection.id
    );
  } catch {
    return false;
  }
}

export function isPathInRemoteWorkspace(
  env: WorkspaceEnv | undefined,
  path: string,
): env is RemoteWorkspaceEnv {
  if (!env || env.kind !== "ssh") return false;
  if (path.startsWith("remote://")) return remotePathBelongsTo(env, path);
  if (isWindowsLocalPath(path)) return false;
  return path.startsWith("/") || path === "." || !path.includes(":");
}

export function isPathInWorkspace(
  env: WorkspaceEnv | undefined,
  path: string,
): boolean {
  if (!env || env.kind === "local") {
    if (isWindowsLocalPath(path)) return true;
    if (path.startsWith("/") || path === ".") {
      return !IS_WINDOWS;
    }
    return true;
  }
  if (env.kind === "wsl") return isWslWorkspacePath(path);
  return isPathInRemoteWorkspace(env, path);
}

/**
 * Whether `path` falls under the session's current `env.root` — the
 * explorer's "did the remote cwd leave the scoped session root" check.
 *
 * Deliberately distinct from `isPathInWorkspace`: that one only asks "does
 * this look like a path this environment's backend should handle" for
 * fs-operation routing (fetch/create/rename/delete) and must stay permissive
 * for any absolute remote path, or navigating outside the tracked root would
 * wrongly fall back to the local filesystem. This one gates whether
 * `prepareRemoteExplorerEnv` needs to widen the session instead.
 */
export function isPathWithinRemoteRoot(
  env: RemoteWorkspaceEnv,
  path: string,
): boolean {
  const root = normalizePath(env.root).replace(/\/+$/, "") || "/";
  if (root === "/") return true;
  const candidate = normalizePath(path);
  if (candidate === "." || candidate === root) return true;
  return candidate.startsWith(`${root}/`);
}

export function remoteRelativePath(
  env: RemoteWorkspaceEnv,
  path: string,
): string {
  const root = normalizePath(env.root).replace(/\/+$/, "") || "/";
  const candidate = normalizePath(path);
  if (candidate === "." || candidate === root) return ".";
  const prefix = root === "/" ? "/" : `${root}/`;
  if (candidate.startsWith(prefix)) {
    return candidate.slice(prefix.length) || ".";
  }
  return candidate;
}

export function remoteConnection(
  env: RemoteWorkspaceEnv,
): RemoteSshConnection {
  return env.connection;
}

/**
 * Pick the backend once per call and run the matching implementation.
 *
 * One dispatcher rather than a guard inside every operation, and the helper
 * stays the default: `nativeHandleFor` only answers when the preference asks
 * for the native backend and its handle actually opened.
 */
function withRemoteBackend<A extends unknown[], T>(
  native: (handle: string, ...args: A) => Promise<T>,
  helper: (env: RemoteWorkspaceEnv, ...args: A) => Promise<T>,
  retryAfterRecovery = true,
): (env: RemoteWorkspaceEnv, ...args: A) => Promise<T> {
  return async (env, ...args) => {
    const handle = await nativeHandleFor(env);
    return handle === undefined
      ? withLostSessionRecovery(env, retryAfterRecovery, () =>
          helper(env, ...args),
        )
      : native(handle, ...args);
  };
}

/**
 * Runs a helper request and, when the helper session turns out to be lost,
 * reopens it for the same profile and root. Requests made with the stale id
 * then reach the replacement, so the workspace keeps working after a dropped
 * connection without a manual reconnect. Only idempotent operations retry
 * here: a create, rename or delete may have reached the host before the
 * session dropped, so it reports the original failure and the next attempt
 * runs on the recovered session.
 */
export async function withLostSessionRecovery<T>(
  env: RemoteWorkspaceEnv,
  retry: boolean,
  run: () => Promise<T>,
): Promise<T> {
  const attempted = env.sessionId === undefined
    ? undefined
    : liveRemoteSessionId(env.sessionId);
  try {
    return await run();
  } catch (reason) {
    if (attempted === undefined || !isSessionLostError(reason)) throw reason;
    try {
      await recoverLostRemoteSession(
        attempted,
        env.connection.id,
        env.connection,
        env.root,
      );
    } catch {
      throw reason;
    }
    if (!retry) throw reason;
    return run();
  }
}

function validCanonicalPathInput(path: string): boolean {
  return (
    path.length > 0 &&
    path.length <= 32768 &&
    new TextEncoder().encode(path).length <= 32768 &&
    !Array.from(path).some((character) => {
      const code = character.charCodeAt(0);
      return code < 32 || (code >= 127 && code <= 159);
    })
  );
}

export async function remoteCanonicalize(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<string> {
  if (!validCanonicalPathInput(path)) {
    throw new Error("Invalid remote canonicalization path.");
  }
  const handle = await nativeHandleFor(env);
  const result: unknown =
    handle === undefined
      ? (
          await withLostSessionRecovery(env, true, () =>
            requestRemoteResult<{ path: unknown }>(
              requireSession(env),
              "fs.canonicalize",
              {
                path: remoteRelativePath(env, path),
              },
            ),
          )
        )?.path
      : await sftpCanonicalize(handle, parseRemotePath(path)?.hostPath ?? path);
  if (
    typeof result !== "string" ||
    !validCanonicalPathInput(result) ||
    (!result.startsWith("/") && !/^[a-zA-Z]:[\\/]|^\\\\/.test(result)) ||
    result
      .replace(/\\/g, "/")
      .split("/")
      .some((part) => part === "." || part === "..")
  ) {
    throw new Error("Invalid remote canonicalization response.");
  }
  return result;
}

async function helperReadDir(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<RemoteDirEntry[]> {
  const result = await requestRemoteResult<{
    entries: Array<{
      name: string;
      kind: "directory" | "file" | "symlink";
      size: number;
      mtime: number;
    }>;
  }>(requireSession(env), REMOTE_LIST_DIR, {
    path: remoteRelativePath(env, path),
  });
  return result.entries.map((entry) => ({
    name: entry.name,
    kind: entry.kind === "directory" ? "dir" : entry.kind,
    size: entry.size,
    mtime: entry.mtime,
  }));
}

export const remoteReadDir = withRemoteBackend(
  async (handle, path: string) =>
    toDirEntries(await sftpReadDir(handle, normalizePath(path))),
  helperReadDir,
);

function helperReadFile(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<RemoteFileText> {
  return requestRemoteResult<RemoteFileText>(requireSession(env), REMOTE_READ_FILE, {
    path: remoteRelativePath(env, path),
  });
}

export const remoteReadFile = withRemoteBackend(
  async (handle, path: string): Promise<RemoteFileText> => {
    const norm = normalizePath(path);
    const content = await sftpReadText(handle, norm);
    const stat = await sftpStat(handle, norm);
    return { content, size: stat.size, mtime: stat.modifiedMs ?? 0 };
  },
  helperReadFile,
);

function decodeBase64Bytes(contentBase64: string): Uint8Array {
  const decoded = globalThis.atob(contentBase64);
  const bytes = new Uint8Array(decoded.length);
  for (let index = 0; index < decoded.length; index += 1) {
    bytes[index] = decoded.charCodeAt(index);
  }
  return bytes;
}

async function helperReadBinaryFile(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<RemoteFileBinary> {
  const result = await requestRemoteResult<{
    contentBase64: string;
    size: number;
    mtime: number;
  }>(requireSession(env), REMOTE_READ_BINARY_FILE, {
    path: remoteRelativePath(env, path),
  });
  const bytes = decodeBase64Bytes(result.contentBase64);
  if (bytes.length !== result.size) {
    throw new Error("remote binary response size mismatch");
  }
  return { bytes, size: result.size, mtime: result.mtime };
}

export const remoteReadBinaryFile = withRemoteBackend(
  async (handle, path: string): Promise<RemoteFileBinary> => {
    const norm = normalizePath(path);
    const bytes = decodeBase64Bytes(await sftpReadBinary(handle, norm));
    const stat = await sftpStat(handle, norm);
    return { bytes, size: bytes.length, mtime: stat.modifiedMs ?? 0 };
  },
  helperReadBinaryFile,
);

/** Both backends report "this is not text" with their own error shape. */
function isBinaryFileError(error: unknown): boolean {
  if (error instanceof RemoteRequestError) return error.code === "binary_file";
  if (error instanceof SshNativeCallError) return error.code === "binary_file";
  return false;
}

export async function remoteReadDocument(
  env: RemoteWorkspaceEnv,
  path: string,
  preferBinary = false,
): Promise<RemoteDocumentRead> {
  if (preferBinary) {
    const stat = await remoteStat(env, path);
    return { kind: "binary", size: stat.size };
  }
  try {
    return { kind: "text", ...(await remoteReadFile(env, path)) };
  } catch (error) {
    if (!isBinaryFileError(error)) {
      throw error;
    }
    const stat = await remoteStat(env, path);
    return { kind: "binary", size: stat.size };
  }
}

async function helperWriteFile(
  env: RemoteWorkspaceEnv,
  path: string,
  content: string,
): Promise<number> {
  await requestRemoteResult<{ path: string }>(requireSession(env), REMOTE_WRITE_FILE, {
    path: remoteRelativePath(env, path),
    content,
  });
  return (await remoteStat(env, path)).mtime;
}

export const remoteWriteFile = withRemoteBackend(
  async (handle, path: string, content: string) => {
    const norm = normalizePath(path);
    await sftpWriteText(handle, norm, content);
    return (await sftpStat(handle, norm)).modifiedMs ?? 0;
  },
  helperWriteFile,
  false,
);

function helperStat(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<RemoteFileStat> {
  return requestRemoteResult<RemoteFileStat>(requireSession(env), REMOTE_STAT, {
    path: remoteRelativePath(env, path),
  });
}

export const remoteStat = withRemoteBackend(
  async (handle, path: string) =>
    toFileStat(await sftpStat(handle, normalizePath(path))),
  helperStat,
);

function helperCreateFile(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<void> {
  return requestRemoteResult(requireSession(env), REMOTE_CREATE_FILE, {
    path: remoteRelativePath(env, path),
  }).then(() => undefined);
}

export const remoteCreateFile = withRemoteBackend(
  (handle, path: string) =>
    sftpCreateFile(handle, normalizePath(path)).then(() => undefined),
  helperCreateFile,
  false,
);

function helperCreateDir(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<void> {
  return requestRemoteResult(requireSession(env), REMOTE_CREATE_DIR, {
    path: remoteRelativePath(env, path),
  }).then(() => undefined);
}

export const remoteCreateDir = withRemoteBackend(
  (handle, path: string) =>
    sftpCreateDir(handle, normalizePath(path)).then(() => undefined),
  helperCreateDir,
  false,
);

function helperRename(
  env: RemoteWorkspaceEnv,
  from: string,
  to: string,
): Promise<void> {
  return requestRemoteResult(requireSession(env), REMOTE_RENAME, {
    from: remoteRelativePath(env, from),
    to: remoteRelativePath(env, to),
  }).then(() => undefined);
}

export const remoteRename = withRemoteBackend(
  (handle, from: string, to: string) =>
    sftpRename(handle, normalizePath(from), normalizePath(to)).then(
      () => undefined,
    ),
  helperRename,
  false,
);

function helperDelete(
  env: RemoteWorkspaceEnv,
  path: string,
): Promise<void> {
  return requestRemoteResult(requireSession(env), REMOTE_DELETE, {
    path: remoteRelativePath(env, path),
  }).then(() => undefined);
}

export const remoteDelete = withRemoteBackend(
  (handle, path: string) =>
    sftpDelete(handle, normalizePath(path)).then(() => undefined),
  helperDelete,
  false,
);
