import { lazyDialog } from "@/components/lazyDialog";

export * from "./types";
export * from "./serialApi";

export const SerialConnectModal = lazyDialog(
  async () => (await import("./components/SerialConnectModal")).SerialConnectModal,
);

export * from "./components/SerialControlPill";
