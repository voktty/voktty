import { beforeEach, expect, it, vi } from "vitest";
import { clipboardAttachment, uploadAttachments } from "./terminalAttachments";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const file = "/tmp/voktty-attachments-123/" + "a".repeat(64) + ".png";
beforeEach(() => invoke.mockReset().mockResolvedValue(file));

it("keeps local screenshots local and uploads only to the captured SSH session", async () => {
  invoke.mockResolvedValueOnce("/tmp/capture.png");
  expect(await clipboardAttachment({ kind: "local" }, () => true)).toBe("/tmp/capture.png ");
  expect(invoke).toHaveBeenLastCalledWith("terminal_clipboard_attachment", { sessionId: null });
  const ssh = {
    kind: "ssh" as const, root: "/", sessionId: 8,
    connection: { id: "fixture", host: "test.invalid", name: "test" },
  };
  expect(await clipboardAttachment(ssh, () => true)).toBe(file + " ");
  expect(invoke).toHaveBeenLastCalledWith("terminal_clipboard_attachment", { sessionId: 8 });
  expect(await clipboardAttachment(ssh, () => false)).toBe("");
  expect(invoke).toHaveBeenCalledTimes(2);
});

it("pastes only complete remote paths once, in drop order and without Enter", async () => {
  const paste = vi.fn(() => true);
  invoke.mockResolvedValueOnce(file).mockResolvedValueOnce(file + "x");
  await uploadAttachments(4, ["C:\\local.png", "/tmp/b"], () => true, paste);
  expect(invoke).toHaveBeenNthCalledWith(1, "terminal_upload_attachment", { sessionId: 4, path: "C:\\local.png" });
  expect(paste).toHaveBeenCalledExactlyOnceWith(file + " " + file + "x ");
});

it("retires a batch before the next file when the panel changes", async () => {
  const paste = vi.fn();
  let active = true;
  invoke.mockImplementationOnce(async () => { active = false; return file; });
  expect(await uploadAttachments(4, ["a", "b"], () => active, paste)).toBe(false);
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(paste).not.toHaveBeenCalled();
});

it("does not paste partial batches or shell text returned as paths", async () => {
  const paste = vi.fn();
  invoke.mockResolvedValueOnce(file).mockResolvedValueOnce(file + "; echo hi");
  await expect(uploadAttachments(4, ["a", "b"], () => true, paste)).rejects.toThrow();
  expect(paste).not.toHaveBeenCalled();
});
