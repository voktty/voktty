import { useCallback, useLayoutEffect } from "react";
import { toast } from "sonner";
import { STT_PROVIDER_LABELS } from "@/modules/ai/config";
import { useWhisperRecording } from "@/modules/ai/hooks/useWhisperRecording";
import { t } from "@/modules/i18n";
import { pasteIntoLeaf } from "../lib/rendererPool";
import { type Dictation, dismissDictation, useDictation } from "./dictation";

export default function DictationSession({ job }: { job: Dictation }) {
  const captureCurrent = useCallback(() => job.current, [job]);
  const onResult = useCallback((text: string) => {
    const line = text.replace(/[\x00-\x1f\x7f-\x9f\u2028\u2029]+/g, " ").trim();
    if (line && job.current()) pasteIntoLeaf(job.target.leafId, line);
  }, [job]);
  const { start, stop, cancel, state, supported, hasKey, sttProvider } =
    useWhisperRecording({ captureCurrent, onResult });

  useLayoutEffect(() => {
    if (!job.current()) {
      dismissDictation(job);
      return;
    }
    const unsubscribe = job.target.subscribe(() => {
      if (!job.current()) dismissDictation(job);
    });
    let mounted = true;
    queueMicrotask(() => {
      if (!mounted) return;
      if (!job.current() || !supported || !hasKey) {
        if (job.current()) toast.error(!supported ? t("feedback.microphoneAccessFailed")
          : t("ai.voiceNeedsKey", { provider: STT_PROVIDER_LABELS[sttProvider] }));
        dismissDictation(job);
        return;
      }
      void start().finally(() => dismissDictation(job));
    });
    return () => {
      mounted = false;
      unsubscribe();
      cancel();
    };
  }, [job, start, cancel, supported, hasKey, sttProvider]);

  useLayoutEffect(() => {
    if (state !== "idle" && job.current()) {
      useDictation.setState({ phase: state, stop: state === "recording" ? stop : undefined });
    }
  }, [job, state, stop]);
  return null;
}
