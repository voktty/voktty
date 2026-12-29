import { describe, expect, it } from "vitest";
import { attachmentRoute } from "./attachmentRoute";

const local = { kind: "local" } as const;
const ssh = {
  kind: "ssh" as const, root: "/srv", sessionId: 7,
  connection: { id: "one", name: "One", host: "test.invalid" },
};

describe("terminal attachments", () => {
  it("uses the SSH session without pasting Windows paths", () => {
    expect(attachmentRoute(local, ssh, ["C:\\Users\\a.png"])).toEqual({ kind: "upload", sessionId: 7 });
    expect(attachmentRoute(local, local, ["/tmp/a.png"])).toEqual({ kind: "paste", text: "/tmp/a.png " });
  });

  it("quotes same-host explorer paths for the remote shell", () => {
    expect(attachmentRoute(ssh, { ...ssh, sessionId: 8 }, ["/a b", "/x'y"])).toEqual({
      kind: "paste", text: "'/a b' '/x'\\''y' ",
    });
  });

  it("rejects stale targets, control characters, other hosts and oversized batches", () => {
    expect(attachmentRoute(local, undefined, ["a"]).kind).toBe("blocked");
    expect(attachmentRoute(local, { ...ssh, sessionId: undefined }, ["a"]).kind).toBe("blocked");
    expect(attachmentRoute(ssh, ssh, ["/a\nb"]).kind).toBe("blocked");
    expect(attachmentRoute(ssh, { ...ssh, connection: { ...ssh.connection, host: "other" } }, ["/a"]).kind).toBe("blocked");
    expect(attachmentRoute(local, ssh, Array(11).fill("a")).kind).toBe("blocked");
  });
});
