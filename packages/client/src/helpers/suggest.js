/**
 * Flattens a `SuggestAnswer`'s language groups in order, deduplicating
 * suggestions by `word` (keeping the first occurrence), and derives an overall
 * `SuggestStatus` covering every schema status including `"ignored"`.
 *
 * Status precedence: `"accepted"` > `"ignored"` > `"suggestions"` > `"none"` > `"unknown-language"`.
 *
 * @param {import("../service-types.d.ts").SuggestAnswer} answer
 * @returns {import("./suggest.d.ts").FlatSuggestOutcome}
 */
export function flattenSuggest(answer) {
  const seen = new Set();
  /** @type {import("../service-types.d.ts").Suggestion[]} */
  const suggestions = [];
  let hasAccepted = false;
  let hasIgnored = false;
  let hasSuggestionsStatus = false;
  let allUnknownLanguage = answer.results.length > 0;
  let complete = true;
  /** @type {import("../service-types.d.ts").StopReason | undefined} */
  let stopReason = undefined;

  for (const group of answer.results) {
    if (group.status === "accepted") {
      hasAccepted = true;
    } else if (group.status === "ignored") {
      hasIgnored = true;
    } else if (group.status === "suggestions") {
      hasSuggestionsStatus = true;
    }
    if (group.status !== "unknown-language") {
      allUnknownLanguage = false;
    }
    if (!group.complete) {
      complete = false;
    }
    if (stopReason === undefined && group.stopReason !== undefined && group.stopReason !== null) {
      stopReason = group.stopReason;
    }
    for (const suggestion of group.suggestions) {
      if (!seen.has(suggestion.word)) {
        seen.add(suggestion.word);
        suggestions.push(suggestion);
      }
    }
  }

  /** @type {import("../service-types.d.ts").SuggestStatus} */
  let status = "none";
  if (hasAccepted) {
    status = "accepted";
  } else if (hasIgnored) {
    status = "ignored";
  } else if (suggestions.length > 0 || hasSuggestionsStatus) {
    status = "suggestions";
  } else if (allUnknownLanguage) {
    status = "unknown-language";
  }

  /** @type {import("./suggest.d.ts").FlatSuggestOutcome} */
  const outcome = {
    word: answer.word,
    status,
    suggestions,
    complete,
    maxEditsApplied: answer.maxEditsApplied,
    groups: answer.results,
  };
  if (stopReason !== undefined) {
    outcome.stopReason = stopReason;
  }
  if (answer.screen !== undefined) {
    outcome.screen = answer.screen;
  }
  if (answer.documentCoverage !== undefined) {
    outcome.documentCoverage = answer.documentCoverage;
  }
  if (answer.stage !== undefined) {
    outcome.stage = answer.stage;
  }
  return outcome;
}
