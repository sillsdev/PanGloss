/**
 * Maps a PanGloss wire code-point offset (`ScriptChange.at`, `ForeignLetter.at`)
 * to a UTF-16 `[start, end)` range inside `word`.
 * Returns `undefined` when `at` is out of bounds or not a non-negative integer,
 * or when `letter` is provided and does not match the code point at `at`.
 *
 * @param {string} word
 * @param {number} at
 * @param {string} [letter]
 * @returns {import("./positions.d.ts").Utf16Range | undefined}
 */
export function utf16RangeForCodePoint(word, at, letter) {
  if (!Number.isInteger(at) || at < 0) {
    return undefined;
  }
  let utf16 = 0;
  let cpIndex = 0;
  while (utf16 < word.length) {
    const cp = word.codePointAt(utf16);
    const width = cp !== undefined && cp > 0xffff ? 2 : 1;
    if (cpIndex === at) {
      if (letter !== undefined && word.slice(utf16, utf16 + width) !== letter) {
        return undefined;
      }
      return { start: utf16, end: utf16 + width };
    }
    utf16 += width;
    cpIndex += 1;
  }
  return undefined;
}
