// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DictationOverlay } from "./DictationOverlay";
import { bindDictation, toggleDictation, useDictation } from "./dictation";

vi.mock("@/modules/i18n", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));

it("shows the captured host, measures one stream and retires the meter", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "performance"] });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const close = vi.fn(async () => {});
  const connect = vi.fn();
  const stream = {} as MediaStream;
  vi.stubGlobal("AudioContext", class {
    createMediaStreamSource = () => ({ connect });
    createAnalyser = () => ({ getByteTimeDomainData: (array: Uint8Array) => array.fill(155) });
    resume = async () => {};
    close = close;
  });
  const node = document.createElement("div");
  const root = createRoot(node);
  const target = { leafId: 1, isAvailable: () => true, subscribe: () => () => {}, insert: vi.fn(), run: vi.fn() };
  const dispose = bindDictation(1, () => ({ target, destination: "server.test" }));
  try {
    const job = toggleDictation(1);
    if (!job) throw Error("missing capture");
    const stop = vi.fn();
    await act(async () => root.render(<DictationOverlay job={job} stream={() => stream} recording stop={stop} />));
    expect(node.textContent).toContain("server.test");
    await act(async () => { vi.advanceTimersByTime(1100); });
    expect(connect).toHaveBeenCalledOnce();
    expect(node.textContent).toContain("00:01");
    node.querySelectorAll("button")[0].click();
    expect(stop).toHaveBeenCalledOnce();
    node.querySelectorAll("button")[1].click();
    expect(useDictation.getState().job).toBeNull();
  } finally {
    await act(async () => root.unmount());
    dispose();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
  expect(close).toHaveBeenCalledOnce();
});
