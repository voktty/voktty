import { expect, it } from "vitest";
import { shouldDisableShortcut } from "@/modules/shortcuts/lib/shortcutScope";
import { SHORTCUTS } from "@/modules/shortcuts/shortcuts";

it("reserves dictation for a focused terminal and leaves AltGr text alone", () => {
  const id = "terminal.dictate";
  const binding = SHORTCUTS.find((entry) => entry.id === id)?.defaultBindings[0];
  expect(binding).toMatchObject({ alt: true, key: "m" });
  const disabled = (focused: boolean, activeTabKind: string, altGr = false) =>
    shouldDisableShortcut({
      id, activeTabKind,
      event: { target: { closest: () => focused }, getModifierState: () => altGr } as unknown as KeyboardEvent,
    });
  expect(disabled(true, "terminal")).toBe(false);
  expect(disabled(false, "terminal")).toBe(true);
  expect(disabled(true, "harness")).toBe(true);
  expect(disabled(true, "terminal", true)).toBe(true);
});
