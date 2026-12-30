import { create } from "zustand";
import { toast } from "sonner";
import { t } from "@/modules/i18n";
import type { TerminalInputTarget } from "../lib/useTerminalSession";

type Capture = () => { target: TerminalInputTarget; destination: string } | null;
const panes = new Map<number, Capture>();

export function bindDictation(leafId: number, capture: Capture) {
  panes.set(leafId, capture);
  return () => {
    if (panes.get(leafId) !== capture) return;
    panes.delete(leafId);
    const { job } = useDictation.getState();
    if (job?.target.leafId === leafId) dismissDictation(job);
  };
}

export type Dictation = {
  review?: boolean;
  target: TerminalInputTarget;
  destination: string;
  current: () => boolean;
};

type State = {
  job: Dictation | null;
  phase: "idle" | "starting" | "recording" | "transcribing" | "review";
  stop?: () => void;
};

export const useDictation = create<State>(() => ({ job: null, phase: "idle" }));

export function dismissDictation(job: Dictation) {
  if (useDictation.getState().job === job) {
    useDictation.setState({ job: null, phase: "idle", stop: undefined });
  }
}

export function toggleDictation(leafId: number, review = false) {
  const { job, stop } = useDictation.getState();
  if (job) {
    if (job.target.leafId === leafId && stop) stop();
    else dismissDictation(job);
    return;
  }
  const pane = panes.get(leafId)?.();
  if (!pane) {
    toast.error(t("editor.terminalNoActive"));
    return;
  }
  const session: Dictation = {
    review,
    ...pane,
    current: () => useDictation.getState().job === session && pane.target.isAvailable(),
  };
  useDictation.setState({ job: session, phase: "starting" });
  return session;
}
