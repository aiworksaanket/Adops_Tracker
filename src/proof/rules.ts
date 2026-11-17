export type ProofKind = "spelling" | "grammar";

export interface ProofChoice {
  label: string;
  text: string;
  action: "replace" | "remove" | "insert-after";
}

export interface ProofIssue {
  start: number;
  end: number;
  kind: ProofKind;
  message: string;
  suggestions: ProofChoice[];
  /** Stable per-field key. Ignore never changes another task's set. */
  ignore: string;
}

export type ProofMode = "subject" | "notes";

const SPELLING = new Set(["Spelling", "Typo", "Eggcorn", "Malapropism"]);

const GRAMMAR = new Set([
  "Grammar",
  "Agreement",
  "Punctuation",
  "Repetition",
  "Formatting",
  "Capitalization",
  "BoundaryError",
  "WordOrder",
  "Usage",
  "Miscellaneous",
  "Redundancy",
]);

/** Spelling and direct writing mistakes. Style and readability rewrites stay hidden. */
export function proofKindFor(lintKind: string): ProofKind | null {
  if (SPELLING.has(lintKind)) {
    return "spelling";
  }
  if (GRAMMAR.has(lintKind)) {
    return "grammar";
  }
  return null;
}

export function applyIssue(text: string, issue: ProofIssue, choice: ProofChoice): string {
  if (choice.action === "insert-after") {
    return text.slice(0, issue.end) + choice.text + text.slice(issue.end);
  }
  return text.slice(0, issue.start) + choice.text + text.slice(issue.end);
}

