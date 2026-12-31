import { useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { useTranslation } from "@/modules/i18n";
import type {
  HandoffClient,
  HandoffReply,
} from "@/modules/workspace-kit/lib/memoryHandoff";

function draft() {
  const utc = new Date().toISOString();
  return JSON.stringify(
    {
      task: "",
      milestone: "",
      agent: "",
      deliveredAt: `${utc.slice(0, 10)}-${utc.slice(11, 16).replace(":", "")}`,
      base: "unknown",
      revision: "unknown",
      state: "partial",
      tested: "",
      skipped: "",
      risks: "",
      next: "",
      references: "",
    },
    null,
    2,
  );
}

export function MemoryHandoff({ submit }: { submit: HandoffClient }) {
  const { t } = useTranslation();
  const [input, setInput] = useState<string | null>(null);
  const [review, setReview] = useState<HandoffReply | null>(null);
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);

  async function send() {
    if (pending.current || input === null || review?.published) return;
    pending.current = true;
    setBusy(true);
    setError(false);
    try {
      const result = await submit(
        review
          ? { kind: "confirm", receipt: review.receipt }
          : { kind: "preview", verdict: input },
      );
      setReview(result);
    } catch {
      setReview(null);
      setError(true);
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  if (input === null) {
    return (
      <Button size="sm" variant="outline" onClick={() => setInput(draft())}>
        {t("projectMemory.recordHandoff")}
      </Button>
    );
  }
  return (
    <section
      className="space-y-2 rounded border border-border p-3 text-xs"
      aria-busy={busy}
    >
      <h3 className="font-semibold">{t("projectMemory.recordHandoff")}</h3>
      {review ? (
        <>
          <code className="block break-all" dir="ltr">
            {review.path}
          </code>
          <pre
            className="max-h-60 overflow-auto whitespace-pre-wrap break-words"
            dir="auto"
          >
            {review.text}
          </pre>
          {review.published ? (
            <p role="status">{t("common.saved")}</p>
          ) : (
            <p>{t("projectMemory.publicWarning")}</p>
          )}
        </>
      ) : (
        <label className="block">
          {t("projectMemory.handoffInput")}
          <textarea
            dir="ltr"
            className="mt-2 block w-full rounded border border-border bg-background p-2 font-mono"
            rows={14}
            maxLength={16384}
            spellCheck={false}
            disabled={busy}
            value={input}
            onChange={(event) => {
              setInput(event.target.value);
              setError(false);
            }}
          />
        </label>
      )}
      {error && <p role="alert">{t("projectMemory.handoffFailed")}</p>}
      <div className="flex flex-wrap gap-2">
        {!review?.published && (
          <Button size="sm" disabled={busy || !input.trim()} onClick={send}>
            {busy
              ? t("common.loading")
              : review
                ? t("common.save")
                : t("projectMemory.preview")}
          </Button>
        )}
        {review && !review.published && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => setReview(null)}
          >
            {t("common.edit")}
          </Button>
        )}
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => {
            setReview(null);
            setInput(null);
            setError(false);
          }}
        >
          {review?.published ? t("common.close") : t("common.cancel")}
        </Button>
      </div>
    </section>
  );
}
