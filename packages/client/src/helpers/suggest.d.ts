import type {
  CoverageState,
  ScreenState,
  StopReason,
  SuggestAnswer,
  SuggestGroup,
  Suggestion,
  SuggestStatus,
} from "../service-types.js";

export interface FlatSuggestOutcome {
  word: string;
  status: SuggestStatus;
  suggestions: Suggestion[];
  complete: boolean;
  stopReason?: StopReason | undefined;
  maxEditsApplied: number;
  screen?: ScreenState | null | undefined;
  documentCoverage?: CoverageState | null | undefined;
  stage?: number | null | undefined;
  groups: SuggestGroup[];
}

/**
 * Flattens a `SuggestAnswer`'s language groups in order, deduplicates
 * suggestions by `word` (keeping the first occurrence), and derives an overall
 * `SuggestStatus` covering every schema status including `"ignored"`.
 *
 * Status precedence: `"accepted"` > `"ignored"` > `"suggestions"` > `"none"` > `"unknown-language"`.
 */
export declare function flattenSuggest(answer: SuggestAnswer): FlatSuggestOutcome;
