import { useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { useTranslation } from "@/modules/i18n";
import {
  checkOlderPage,
  type HistoryPage,
} from "@/modules/workspace-kit/lib/memoryHistory";

type Reader = (cursor: string | null) => Promise<HistoryPage>;

export function MemoryHistory({ read }: { read: Reader }) {
  const { t } = useTranslation();
  const pending = useRef<Reader | null>(null);
  const [result, setResult] = useState<{
    owner: Reader;
    page: HistoryPage | null;
    status: "loading" | "ready" | "error";
  } | null>(null);
  const view = result?.owner === read ? result : null;
  const page = view?.page;
  const loading = view?.status === "loading";
  async function load(cursor: string | null) {
    if (pending.current === read) return;
    pending.current = read;
    setResult({ owner: read, status: "loading", page: page ?? null });
    try {
      const next = await read(cursor);
      if (cursor && page) checkOlderPage(page, next);
      if (pending.current === read)
        setResult({ owner: read, status: "ready", page: next });
    } catch {
      if (pending.current === read)
        setResult({ owner: read, status: "error", page: page ?? null });
    } finally {
      if (pending.current === read) pending.current = null;
    }
  }
  return (
    <section className="space-y-2 text-xs" aria-busy={loading}>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={loading}
          onClick={() => load(null)}
        >
          {t("projectMemory.history.title")}
        </Button>
        {loading ? <span role="status">{t("common.loading")}</span> : null}
        {page ? (
          <span>
            {t("projectMemory.history.retained")} {page.retained} ·{" "}
            {t("projectMemory.history.discarded")} {page.discarded}
          </span>
        ) : null}
        {page?.cursor ? (
          <Button
            size="sm"
            variant="outline"
            disabled={loading}
            onClick={() => load(page.cursor)}
          >
            {t("projectMemory.history.older")}
          </Button>
        ) : null}
      </div>
      {view?.status === "error" ? (
        <p role="alert">{t("projectMemory.error")}</p>
      ) : null}
      {page?.items.length === 0 ? (
        <p role="status">{t("common.noResults")}</p>
      ) : null}
      {page?.items.length ? (
        <ol className="max-h-40 overflow-auto rounded border border-border">
          {page.items.map((item) => (
            <li
              className="flex flex-wrap items-center gap-2 px-2 py-1"
              key={item.id}
            >
              <span>{t(`projectMemory.history.${item.kind}`)}</span>
              <time className="ms-auto">
                {new Date(item.observedAt * 1000).toLocaleString()}
              </time>
              <code title={item.id} dir="ltr">
                {item.id.slice(0, 12)}
              </code>
            </li>
          ))}
        </ol>
      ) : null}
    </section>
  );
}
