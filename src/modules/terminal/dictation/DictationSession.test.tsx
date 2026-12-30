// @vitest-environment happy-dom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DictationButton } from "./DictationButton";
import DictationSession from "./DictationSession";
import { bindDictation, toggleDictation, useDictation } from "./dictation";

const generateText = vi.hoisted(() => vi.fn());
vi.mock("../copilot/generateTerminalCommand", () => ({
  terminalModel: async () => ({ model: "test", generateText }),
}));

const paste = vi.hoisted(() => vi.fn(() => true));
vi.mock("../lib/rendererPool", () => ({ pasteIntoLeaf: paste }));
vi.mock("@/modules/i18n", () => ({ t: String, useTranslation: () => ({ t: String }) }));
vi.mock("@/modules/ai/store/chatStore", () => ({
  useChatStore: Object.assign((select: (state: unknown) => unknown) =>
    select({ apiKeys: {}, selectedModelId: "test" }), { getState: () => ({ apiKeys: {} }) }),
}));
vi.mock("@/modules/settings/preferences", () => ({
  usePreferencesStore: Object.assign(() => "browser", { getState: () => ({ sttProvider: "browser" }) }),
}));

function Pane() {
  const job = useDictation((state) => state.job);
  return <><DictationButton leafId={7} />{job && <DictationSession job={job} />}</>;
}

it("pastes once in the original CLI and drops late results after Escape or reconnect", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let finish = () => {};
  const abort = vi.fn();
  vi.stubGlobal("SpeechRecognition", class {
    abort = abort;
    onresult?: (event: unknown) => void;
    onend?: () => void;
    start() {
      const { onresult, onend } = this;
      finish = () => {
        onresult?.({ resultIndex: 0, results: [{ isFinal: true, 0: { transcript: "describe\nthis\r" } }] });
        onend?.();
      };
    }
    stop() { finish(); }
  });
  const node = document.createElement("div");
  const root = createRoot(node);
  let live = true;
  let invalidate = () => {};
  const target = {
    leafId: 7, isAvailable: () => live, insert: vi.fn(), run: vi.fn(),
    subscribe: (cb: () => void) => { invalidate = cb; return () => {}; },
  };
  const dispose = bindDictation(7, () => ({ target, destination: "ssh.test" }));
  try {
    await act(async () => root.render(<StrictMode><Pane /></StrictMode>));
    const button = node.querySelector("button")!;
    const click = () => act(async () => button.click());
    await click();
    expect(useDictation.getState().phase).toBe("recording");
    await click();
    expect(paste).toHaveBeenCalledWith(7, "describe this");
    await act(async () => { toggleDictation(7, true); });
    await click();
    expect(generateText).not.toHaveBeenCalled();
    expect(paste).toHaveBeenCalledOnce();
    const improve = node.querySelectorAll("button")[1];
    const original = node.querySelector("textarea")!.value;
    generateText.mockRejectedValueOnce(Error("offline"));
    await act(async () => improve.click());
    expect(node.querySelector("textarea")!.value).toBe(original);
    generateText.mockResolvedValueOnce({ text: "revised\ntext" });
    await act(async () => improve.click());
    expect(generateText).toHaveBeenLastCalledWith(expect.objectContaining({ prompt: original }));
    expect(paste).toHaveBeenCalledOnce();
    await act(async () => node.querySelectorAll("button")[4].click());
    expect(paste).toHaveBeenLastCalledWith(7, "revised text");
    await click();
    const esc = new KeyboardEvent("keydown", { key: "Escape", cancelable: true });
    await act(async () => { window.dispatchEvent(esc); });
    expect(esc.defaultPrevented).toBe(true);
    finish();
    await click();
    live = false;
    await act(async () => invalidate());
    finish();
    expect(abort).toHaveBeenCalledTimes(2);
    expect(paste).toHaveBeenCalledTimes(2);
    expect(target.run).not.toHaveBeenCalled();
    expect(useDictation.getState().job).toBeNull();
  } finally {
    await act(async () => root.unmount());
    dispose();
    vi.unstubAllGlobals();
  }
});
