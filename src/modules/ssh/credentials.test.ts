import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, it, vi } from "vitest";
import { resolveSshCredentials, saveSshCredentials } from "./credentials";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const ipc = vi.mocked(invoke);
const profile = {
  host: "test.invalid",
  password: " password ",
  proxy: {
    enabled: true, proxyType: "socks5" as const, host: "localhost",
    port: 1080, password: " proxy secret ",
  },
};

beforeEach(() => {
  ipc.mockReset();
});

it("keeps passwords out of preferences and binds them to the destination", async () => {
  const persist = vi.fn().mockResolvedValue(undefined);
  const saved = await saveSshCredentials(profile, persist);
  const record = ipc.mock.calls[0][1] as { password: string };
  expect(JSON.stringify(persist.mock.calls)).not.toContain("password");
  expect(JSON.stringify(saved)).not.toContain("proxy secret");
  ipc.mockResolvedValue(record.password);
  expect(await resolveSshCredentials(saved)).toMatchObject(profile);
  await expect(resolveSshCredentials({ ...saved, host: "other.invalid" })).rejects.toThrow("destination");
});

it("discards the new secret on a failed write and retains the old one", async () => {
  await expect(saveSshCredentials(profile, async () => {
    throw new Error("write failed");
  }, "old")).rejects.toThrow("write failed");
  const entry = ipc.mock.calls[0][1] as { account: string };
  expect(entry.account).not.toBe("old");
  expect(ipc).toHaveBeenLastCalledWith("secrets_delete", {
    service: "voktty-ssh", account: entry.account,
  });
});
