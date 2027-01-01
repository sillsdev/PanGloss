export interface Utf16Range {
  start: number;
  end: number;
}

/**
 * Maps a PanGloss wire code-point offset (`ScriptChange.at`, `ForeignLetter.at`)
 * to a UTF-16 `[start, end)` range inside `word`. Returns `undefined` when out
 * of bounds or when `letter` does not match at that offset.
 */
export declare function utf16RangeForCodePoint(
  word: string,
  at: number,
  letter?: string | undefined,
): Utf16Range | undefined;
