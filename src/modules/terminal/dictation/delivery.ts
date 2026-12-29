import type { Dictation } from "./dictation";
import { pasteIntoLeaf } from "../lib/rendererPool";

// Keep dictation on a single input line. A literal CR, Tab or ESC can execute
// a shell command or activate a TUI shortcut even inside an apparent paste.
export function transcriptLine(text: string): string {
  return text.replace(/[\x00-\x1f\x7f-\x9f\u2028\u2029]+/g, " ").trim();
}

export function pasteDictation(job: Dictation, text: string): boolean {
  const line = transcriptLine(text);
  return !!line && job.current() && pasteIntoLeaf(job.target.leafId, line);
}
