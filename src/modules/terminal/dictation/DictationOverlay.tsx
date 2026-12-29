import { useEffect, useRef, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import Cancel01Icon from "@hugeicons/core-free-icons/Cancel01Icon";
import StopCircleIcon from "@hugeicons/core-free-icons/StopCircleIcon";
import { useTranslation } from "@/modules/i18n";
import { type Dictation, dismissDictation } from "./dictation";

function Meter({ stream }: { stream: () => MediaStream | undefined }) {
  const meter = useRef<HTMLDivElement>(null);
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const start = performance.now();
    const clock = setInterval(() => setSeconds(Math.floor((performance.now() - start) / 1000)), 1000);
    let context: AudioContext | undefined;
    let analyser: AnalyserNode | undefined;
    const samples = new Uint8Array(256);
    const levels = new Float32Array(16);
    const timer = setInterval(() => {
      const audio = stream();
      if (!audio || !meter.current) return;
      if (!analyser) {
        try {
          context = new AudioContext();
          analyser = context.createAnalyser();
          analyser.fftSize = samples.length;
          context.createMediaStreamSource(audio).connect(analyser);
          void context.resume().catch(() => {});
        } catch {
          clearInterval(timer);
          return;
        }
      }
      analyser.getByteTimeDomainData(samples);
      let energy = 0;
      for (const sample of samples) energy += ((sample - 128) / 128) ** 2;
      levels.copyWithin(0, 1);
      levels[levels.length - 1] = Math.min(1, Math.sqrt(energy / samples.length) * 6);
      Array.from(meter.current.children).forEach((bar, i) => {
        (bar as HTMLElement).style.transform = "scaleY(" + Math.max(.12, levels[i]) + ")";
      });
    }, 65);
    return () => {
      clearInterval(clock);
      clearInterval(timer);
      void context?.close().catch(() => {});
    };
  }, [stream]);
  return (
    <>
      <div ref={meter} aria-hidden className="flex h-5 items-center gap-0.5 motion-reduce:hidden">
        {Array.from({ length: 16 }, (_, index) => (
          <span key={index} className="h-full w-0.5 rounded-full bg-primary" style={{ transform: "scaleY(.12)" }} />
        ))}
      </div>
      <span className="font-mono tabular-nums">
        {String(Math.floor(seconds / 60)).padStart(2, "0")}:{String(seconds % 60).padStart(2, "0")}
      </span>
    </>
  );
}

export function DictationOverlay({ job, stream, stop, recording }: {
  job: Dictation;
  stream: () => MediaStream | undefined;
  stop: () => void;
  recording: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div
      className="absolute bottom-5 left-1/2 z-40 flex max-w-[96%] -translate-x-1/2 items-center gap-2 rounded-full border border-border bg-popover py-1 pl-3 pr-1 text-xs text-popover-foreground shadow-lg"
      onMouseDown={(event) => event.preventDefault()}
    >
      <span role="status" className="flex items-center gap-2">
        {recording ? (
          <>
            <span className="size-2 rounded-full bg-destructive motion-safe:animate-pulse" />
            <span className="sr-only">{t("ai.listening")}</span>
            <Meter stream={stream} />
          </>
        ) : t("ai.transcribing")}
      </span>
      <bdi className="max-w-40 truncate text-muted-foreground">{job.destination}</bdi>
      {recording && (
        <button type="button" className="grid size-7 shrink-0 place-items-center rounded-full text-destructive hover:bg-accent"
          onClick={stop} title={t("ai.stopTranscribe")} aria-label={t("ai.stopTranscribe")}>
          <HugeiconsIcon icon={StopCircleIcon} size={19} />
        </button>
      )}
      <button type="button" className="grid size-7 shrink-0 place-items-center rounded-full hover:bg-accent"
        onClick={() => dismissDictation(job)} title={t("common.cancel")} aria-label={t("common.cancel")}>
        <HugeiconsIcon icon={Cancel01Icon} size={15} />
      </button>
    </div>
  );
}
