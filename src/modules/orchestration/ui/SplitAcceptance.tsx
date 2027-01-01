import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useTranslation } from "@/modules/i18n";
import {
  getLiveAgentBySessionId,
  subscribeTeamRegistry,
} from "@/modules/teams/lib/agentRegistry";

type Props = { project: string; sessionId: string; scope: string };
type Action = "accept" | { inspect: string } | { revoke: string };

export default function SplitAcceptance({ project, sessionId, scope }: Props) {
  const { t } = useTranslation();
  const read = () => getLiveAgentBySessionId(sessionId);
  const owner = useSyncExternalStore(subscribeTeamRegistry, read, read);
  const [status, setStatus] = useState<
    "idle" | "saving" | "accepted" | "withdrawing" | "error"
  >("idle");
  const cancel = useRef<((explicit?: boolean) => void) | null>(null);
  useEffect(() => {
    if (!owner || !scope) return;
    setStatus("idle");
    return () => cancel.current?.();
  }, [owner, scope]);

  if (
    !owner?.isOrchestrator ||
    owner.projectPath !== project ||
    owner.isRemote ||
    owner.remoteConnectionId ||
    (owner.host && owner.host !== "local") ||
    project.startsWith("remote://")
  )
    return null;

  async function accept() {
    if (!owner || read() !== owner || cancel.current) return;
    setStatus("saving");
    let active = true;
    let receipt: string | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let digest: string;
    const request = (action: Action) =>
      invoke<string | null>("control_review_split", {
        input: {
          sessionId,
          project,
          agentToken: owner.agentToken,
          digest,
          action,
        },
      });
    const stop = (explicit = false) => {
      active = false;
      clearTimeout(timer);
      if (explicit && receipt) {
        setStatus("withdrawing");
        const id = receipt;
        const finish = (ok: boolean) => {
          if (cancel.current !== stop) return;
          cancel.current = null;
          setStatus(ok ? "idle" : "error");
        };
        void request({ revoke: id }).then(
          (reply) => finish(reply === id),
          () => finish(false),
        );
        return;
      }
      if (receipt) void request({ revoke: receipt }).catch(() => {});
      cancel.current = null;
      if (explicit) setStatus("idle");
    };
    cancel.current = stop;
    try {
      const bytes = await crypto.subtle.digest(
        "SHA-256",
        new TextEncoder().encode(scope),
      );
      digest = Array.from(new Uint8Array(bytes), (b) =>
        b.toString(16).padStart(2, "0"),
      ).join("");
      if (!active || read() !== owner) return;
      const started = Date.now();
      receipt = await request("accept");
      if (!active || read() !== owner) {
        if (receipt) void request({ revoke: receipt }).catch(() => {});
        return;
      }
      if (!receipt || (await request({ inspect: receipt })) !== receipt)
        throw new Error("Review unavailable");
      if (!active || read() !== owner) return;
      const remaining = 120_000 - (Date.now() - started);
      if (remaining <= 0 || remaining > 120_000)
        throw new Error("Review expired");
      setStatus("accepted");
      timer = setTimeout(() => {
        stop();
        setStatus("idle");
      }, remaining);
    } catch {
      if (active) {
        stop();
        setStatus("error");
      }
    }
  }

  return (
    <div className="space-y-1">
      <p role="status">
        {t(
          status === "accepted"
            ? "teams.reviewSplit.accepted"
            : "teams.reviewSplit.reviewOnly",
        )}
      </p>
      {status === "error" && <p role="alert">{t("common.error")}</p>}
      <button
        type="button"
        disabled={status === "withdrawing"}
        className="underline"
        onClick={() => {
          if (cancel.current) {
            cancel.current(true);
          } else void accept();
        }}
      >
        {t(
          status === "accepted" ||
            status === "saving" ||
            status === "withdrawing"
            ? "teams.reviewSplit.revoke"
            : "teams.reviewSplit.accept",
        )}
      </button>
    </div>
  );
}
