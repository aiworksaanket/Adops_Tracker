import assert from "node:assert/strict";

import { applyIssue, proofKindFor } from "./rules.ts";

const issue = {
  start: 0,
  end: 4,
  kind: "spelling" as const,
  message: "spelling",
  suggestions: [],
  ignore: "spelling:helo",
};

assert.equal(applyIssue("helo team", issue, { label: "hello", text: "hello", action: "replace" }), "hello team");
assert.equal(applyIssue("helo team", issue, { label: "Remove", text: "", action: "remove" }), " team");
assert.equal(
  applyIssue("IO,then", { ...issue, start: 2, end: 3 }, { label: "Add a space", text: " ", action: "insert-after" }),
  "IO, then",
);
assert.equal(proofKindFor("Spelling"), "spelling");
assert.equal(proofKindFor("Punctuation"), "grammar");
assert.equal(proofKindFor("Style"), null);
assert.equal(proofKindFor("Readability"), null);

console.log("proof rules ok");
