import assert from "node:assert/strict";

import { Dialect, LocalLinter, SuggestionKind } from "harper.js";
import { binaryInlined } from "harper.js/binaryInlined";

import { applyIssue, proofKindFor } from "./rules.ts";
import { CAMPAIGN_MASK, dictionaryWords, isListedTerm } from "./terms.ts";

function choiceFrom(suggestion) {
  const kind = suggestion.kind();
  const text = suggestion.get_replacement_text();
  if (kind === SuggestionKind.Remove) {
    return { label: "Remove", text: "", action: "remove" };
  }
  if (kind === SuggestionKind.InsertAfter) {
    return { label: text === " " ? "Add a space" : `Insert ${text}`, text, action: "insert-after" };
  }
  if (!text) {
    return null;
  }
  return { label: text, text, action: "replace" };
}

async function issuesFor(linter, text, ignored) {
  if (!text.trim()) {
    return [];
  }
  const lints = await linter.lint(text, { language: "plaintext", regex_mask: CAMPAIGN_MASK, dedup: true });
  const issues = [];
  for (const lint of lints) {
    const lintKind = lint.lint_kind();
    const kind = proofKindFor(lintKind);
    const span = lint.span();
    const problem = text.slice(span.start, span.end);
    if (lintKind === "Capitalization" && isListedTerm(problem)) {
      lint.free();
      continue;
    }
    const suggestions = [];
    if (kind) {
      for (const suggestion of lint.suggestions()) {
        const choice = choiceFrom(suggestion);
        suggestion.free();
        if (choice) {
          suggestions.push(choice);
        }
      }
    }
    const ignore = `${kind}:${problem.toLowerCase()}`;
    if (kind && !ignored.has(ignore)) {
      issues.push({
        start: span.start,
        end: span.end,
        kind,
        message: lint.message(),
        suggestions,
        ignore,
        problem,
      });
    }
    lint.free();
  }
  return issues;
}

const started = performance.now();
const linter = new LocalLinter({ binary: binaryInlined, dialect: Dialect.American });
await linter.setup();
await linter.importWords(dictionaryWords());
const setupMs = Math.round(performance.now() - started);

const subject = await issuesFor(linter, "helo team", new Set());
assert.equal(subject.some((issue) => issue.problem === "helo" && issue.kind === "spelling"), true);
const hello = subject.find((issue) => issue.problem === "helo");
assert.equal(hello.suggestions.some((choice) => choice.text === "hello"), true);
assert.equal(applyIssue("helo team", hello, hello.suggestions.find((choice) => choice.text === "hello")), "hello team");

const notes = await issuesFor(linter, "Please recieve the file.\nThis is an test.\n", new Set());
assert.equal(notes.some((issue) => issue.problem === "recieve"), true);
assert.equal(notes.some((issue) => issue.problem === "an"), true);
assert.equal(notes.some((issue) => issue.problem.includes("\n")), false);

const repeated = await issuesFor(linter, "the the campaign", new Set());
assert.equal(repeated.some((issue) => issue.kind === "grammar" && issue.problem === "the the"), true);

const spaces = await issuesFor(linter, "Hello  world", new Set());
assert.equal(spaces.some((issue) => issue.kind === "grammar"), true);

const punct = await issuesFor(linter, "Send the IO,then start", new Set());
assert.equal(punct.some((issue) => issue.kind === "grammar"), true);

const terms = await issuesFor(
  linter,
  "DV360 CM360 DemandGen YouTube META Display Social PMP IO Trafficking QA Creative Placement Campaign Evergreen Geo Targeting CTR CPA CPV VTR ITTT Newcomer TCI TDA SOT",
  new Set(),
);
assert.deepEqual(terms, []);

const campaign = await issuesFor(
  linter,
  "Multicultural_TDA_Retail_2026_JanDec_Base_META_NOTDA_Hot_CM360",
  new Set(),
);
assert.deepEqual(campaign, []);

const unknownCaps = await issuesFor(linter, "ASDFQWER campaign", new Set());
assert.equal(unknownCaps.some((issue) => issue.problem === "ASDFQWER"), true);

const mixed = await issuesFor(linter, "US EN geo split Camp2026", new Set());
assert.equal(mixed.some((issue) => issue.problem === "geo" || issue.problem === "US" || issue.problem === "Camp2026"), false);

const taskA = new Set(["spelling:helo"]);
const taskB = new Set();
assert.equal((await issuesFor(linter, "helo", taskA)).length, 0);
assert.equal((await issuesFor(linter, "helo", taskB)).some((issue) => issue.problem === "helo"), true);

const empty = await issuesFor(linter, "   \n", new Set());
assert.equal(empty.length, 0);

console.log(`harper check ok in ${setupMs}ms setup`);
