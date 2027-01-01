import { useEffect, useState, useSyncExternalStore } from "react";
import type { Session } from "@/modules/harness/lib/session";
import { useTranslation } from "@/modules/i18n";
import {
  listLiveAgents,
  subscribeTeamRegistry,
} from "@/modules/teams/lib/agentRegistry";
import { MAX_TEAM_AGENTS } from "@/modules/teams/lib/agentLauncher";
import SplitAcceptance from "./SplitAcceptance";
import {
  parseReview,
  rejectedScope,
  reviewAssessment,
  reviewIdentity,
  reviewSource,
  type ReviewDraft,
} from "../model/delegationReview";

type Entry = { identity: string; draft: ReviewDraft; stale?: boolean };
const reviews = new Map<string, Entry>();
const declined = new Set<string>();

function remember<T>(items: Map<string, T> | Set<string>) {
  if (items.size > 64) items.delete(items.keys().next().value as string);
}

export default function DelegationReview({
  session,
  checkout,
}: {
  session: Session;
  checkout: string;
}) {
  const snapshot = () =>
    JSON.stringify(
      listLiveAgents(session.cwd).map((agent) => [
        agent.agentName,
        agent.sessionId,
        agent.launchedAt,
        agent.host,
        agent.permissions.canManageAgents,
      ]),
    );
  const registry = useSyncExternalStore(subscribeTeamRegistry, snapshot);
  const source = reviewSource(session);
  if (!source) return null;
  const draft = parseReview(source.text);
  if (!draft) return null;
  const id = JSON.stringify([session.cwd, session.id, source.id, source.text]);
  const live = listLiveAgents(session.cwd).map((agent) => agent.agentName);
  return (
    <Review
      key={id}
      id={id}
      initial={draft}
      sessionId={session.id}
      project={session.cwd}
      identity={reviewIdentity(session, checkout, registry)}
      scope={rejectedScope(session.cwd, draft)}
      live={live}
    />
  );
}

function Review({
  id,
  initial,
  sessionId,
  project,
  identity,
  scope,
  live,
}: {
  id: string;
  initial: ReviewDraft;
  sessionId: string;
  project: string;
  identity: string;
  scope: string;
  live: string[];
}) {
  const { t } = useTranslation();
  const [entry, setEntry] = useState(
    () => reviews.get(id) ?? { identity, draft: initial },
  );
  const [hidden, setHidden] = useState(() => declined.has(scope));
  const [edit, setEdit] = useState<string | null>(null);
  useEffect(() => {
    if (identity !== entry.identity && !entry.stale) {
      setEntry({ ...entry, stale: true });
    } else if (!hidden) {
      reviews.set(id, entry);
      remember(reviews);
    }
  }, [entry, hidden, id, identity]);
  const { draft } = entry;
  const slots = Math.max(0, MAX_TEAM_AGENTS - live.length);
  const assessment = reviewAssessment(draft, slots, live);
  const changed = edit === null ? null : parseReview(edit);
  if (hidden || declined.has(scope)) return null;
  if (entry.stale || entry.identity !== identity)
    return (
      <p className="px-4 text-sm text-content/70">
        {t("teams.reviewSplit.stale")}
      </p>
    );
  const warning =
    assessment.reason === "invalid-evidence"
      ? t("teams.reviewSplit.invalid")
      : assessment.action === "recover"
        ? t("teams.reviewSplit.recover")
        : assessment.action === "solo"
          ? t("teams.reviewSplit.solo")
          : null;
  const unknown = t("teams.reviewSplit.unknown");
  return (
    <section className="mx-4 my-3 space-y-2 break-words rounded-lg border p-3 text-sm">
      <h3 className="font-semibold">
        {t("teams.reviewSplit.title")} · {draft.task}
      </h3>
      <p className="text-xs text-content/70">{t("teams.reviewSplit.note")}</p>
      <p>
        {t("teams.reviewSplit.slots")} · {slots} / {MAX_TEAM_AGENTS}
      </p>
      {warning && (
        <p role="status" className="font-medium">
          {warning}
        </p>
      )}
      {draft.tasks.map((task) => (
        <details key={task.id} className="rounded border p-2">
          <summary className="cursor-pointer">
            {task.id} · {task.goal} · {task.owner ?? unknown} /{" "}
            {task.model ?? unknown}
          </summary>
          <dl className="mt-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
            {(
              [
                ["reads", task.reads.join(", ") || t("common.none")],
                ["files", task.files.join(", ")],
                ["depends", task.dependsOn.join(", ") || t("common.none")],
                ["output", task.output],
                ["check", task.check],
                ["done", task.done],
              ] as const
            ).map(([field, value]) => (
              <div className="contents" key={field}>
                <dt className="text-content/60">
                  {t(`teams.reviewSplit.${field}`)}
                </dt>
                <dd className="min-w-0">{value}</dd>
              </div>
            ))}
          </dl>
        </details>
      ))}
      <p>
        {t("teams.reviewSplit.integrate")} · {draft.integrate}
      </p>
      <p>
        {t("teams.reviewSplit.retain")} · {draft.retain}
      </p>
      <p>
        {t("teams.reviewSplit.alternative")} · {draft.solo}
      </p>
      {edit === null && assessment.action === "propose" && (
        <SplitAcceptance
          sessionId={sessionId}
          project={project}
          scope={JSON.stringify([id, identity, draft])}
        />
      )}
      {edit !== null && (
        <label className="block">
          {t("teams.reviewSplit.edit")}
          <textarea
            className="mt-1 h-64 w-full rounded border bg-transparent p-2 font-mono text-xs"
            maxLength={16384}
            value={edit}
            onChange={(event) => setEdit(event.target.value)}
          />
          {!changed && <span role="alert">{t("common.error")} · JSON</span>}
        </label>
      )}
      <div className="flex gap-4 text-sm underline">
        {edit === null ? (
          <>
            <button
              type="button"
              onClick={() => setEdit(JSON.stringify(draft, null, 2))}
            >
              {t("common.edit")}
            </button>
            <button
              type="button"
              onClick={() => {
                declined.add(scope);
                remember(declined);
                reviews.delete(id);
                setHidden(true);
              }}
            >
              {t("common.reject")}
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              disabled={!changed}
              onClick={() => {
                if (!changed) return;
                const next = { identity, draft: changed };
                reviews.set(id, next);
                remember(reviews);
                setEntry(next);
                setEdit(null);
              }}
            >
              {t("common.save")}
            </button>
            <button type="button" onClick={() => setEdit(null)}>
              {t("common.cancel")}
            </button>
          </>
        )}
      </div>
    </section>
  );
}
