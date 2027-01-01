import { useState } from "react";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { useTranslation } from "@/modules/i18n";
import { MemoryHistory, TeamMemoryHistory } from "@/modules/workspace-kit/components/MemoryHistory";
import type { TeamHistoryReader } from "@/modules/teams/lib/agentRegistry";
import { MemoryHandoff } from "@/modules/workspace-kit/components/MemoryHandoff";
import { handoffSummary, latestHandoffs } from "@/modules/workspace-kit/lib/handoffSummary";
import type { MemoryDocumentsState } from "@/modules/workspace-kit/lib/memoryPanel";
import {
  MAX_DOCUMENT_BYTES,
  MAX_SNAPSHOT_TEXT_BYTES,
  type MemoryDocument,
} from "@/modules/workspace-kit/lib/nativeMemoryDocuments";

function canSelectHandoff(file: MemoryDocument) {
  if (file.fact.kind !== "file") return false;
  const generated = /-[a-fA-F0-9]{64}\.md$/.test(file.path) || /^- id: /m.test(file.fact.text);
  return !generated || /\n- integratedAt: unknown\r?\n$/.test(file.fact.text);
}

export function MemoryDocuments({
  state,
  teamReader,
  onBack,
  onRefresh,
}: {
  state: MemoryDocumentsState;
  teamReader?: TeamHistoryReader;
  onBack: () => void;
  onRefresh: () => void;
}) {
  const { t, language } = useTranslation();
  const [selected, setSelected] = useState<string | null>(null);
  const snapshot = state.status === "documentsReady" ? state.snapshot : null;
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();
  const identifier = /^[tq]-\d+$/.test(needle)
    ? new RegExp(`(?:^|[^\\p{L}\\p{N}-])${needle}(?![\\p{L}\\p{N}-])`, "iu")
    : null;
  const contains = (text: string) =>
    identifier ? identifier.test(text) : text.toLowerCase().includes(needle);
  const files = (snapshot?.files ?? []).filter(
    ({ path, fact }) =>
      !needle || contains(path) || (fact.kind === "file" && contains(fact.text)),
  );
  const task = /^t-\d+$/.test(needle) ? needle : undefined;
  const latest = latestHandoffs(files, task);
  const file =
    files.find((item) => item.path === selected) ??
    (latest.length || task
      ? snapshot?.complete && latest.length === 1 && canSelectHandoff(latest[0])
        ? latest[0]
        : undefined
      : files.find((item) => item.fact.kind === "file"));
  const summary = file && snapshot ? handoffSummary(file, snapshot.files) : null;
  const reference = summary?.reference;
  const content = file?.fact.kind === "file" ? file.fact.text : "";
  const bytes = new TextEncoder().encode(content).length;
  const size = new Intl.NumberFormat(language, {
    style: "unit",
    unit: "byte",
    unitDisplay: "short",
  });
  const lines = content.split("\n");
  const matches = needle
    ? lines.flatMap((line, index) => (contains(line) ? [index] : []))
    : [];
  const loading = state.status === "documentsLoading";
  return (
    <>
      <div className="min-w-0 space-y-3" aria-busy={loading}>
        {loading ? <p role="status">{t("common.loading")}</p> : null}
        {state.status === "documentsError" ? (
          <p role="alert">
            {t("projectMemory.error")} <code>{state.code}</code>
          </p>
        ) : null}
        {snapshot ? (
          <>
            <p className="break-all font-mono text-xs" dir="auto">
              {snapshot.root}
            </p>
            {state.status === "documentsReady" && state.handoff ? (
              <MemoryHandoff key={snapshot.root} submit={state.handoff} />
            ) : null}
            {state.status === "documentsReady" && state.history ? (
              <>
                <MemoryHistory read={state.history} />
                {teamReader?.project === snapshot.root ? (
                  <TeamMemoryHistory reader={teamReader} read={state.history} />
                ) : null}
              </>
            ) : (
              <p className="text-xs text-muted-foreground">
                {t("projectMemory.history.localOnly")}
              </p>
            )}
            <div className="flex items-center gap-2 text-xs">
              <input
                type="search"
                className="min-w-0 flex-1 rounded border border-border bg-background px-2 py-1"
                aria-label={t("common.search")}
                placeholder={t("common.search")}
                maxLength={256}
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  setSelected(null);
                }}
              />
              {needle ? <output>{files.length}/{snapshot.files.length}</output> : null}
            </div>
            <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
              <span>
                {t("projectMemory.filesRead")}{" "}
                <bdi>{snapshot.filesRead}/{snapshot.files.length}</bdi>
              </span>
              <span>
                {t("projectMemory.textLoaded")}{" "}
                <bdi>{size.format(snapshot.textBytes)} / {size.format(MAX_SNAPSHOT_TEXT_BYTES)}</bdi>
              </span>
              {file?.fact.kind === "file" ? (
                <span>
                  {t("projectMemory.selectedFile")}{" "}
                  <bdi>{size.format(bytes)} / {size.format(MAX_DOCUMENT_BYTES)}</bdi>
                </span>
              ) : null}
            </div>
            {latest.map((handoff) => (
              <button
                key={handoff.path}
                type="button"
                className="break-all text-left font-mono text-xs underline"
                onClick={() => setSelected(handoff.path)}
              >
                {handoff.path.split("/").pop()}
              </button>
            ))}
            {!snapshot.complete ? (
              <p role="alert">
                {t("projectMemory.incomplete")} ({snapshot.blockedCount})
              </p>
            ) : null}
            <div className="grid min-w-0 gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
              <fieldset
                className="max-h-72 space-y-1 overflow-auto"
                aria-label={t("common.browse")}
              >
                {files.map((item) => (
                  <Button
                    key={item.path}
                    variant={file === item ? "secondary" : "ghost"}
                    size="sm"
                    className="h-auto w-full justify-start whitespace-normal break-all text-left font-mono text-xs"
                    aria-pressed={file === item}
                    onClick={() => setSelected(item.path)}
                  >
                    {item.path}
                  </Button>
                ))}
              </fieldset>
              <div className="min-w-0 rounded border border-border p-3">
                {file ? (
                  <>
                    <p className="mb-3 break-all font-mono text-xs" dir="auto">
                      {file.path}
                    </p>
                    {summary ? (
                      <details open className="mb-3 break-words text-xs" key={file.path}>
                        <summary>{summary.title}</summary>
                        <p className="whitespace-pre-wrap">{summary.fields.join("\n")}</p>
                        {reference ? (
                          <button
                            type="button"
                            className="break-all font-mono underline"
                            onClick={() => {
                              setQuery("");
                              setSelected(reference.path);
                            }}
                          >
                            {reference.path}
                          </button>
                        ) : null}
                      </details>
                    ) : null}
                    {matches.length ? (
                      <details open className="mb-2 text-xs">
                        <summary>{t("common.search")} ({matches.length})</summary>
                        {matches.slice(0, 8).map((index) => (
                          <p key={index} className="break-all font-mono">
                            {index + 1} · {lines[index].slice(0, 180)}
                          </p>
                        ))}
                      </details>
                    ) : null}
                    {file.fact.kind === "file" ? (
                      <pre
                        className="max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs"
                        dir="auto"
                      >
                        {file.fact.text}
                      </pre>
                    ) : (
                      <p role="status">
                        {t(
                          file.fact.kind === "absent"
                            ? "projectMemory.missingFile"
                            : "projectMemory.currentUnavailable",
                        )}
                      </p>
                    )}
                  </>
                ) : latest.length > 0 || (task && files.length) ? (
                  <p role="status">{t("common.browse")} ({latest.length || files.length})</p>
                ) : (
                  <p role="status">{t("common.noResults")}</p>
                )}
              </div>
            </div>
          </>
        ) : null}
      </div>
      <DialogFooter>
        <Button size="sm" variant="outline" disabled={loading} onClick={onBack}>
          {t("common.back")}
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={loading}
          onClick={onRefresh}
        >
          {t("common.refresh")}
        </Button>
      </DialogFooter>
    </>
  );
}
