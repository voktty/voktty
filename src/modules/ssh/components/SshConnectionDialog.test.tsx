// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { SshConnectionDialog } from "./SshConnectionDialog";

const mocks = vi.hoisted(() => ({ pick: vi.fn(), add: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.pick }));
vi.mock("../sshStore", () => ({ addSshConnection: mocks.add }));
vi.mock("@/modules/i18n", () => ({ t: (key: string) => key, useTranslation: () => ({ t: (key: string) => key }) }));

it("keeps the selected key editable and connects with the saved profile", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const onSaved = vi.fn();
  const button = (label: string) => Array.from(document.querySelectorAll("button"))
    .find((el) => el.textContent === label) as HTMLButtonElement;
  const input = (id: string) => document.getElementById(id) as HTMLInputElement;
  const type = (id: string, value: string) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input(id), value);
    input(id).dispatchEvent(new Event("input", { bubbles: true }));
  };
  try {
    await act(async () => root.render(
      <SshConnectionDialog open onOpenChange={vi.fn()} onSaved={onSaved} />,
    ));
    mocks.pick.mockResolvedValueOnce("C:/my keys/server.pem").mockResolvedValueOnce(null);
    await act(async () => button("common.browse").click());
    expect(input("ssh-key").value).toBe("C:/my keys/server.pem");
    await act(async () => button("common.browse").click());
    expect(input("ssh-key").value).toBe("C:/my keys/server.pem");
    await act(async () => {
      type("ssh-host", "test.invalid");
      type("ssh-key", "~/.ssh/id_ed25519");
    });
    mocks.add.mockImplementation(async (profile) => ({ ...profile, id: "saved" }));
    await act(async () => button("ssh.dialog.saveAndConnect").click());
    expect(onSaved).toHaveBeenCalledWith(expect.objectContaining({
      id: "saved", identityFile: "~/.ssh/id_ed25519",
    }), true);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
