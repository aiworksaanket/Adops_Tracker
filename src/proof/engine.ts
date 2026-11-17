import { Dialect, SuggestionKind, WorkerLinter, type Lint, type Suggestion } from "harper.js";
import { slimBinary } from "harper.js/slimBinary";

import { applyIssue, proofKindFor, type ProofChoice, type ProofIssue } from "./rules";
import { CAMPAIGN_MASK, dictionaryWords, isListedTerm } from "./terms";

export { applyIssue };

let starting: Promise<WorkerLinter> | null = null;

function engine(): Promise<WorkerLinter> {
  if (!starting) {
    const created = new WorkerLinter({ binary: slimBinary, dialect: Dialect.American });
    starting = created
      .setup()
      .then(() => created.importWords(dictionaryWords()))
      .then(() => created)
      .catch((error: unknown) => {
        starting = null;
        throw error;
      });
  }
  return starting;
}

function choiceFrom(suggestion: Suggestion): ProofChoice | null {
  const kind = suggestion.kind();
  const text = suggestion.get_replacement_text();
  if (kind === SuggestionKind.Remove) {
    return { label: "Remove", text: "", action: "remove" };
  }
  if (kind === SuggestionKind.InsertAfter) {
    return {
      label: text === " " ? "Add a space" : `Insert ${text}`,
      text,
      action: "insert-after",
    };
  }
  if (!text) {
    return null;
  }
  return { label: text, text, action: "replace" };
}

function issueFrom(text: string, lint: Lint): ProofIssue | null {
  const lintKind = lint.lint_kind();
  const kind = proofKindFor(lintKind);
  if (!kind) {
    return null;
  }
  const span = lint.span();
  const problem = text.slice(span.start, span.end);
  if (lintKind === "Capitalization" && isListedTerm(problem)) {
    return null;
  }
  const start = span.start;
  const end = span.end;
  if (start < 0 || end < start || end > text.length) {
    return null;
  }
  const suggestions: ProofChoice[] = [];
  for (const suggestion of lint.suggestions()) {
    const choice = choiceFrom(suggestion);
    suggestion.free();
    if (!choice) {
      continue;
    }
    if (suggestions.some((item) => item.action === choice.action && item.text === choice.text)) {
      continue;
    }
    suggestions.push(choice);
    if (suggestions.length === 5) {
      break;
    }
  }
  return {
    start,
    end,
    kind,
    message: lint.message().replaceAll("`", ""),
    suggestions,
    ignore: `${kind}:${problem.toLowerCase()}`,
  };
}

export async function findIssues(
  text: string,
  ignored: { has(key: string): boolean },
): Promise<ProofIssue[]> {
  if (!text.trim()) {
    return [];
  }
  const lints = await engine().then((ready) =>
    ready.lint(text, {
      language: "plaintext",
      regex_mask: CAMPAIGN_MASK,
      dedup: true,
    }),
  );
  const issues: ProofIssue[] = [];
  for (const lint of lints) {
    const issue = issueFrom(text, lint);
    lint.free();
    if (!issue || ignored.has(issue.ignore)) {
      continue;
    }
    issues.push(issue);
  }
  issues.sort((left, right) => left.start - right.start || left.end - right.end);
  return issues;
}
