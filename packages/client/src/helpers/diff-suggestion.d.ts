export interface DiffRun {
  text: string;
  changed: boolean;
  removedBefore: boolean;
}

/**
 * Splits `text` into extended grapheme clusters using a cached `Intl.Segmenter`
 * (with a combining-mark regex fallback when `Intl.Segmenter` is absent).
 */
export declare function splitGraphemes(text: string): string[];

/**
 * Computes a grapheme-level diff from `typed` to `suggested` after NFC
 * normalization, returning `{ text, changed, removedBefore }[]` (including the
 * trailing-deletion sentinel `{ text: "", changed: false, removedBefore: true }`).
 */
export declare function diffSuggestion(typed: string, suggested: string): DiffRun[];
