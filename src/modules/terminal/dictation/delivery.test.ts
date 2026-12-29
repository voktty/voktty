import { expect, it, vi } from "vitest";
import { bindDictation, toggleDictation } from "./dictation";
import { pasteDictation, transcriptLine } from "./delivery";

const paste = vi.hoisted(() => vi.fn(() => true));
vi.mock("../lib/rendererPool", () => ({ pasteIntoLeaf: paste }));
vi.mock("@/modules/i18n", () => ({ t: (key: string) => key }));
vi.mock("sonner", () => ({ toast: { error: vi.fn() } }));

it("preserves spoken punctuation without PTY control keys", () => {
  expect(transcriptLine("  revisa\r\n'/a b'\t¿sí?\u2028fin\x1b\x7f\x9b")).toBe("revisa '/a b' ¿sí? fin");
  expect(transcriptLine("\r\n\x03")).toBe("");
});

it.each(["local", "remote.invalid"])("pastes once to %s and rejects a replaced PTY", (destination) => {
  let live = true;
  paste.mockClear();
  const target = {
    leafId: 23, isAvailable: () => live, subscribe: () => () => {},
    insert: vi.fn(), run: vi.fn(),
  };
  const dispose = bindDictation(23, () => ({ target, destination }));
  try {
    const job = toggleDictation(23);
    if (!job) throw Error("missing capture");
    expect(pasteDictation(job, "git status\r")).toBe(true);
    live = false;
    expect(pasteDictation(job, "late")).toBe(false);
    expect(paste).toHaveBeenCalledExactlyOnceWith(23, "git status");
    expect(target.run).not.toHaveBeenCalled();
    expect(target.insert).not.toHaveBeenCalled();
  } finally {
    dispose();
  }
});
