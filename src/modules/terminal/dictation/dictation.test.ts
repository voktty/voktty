import { expect, it, vi } from "vitest";
import { bindDictation, dismissDictation, toggleDictation, useDictation } from "./dictation";

vi.mock("@/modules/i18n", () => ({ t: (key: string) => key }));
vi.mock("sonner", () => ({ toast: { error: vi.fn() } }));

it("retires the job on pane disposal, even if the leaf id is reused", () => {
  const target = {
    leafId: 7, isAvailable: () => true, subscribe: () => () => {},
    insert: vi.fn(), run: vi.fn(),
  };
  const bind = () => bindDictation(7, () => ({ target, destination: "host" }));
  const release = bind();
  const first = toggleDictation(7);
  expect(first?.current()).toBe(true);
  release();
  expect(first?.current()).toBe(false);
  const close = bind();
  const second = toggleDictation(7);
  if (first) dismissDictation(first);
  expect(second?.current()).toBe(true);
  close();
  expect(useDictation.getState().job).toBeNull();
});
