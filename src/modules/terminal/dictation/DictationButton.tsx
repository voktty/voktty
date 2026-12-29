import Mic01Icon from "@hugeicons/core-free-icons/Mic01Icon";
import { HugeiconsIcon } from "@hugeicons/react";
import { useTranslation } from "@/modules/i18n";
import { toggleDictation, useDictation } from "./dictation";

export function DictationButton({ leafId }: { leafId: number }) {
  const { t } = useTranslation();
  const phase = useDictation((s) => s.phase);
  const busy = phase === "starting" || phase === "transcribing";
  const label = phase === "recording" ? t("ai.stopTranscribe")
    : busy ? t("common.cancel") : t("ai.composerVoice");
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      aria-pressed={phase !== "idle"}
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => toggleDictation(leafId)}
      className="grid size-6 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground aria-pressed:text-destructive"
    >
      {busy ? <span className="size-3 animate-spin rounded-full border-2 border-current border-t-transparent" />
        : phase === "recording" ? <span className="size-2 animate-pulse rounded-sm bg-current" />
        : <HugeiconsIcon icon={Mic01Icon} size={14} strokeWidth={1.75} />}
    </button>
  );
}
