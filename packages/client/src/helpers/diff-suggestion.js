const GRAPHEME_SEGMENTER =
  typeof Intl !== "undefined" && typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

const FALLBACK_GRAPHEME_RE = /\P{M}\p{M}*|\p{M}+/gu;

/**
 * Splits `text` into extended grapheme clusters using a cached
 * `Intl.Segmenter`, falling back to base-plus-combining-mark clusters when
 * `Intl.Segmenter` is unavailable. Does not alter Unicode normalization.
 * @param {string} text
 * @returns {string[]}
 */
export function splitGraphemes(text) {
  if (!text) {
    return [];
  }
  if (GRAPHEME_SEGMENTER !== null) {
    const out = [];
    for (const part of GRAPHEME_SEGMENTER.segment(text)) {
      out.push(part.segment);
    }
    return out;
  }
  return text.match(FALLBACK_GRAPHEME_RE) ?? [];
}

/**
 * Detects a single adjacent grapheme swap between equal-length sequences.
 * Returns the start index of the swapped pair, or `-1`.
 * @param {string[]} a
 * @param {string[]} b
 * @returns {number}
 */
function findAdjacentSwap(a, b) {
  if (a.length !== b.length || a.length < 2) {
    return -1;
  }
  let swapIndex = -1;
  for (let i = 0; i < a.length; i++) {
    if (a[i] === b[i]) {
      continue;
    }
    if (
      swapIndex === -1 &&
      i + 1 < a.length &&
      a[i] === b[i + 1] &&
      a[i + 1] === b[i]
    ) {
      swapIndex = i;
      i += 1;
      continue;
    }
    return -1;
  }
  return swapIndex;
}

/**
 * Appends a diff run, coalescing adjacent runs with the same `changed` flag
 * when the new run does not carry `removedBefore: true`.
 * @param {import("./diff-suggestion.d.ts").DiffRun[]} runs
 * @param {string} text
 * @param {boolean} changed
 * @param {boolean} removedBefore
 */
function pushRun(runs, text, changed, removedBefore) {
  const prev = runs[runs.length - 1];
  if (prev && prev.text !== "" && text !== "" && prev.changed === changed && !removedBefore) {
    prev.text += text;
    return;
  }
  runs.push({ text, changed, removedBefore });
}

/**
 * Computes a grapheme-level diff from `typed` to `suggested`, normalizing both
 * inputs to NFC first. Matches `card-core.js`'s `{ text, changed, removedBefore }[]`
 * contract, including the single adjacent-swap fast path and the trailing-deletion
 * sentinel `{ text: "", changed: false, removedBefore: true }`.
 *
 * @param {string} typed
 * @param {string} suggested
 * @returns {import("./diff-suggestion.d.ts").DiffRun[]}
 */
export function diffSuggestion(typed, suggested) {
  const a = splitGraphemes(typed.normalize("NFC"));
  const b = splitGraphemes(suggested.normalize("NFC"));
  const m = a.length;
  const n = b.length;

  if (m === 0 && n === 0) {
    return [];
  }
  if (m === 0) {
    return [{ text: b.join(""), changed: true, removedBefore: false }];
  }
  if (n === 0) {
    return [{ text: "", changed: false, removedBefore: true }];
  }

  const swapAt = findAdjacentSwap(a, b);
  if (swapAt !== -1) {
    /** @type {import("./diff-suggestion.d.ts").DiffRun[]} */
    const runs = [];
    if (swapAt > 0) {
      runs.push({ text: b.slice(0, swapAt).join(""), changed: false, removedBefore: false });
    }
    runs.push({ text: b[swapAt] + b[swapAt + 1], changed: true, removedBefore: false });
    if (swapAt + 2 < n) {
      runs.push({ text: b.slice(swapAt + 2).join(""), changed: false, removedBefore: false });
    }
    return runs;
  }

  // LCS DP table (bottom-right to top-left) so forward traversal emits canonical order.
  const stride = n + 1;
  const dp = new Int32Array((m + 1) * stride);
  for (let i = m - 1; i >= 0; i--) {
    const row = i * stride;
    const nextRow = (i + 1) * stride;
    for (let j = n - 1; j >= 0; j--) {
      if (a[i] === b[j]) {
        dp[row + j] = dp[nextRow + j + 1] + 1;
      } else {
        const down = dp[nextRow + j];
        const right = dp[row + j + 1];
        dp[row + j] = down >= right ? down : right;
      }
    }
  }

  /** @type {import("./diff-suggestion.d.ts").DiffRun[]} */
  const runs = [];
  let i = 0;
  let j = 0;
  let removedBefore = false;

  while (i < m && j < n) {
    if (a[i] === b[j]) {
      pushRun(runs, b[j], false, removedBefore);
      removedBefore = false;
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * stride + j] >= dp[i * stride + j + 1]) {
      removedBefore = true;
      i += 1;
    } else {
      pushRun(runs, b[j], true, removedBefore);
      removedBefore = false;
      j += 1;
    }
  }

  if (i < m) {
    removedBefore = true;
  }
  while (j < n) {
    pushRun(runs, b[j], true, removedBefore);
    removedBefore = false;
    j += 1;
  }
  if (removedBefore) {
    runs.push({ text: "", changed: false, removedBefore: true });
  }

  return runs;
}
