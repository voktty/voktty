import { invoke } from "@tauri-apps/api/core";
import type { SshConnectionConfig } from "@/modules/workspace";

const service = "voktty-ssh";

function destination(c: SshConnectionConfig) {
  const p = c.proxy;
  return JSON.stringify([
    c.host, c.port ?? 22, c.user, c.authType, c.identityFile, c.extraArgs,
    p?.enabled, p?.proxyType, p?.host, p?.port, p?.user,
  ]);
}

export async function resolveSshCredentials<T extends SshConnectionConfig>(profile: T): Promise<T> {
  const account = profile.credentialId;
  if (!account) return profile;
  const raw = await invoke<string | null>("secrets_get", { service, account });
  if (!raw) throw new Error("Missing SSH credentials. Edit and save the connection again.");
  const data = JSON.parse(raw);
  if (data.destination !== destination(profile)) {
    throw new Error("SSH credentials belong to a different destination.");
  }
  return {
    ...profile,
    password: data.password,
    passphrase: data.passphrase,
    proxy: profile.proxy && { ...profile.proxy, password: data.proxyPassword },
  };
}

export async function removeSshCredentials(account?: string) {
  if (account) await invoke("secrets_delete", { service, account });
}

export async function saveSshCredentials<T extends SshConnectionConfig>(
  profile: T,
  persist: (safe: T) => Promise<void>,
  previous?: string,
): Promise<T> {
  const { password, passphrase, proxy } = profile;
  const proxyPassword = proxy?.password;
  const credentialId = password || passphrase || proxyPassword ? crypto.randomUUID() : undefined;
  const safe = {
    ...profile, credentialId, password: undefined, passphrase: undefined,
    proxy: proxy && { ...proxy, password: undefined },
  };
  if (credentialId) {
    await invoke("secrets_set", {
      service, account: credentialId,
      password: JSON.stringify({ destination: destination(profile), password, passphrase, proxyPassword }),
    });
  }
  try {
    await persist(safe);
  } catch (error) {
    await removeSshCredentials(credentialId);
    throw error;
  }
  await removeSshCredentials(previous);
  return safe;
}
