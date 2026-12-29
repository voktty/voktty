import { describe, expect, it, vi } from "vitest";
import {
  finishExplorerDrag,
  resolveExplorerMoveTarget,
} from "./useExplorerDnd";

const directories = new Set(["/repo/src", "/repo/src/components"]);
const isDir = (path: string) => directories.has(path);

describe("resolveExplorerMoveTarget", () => {
  it("moves onto a hovered directory", () => {
    expect(
      resolveExplorerMoveTarget(
        "/repo/file.ts",
        "/repo",
        "/repo/src",
        true,
        isDir,
      ),
    ).toBe("/repo/src");
  });

  it("uses the parent when hovering a file", () => {
    expect(
      resolveExplorerMoveTarget(
        "/repo/file.ts",
        "/repo",
        "/repo/src/index.ts",
        true,
        isDir,
      ),
    ).toBe("/repo/src");
  });

  it("uses the root only over empty explorer space", () => {
    expect(
      resolveExplorerMoveTarget(
        "/repo/src/file.ts",
        "/repo",
        null,
        true,
        isDir,
      ),
    ).toBe("/repo");
  });

  it("does not turn a terminal hover into a root move", () => {
    expect(
      resolveExplorerMoveTarget(
        "/repo/src/file.ts",
        "/repo",
        null,
        false,
        isDir,
      ),
    ).toBeNull();
  });

  it("rejects no-op and recursive directory moves", () => {
    expect(
      resolveExplorerMoveTarget(
        "/repo/src/file.ts",
        "/repo",
        "/repo/src",
        true,
        isDir,
      ),
    ).toBeNull();
    expect(
      resolveExplorerMoveTarget(
        "/repo/src",
        "/repo",
        "/repo/src/components",
        true,
        isDir,
      ),
    ).toBeNull();
  });
});

describe("finishExplorerDrag", () => {
  it("passes a terminal selection as one ordered batch", () => {
    const target = {
      updateTarget: vi.fn(), dropPath: vi.fn(), clearTarget: vi.fn(),
      dropTerminalBatch: vi.fn(() => true), dropExplorerPath: vi.fn(),
    };
    const source = { workspace: { kind: "local" as const }, isCurrent: () => true };
    finishExplorerDrag(true, "/a", 3, 5, null, target, vi.fn(), new Set(["/a", "/b"]), source);
    expect(target.dropTerminalBatch).toHaveBeenCalledExactlyOnceWith(["/a", "/b"], 3, 5, source);
    expect(target.dropExplorerPath).not.toHaveBeenCalled();
    expect(target.clearTarget).toHaveBeenCalledTimes(1);
  });

  it("uses a terminal-targeted drop without moving the explorer item", () => {
    const pathDropTarget = {
      updateTarget: vi.fn(() => true),
      dropPath: vi.fn(() => true),
      dropExplorerPath: vi.fn(() => true),
      clearTarget: vi.fn(),
    };
    const onMove = vi.fn();
    const sourceContext = {
      workspace: { kind: "local" as const },
      isCurrent: () => true,
    };

    finishExplorerDrag(
      true,
      "/repo/file.ts",
      100,
      200,
      null,
      pathDropTarget,
      onMove,
      undefined,
      sourceContext,
    );

    expect(pathDropTarget.dropExplorerPath).toHaveBeenCalledWith(
      "/repo/file.ts",
      100,
      200,
      sourceContext.workspace,
      sourceContext.isCurrent,
    );
    expect(pathDropTarget.clearTarget).toHaveBeenCalledOnce();
    expect(onMove).not.toHaveBeenCalled();
  });

  it("moves multiple selected items when dragging one of them", () => {
    const onMove = vi.fn();
    const selected = new Set(["/repo/a.ts", "/repo/b.ts", "/repo/c.ts"]);

    finishExplorerDrag(
      true,
      "/repo/a.ts",
      100,
      200,
      "/repo/src",
      undefined,
      onMove,
      selected,
    );

    expect(onMove).toHaveBeenCalledTimes(3);
    expect(onMove).toHaveBeenCalledWith("/repo/a.ts", "/repo/src");
    expect(onMove).toHaveBeenCalledWith("/repo/b.ts", "/repo/src");
    expect(onMove).toHaveBeenCalledWith("/repo/c.ts", "/repo/src");
  });
});
