import { useCallback, useLayoutEffect, useState } from "react";
import { DictationReview } from "./DictationReview";
import { toast } from "sonner";
import { STT_PROVIDER_LABELS } from "@/modules/ai/config";
import { useWhisperRecording } from "@/modules/ai/hooks/useWhisperRecording";
import { t } from "@/modules/i18n";
import { pasteDictation } from "./delivery";
import { DictationOverlay } from "./DictationOverlay";
import { type Dictation, dismissDictation, useDictation } from "./dictation";

export default function DictationSession({ job }: { job: Dictation }) {
  const [original, setOriginal] = useState("");
  const captureCurrent = useCallback(() => job.current, [job]);
  const onResult = useCallback((text: string) => {
    if (job.review && job.current() && text.trim()) {
      setOriginal(text);
      useDictation.setState({ phase: "review", stop: undefined });
      return;
    }
    pasteDictation(job, text);
  }, [job]);
  const { start, stop, cancel, stream, state, supported, hasKey, sttProvider } =
    useWhisperRecording({ captureCurrent, onResult });

  useLayoutEffect(() => {
    if (!job.current()) {
      dismissDictation(job);
      return;
    }
    const unsubscribe = job.target.subscribe(() => {
      if (!job.current()) dismissDictation(job);
    });
    const handleEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !job.current()) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      dismissDictation(job);
    };
    window.addEventListener("keydown", handleEscape, true);
    let mounted = true;
    queueMicrotask(() => {
      if (!mounted || useDictation.getState().phase === "review") return;
      if (!job.current() || !supported || !hasKey) {
        if (job.current()) toast.error(!supported ? t("feedback.microphoneAccessFailed")
          : t("ai.voiceNeedsKey", { provider: STT_PROVIDER_LABELS[sttProvider] }));
        dismissDictation(job);
        return;
      }
      void start().finally(() => {
        if (useDictation.getState().phase !== "review") dismissDictation(job);
      });
    });
    return () => {
      mounted = false;
      window.removeEventListener("keydown", handleEscape, true);
      unsubscribe();
      cancel();
    };
  }, [job, start, cancel, supported, hasKey, sttProvider]);

  useLayoutEffect(() => {
    if (state !== "idle" && job.current()) {
      useDictation.setState({ phase: state, stop: state === "recording" ? stop : undefined });
    }
  }, [job, state, stop]);
  if (original) return <DictationReview job={job} original={original} />;
  return state === "idle" ? null : (
    <DictationOverlay job={job} stream={stream} stop={stop} recording={state === "recording"} />
  );
}
