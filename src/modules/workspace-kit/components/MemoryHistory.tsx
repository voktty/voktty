import { useCallback, useRef, useState, useSyncExternalStore } from "react";
import { Button } from "@/components/ui/button";
import { useTranslation } from "@/modules/i18n";
import {
  checkOlderPage,
  type HistoryPage,
  type HistoryRead,
  type TeamKind,
  type TeamStream,
  teamKinds,
} from "@/modules/workspace-kit/lib/memoryHistory";

type Reader = (cursor: string | null) => Promise<HistoryPage>;

export function TeamMemoryHistory({
  reader,
  read,
}: {
  reader: TeamStream["reader"];
  read: HistoryRead;
}) {
  const { t } = useTranslation();
  const current = useSyncExternalStore(
    reader.subscribe,
    reader.isCurrent,
    reader.isCurrent,
  );
  const [kind, setKind] = useState<TeamKind>("approval");
  const [target, setTarget] = useState("");
  const [consumer, setConsumer] = useState("reviewer");
  const load = useCallback(
    (cursor: string | null) => read(cursor, { reader, kind, target, consumer }),
    [read, reader, kind, target, consumer],
  );
  if (!current) return null;
  const field = "min-w-0 rounded border border-border bg-background px-2 py-1";
  return (
    <details className="space-y-2 rounded border border-border p-2 text-xs">
      <summary className="cursor-pointer">
        {t("projectMemory.history.team")} · <bdi>{reader.name}</bdi>
      </summary>
      <div className="grid gap-2 sm:grid-cols-3">
        <label className="grid min-w-0 gap-1">
          {t("projectMemory.history.signal")}
          <select
            className={field}
            value={kind}
            onChange={(event) => {
              setKind(event.target.value as TeamKind);
              setTarget("");
            }}
          >
            {teamKinds.map((value) => (
              <option key={value} value={value}>
                {t(`projectMemory.history.${value}`)}
              </option>
            ))}
          </select>
        </label>
        <label className="grid min-w-0 gap-1">
          {t(
            kind === "test"
              ? "projectMemory.history.task"
              : "projectMemory.history.agent",
          )}
          <input
            className={field}
            value={target}
            dir="ltr"
            autoComplete="off"
            maxLength={kind === "test" ? 256 : 128}
            placeholder={kind === "test" ? "cargo:test" : "worker"}
            onChange={(event) => setTarget(event.target.value)}
          />
        </label>
        <label className="grid min-w-0 gap-1">
          {t("projectMemory.history.consumer")}
          <input
            className={field}
            value={consumer}
            dir="auto"
            autoComplete="off"
            maxLength={256}
            onChange={(event) => setConsumer(event.target.value)}
          />
        </label>
      </div>
      <MemoryHistory
        read={load}
        team
        disabled={!target.trim() || !consumer.trim()}
      />
    </details>
  );
}

export function MemoryHistory({
  read,
  team,
  disabled,
}: {
  read: Reader;
  team?: boolean;
  disabled?: boolean;
}) {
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
        setResult({
          owner: read,
          status: "error",
          page: team ? null : (page ?? null),
        });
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
          disabled={loading || disabled}
          onClick={() => load(null)}
        >
          {t(team ? "common.search" : "projectMemory.history.title")}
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
