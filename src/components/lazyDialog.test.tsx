// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { lazyDialog } from "@/components/lazyDialog";

it("loads on first open and keeps the dialog mounted through close and reopen", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const load = vi.fn(async () =>
    ({ open, label }: { open: boolean; label: string }) => (
      <div hidden={!open}>{label}</div>
    ),
  );
  const Dialog = lazyDialog(load);
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (open: boolean) =>
    act(async () => root.render(<Dialog open={open} label="example" />));
  try {
    await render(false);
    expect(load).not.toHaveBeenCalled();
    await render(true);
    const node = container.firstElementChild;
    expect(node?.textContent).toBe("example");
    await render(false);
    expect(node?.hasAttribute("hidden")).toBe(true);
    await render(true);
    expect(container.firstElementChild).toBe(node);
    expect(load).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
