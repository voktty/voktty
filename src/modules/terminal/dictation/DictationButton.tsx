import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu";
import Mic01Icon from "@hugeicons/core-free-icons/Mic01Icon";
import { HugeiconsIcon } from "@hugeicons/react";
import { useTranslation } from "@/modules/i18n";
import { useRef } from "react";
import { type Dictation, dismissDictation, toggleDictation, useDictation } from "./dictation";

export function DictationButton({ leafId }: { leafId: number }) {
  const { t } = useTranslation();
  const phase = useDictation((s) => s.phase);
  const press = useRef<{ id: number; time: number; job: Dictation } | null>(null);
  const busy = phase === "starting" || phase === "transcribing";
  const label = phase === "recording" ? t("ai.stopTranscribe")
    : phase !== "idle" ? t("common.cancel") : t("ai.composerVoice");
  return (
    <ContextMenu modal={false}>
    <ContextMenuTrigger asChild disabled={phase !== "idle"}>
    <button
      type="button"
      aria-label={label}
      title={label}
      aria-pressed={phase !== "idle"}
      onMouseDown={(e) => e.preventDefault()}
      onPointerDown={(e) => {
        if (e.button !== 0 || !e.isPrimary) return;
        const job = toggleDictation(leafId);
        if (job) {
          e.currentTarget.setPointerCapture(e.pointerId);
          press.current = { id: e.pointerId, time: performance.now(), job };
        }
      }}
      onPointerUp={(e) => {
        const held = press.current;
        if (held?.id !== e.pointerId) return;
        press.current = null;
        if (performance.now() - held.time >= 350 && held.job.current()) toggleDictation(leafId);
      }}
      onLostPointerCapture={(e) => {
        if (press.current?.id === e.pointerId) {
          dismissDictation(press.current.job);
          press.current = null;
        }
      }}
      onClick={(e) => { if (!e.detail) toggleDictation(leafId); }}
      className="grid size-6 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground aria-pressed:text-destructive"
    >
      {busy ? <span className="size-3 animate-spin rounded-full border-2 border-current border-t-transparent" />
        : phase === "recording" ? <span className="size-2 animate-pulse rounded-sm bg-current" />
        : <HugeiconsIcon icon={Mic01Icon} size={14} strokeWidth={1.75} />}
    </button>
    </ContextMenuTrigger>
    <ContextMenuContent>
      <ContextMenuItem onSelect={() => toggleDictation(leafId, true)}>
        {t("ai.composerVoice")} · {t("editor.selectionActions.items.text-improve.label")}…
      </ContextMenuItem>
    </ContextMenuContent>
    </ContextMenu>
  );
}
