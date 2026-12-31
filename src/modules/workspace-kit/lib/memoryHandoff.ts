import { isMemoryDocumentPath } from "@/modules/workspace-kit/lib/memoryDocumentPaths";

export type HandoffRequest =
  | { kind: "preview"; verdict: string }
  | { kind: "confirm"; receipt: string };

export type HandoffReply = { path: string; text: string } & (
  | { published: false; receipt: string }
  | { published: true; receipt: null }
);

export type HandoffClient = (request: HandoffRequest) => Promise<HandoffReply>;

export function parseHandoffReply(
  value: unknown,
  request: HandoffRequest,
): HandoffReply {
  const reply = value as Partial<HandoffReply> | null;
  if (
    !reply ||
    typeof reply.path !== "string" ||
    !isMemoryDocumentPath(reply.path) ||
    !/^\.voktty\/continuity\/handoffs\/\d{4}-\d{2}-\d{2}-\d{4}-[a-zA-Z0-9_-]{1,128}-[a-f0-9]{64}\.md$/.test(
      reply.path,
    ) ||
    typeof reply.text !== "string" ||
    !reply.text.startsWith("# Handoff v1 ") ||
    reply.text.length > 65536
  )
    throw new Error("Invalid handoff document");
  const { path, text } = reply;
  if (reply.published === true && reply.receipt === null)
    return { path, text, published: true, receipt: null };
  if (
    request.kind === "preview" &&
    reply.published === false &&
    typeof reply.receipt === "string" &&
    /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(
      reply.receipt,
    )
  )
    return { path, text, published: false, receipt: reply.receipt };
  throw new Error("Invalid handoff receipt");
}
