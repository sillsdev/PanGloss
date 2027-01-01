import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  diffSuggestion,
  flattenSuggest,
  splitGraphemes,
  utf16RangeForCodePoint,
} from "../dist/helpers/index.js";

describe("splitGraphemes", () => {
  it("handles empty strings, combining marks, and ZWJ sequences", () => {
    assert.deepEqual(splitGraphemes(""), []);
    assert.deepEqual(splitGraphemes("e\u0301a"), ["e\u0301", "a"]);
    assert.deepEqual(splitGraphemes("👨‍👩‍👧a"), ["👨‍👩‍👧", "a"]);
    assert.deepEqual(splitGraphemes("🇬🇧x"), ["🇬🇧", "x"]);
  });
});

describe("diffSuggestion", () => {
  it("handles empty and equal inputs including NFC normalization", () => {
    assert.deepEqual(diffSuggestion("", ""), []);
    assert.deepEqual(diffSuggestion("cafe\u0301", "caf\u00e9"), [
      { text: "caf\u00e9", changed: false, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("abc", "abc"), [
      { text: "abc", changed: false, removedBefore: false },
    ]);
  });

  it("handles pure insertion, pure deletion, and trailing deletion sentinel", () => {
    assert.deepEqual(diffSuggestion("", "ab"), [
      { text: "ab", changed: true, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("ab", ""), [
      { text: "", changed: false, removedBefore: true },
    ]);
    assert.deepEqual(diffSuggestion("cats", "cat"), [
      { text: "cat", changed: false, removedBefore: false },
      { text: "", changed: false, removedBefore: true },
    ]);
  });

  it("handles leading and internal deletions without losing removedBefore", () => {
    assert.deepEqual(diffSuggestion("scats", "cats"), [
      { text: "cats", changed: false, removedBefore: true },
    ]);
    assert.deepEqual(diffSuggestion("caats", "cats"), [
      { text: "ca", changed: false, removedBefore: false },
      { text: "ts", changed: false, removedBefore: true },
    ]);
  });

  it("handles internal insertions and replacements", () => {
    assert.deepEqual(diffSuggestion("ct", "cat"), [
      { text: "c", changed: false, removedBefore: false },
      { text: "a", changed: true, removedBefore: false },
      { text: "t", changed: false, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("cat", "cut"), [
      { text: "c", changed: false, removedBefore: false },
      { text: "u", changed: true, removedBefore: true },
      { text: "t", changed: false, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("ab", "cd"), [
      { text: "cd", changed: true, removedBefore: true },
    ]);
  });

  it("uses the single adjacent grapheme swap fast path including combining marks and ZWJ", () => {
    assert.deepEqual(diffSuggestion("teh", "the"), [
      { text: "t", changed: false, removedBefore: false },
      { text: "he", changed: true, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("ab", "ba"), [
      { text: "ba", changed: true, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("a\u0301b", "b\u00e1"), [
      { text: "b\u00e1", changed: true, removedBefore: false },
    ]);
    assert.deepEqual(diffSuggestion("x👨‍👩‍👧ay", "xa👨‍👩‍👧y"), [
      { text: "x", changed: false, removedBefore: false },
      { text: "a👨‍👩‍👧", changed: true, removedBefore: false },
      { text: "y", changed: false, removedBefore: false },
    ]);
  });

  it("reconstructs the NFC suggested string when concatenating run texts", () => {
    const pairs = [
      ["hte", "the"],
      ["recieve", "receive"],
      ["cafe\u0301s", "cafe\u0301"],
      ["", "hello"],
      ["hello", ""],
      ["a\u0301b\u0302c", "c\u00e1b"],
    ];
    for (const [typed, suggested] of pairs) {
      const runs = diffSuggestion(typed, suggested);
      assert.equal(runs.map((r) => r.text).join(""), suggested.normalize("NFC"));
    }
  });
});

describe("utf16RangeForCodePoint", () => {
  it("handles BMP and astral-plane surrogate pairs", () => {
    const word = "a𐐷b"; // 𐐷 is 2 UTF-16 code units, 1 code point
    assert.deepEqual(utf16RangeForCodePoint(word, 0, "a"), { start: 0, end: 1 });
    assert.deepEqual(utf16RangeForCodePoint(word, 1, "𐐷"), { start: 1, end: 3 });
    assert.deepEqual(utf16RangeForCodePoint(word, 2, "b"), { start: 3, end: 4 });
    assert.deepEqual(utf16RangeForCodePoint(word, 2), { start: 3, end: 4 });
  });

  it("returns undefined for out-of-bounds, negative, non-integer, or mismatched letter", () => {
    assert.equal(utf16RangeForCodePoint("abc", -1), undefined);
    assert.equal(utf16RangeForCodePoint("abc", 1.5), undefined);
    assert.equal(utf16RangeForCodePoint("abc", 3), undefined);
    assert.equal(utf16RangeForCodePoint("abc", 1, "z"), undefined);
    assert.equal(utf16RangeForCodePoint("", 0), undefined);
  });
});

describe("flattenSuggest", () => {
  function baseGroup(overrides = {}) {
    return {
      candidatesTried: 10,
      complete: true,
      countsLoaded: false,
      maxEditsApplied: 1,
      scoringBasis: {
        documentShape: false,
        documentWords: false,
        morphLm: false,
        trainingShape: false,
        wordCounts: false,
      },
      screenedOut: 0,
      source: "grammar",
      status: "none",
      suggestions: [],
      verified: 1,
      weights: { language: "und", sha256: "abc" },
      ...overrides,
    };
  }

  it("deduplicates suggestions by word preserving first occurrence and metadata", () => {
    const first = { word: "kato", cost: 1, edits: 1, kind: "edit" };
    const dup = { word: "kato", cost: 2, edits: 1, kind: "case" };
    const second = { word: "bato", cost: 1.5, edits: 1, kind: "edit" };

    const flat = flattenSuggest({
      word: "kto",
      maxEditsApplied: 2,
      screen: "tooCostly",
      documentCoverage: "partial",
      stage: 2,
      results: [
        baseGroup({ status: "suggestions", suggestions: [first], complete: true }),
        baseGroup({
          status: "suggestions",
          suggestions: [dup, second],
          complete: false,
          stopReason: "deadline",
        }),
      ],
    });

    assert.equal(flat.status, "suggestions");
    assert.deepEqual(flat.suggestions, [first, second]);
    assert.equal(flat.complete, false);
    assert.equal(flat.stopReason, "deadline");
    assert.equal(flat.maxEditsApplied, 2);
    assert.equal(flat.screen, "tooCostly");
    assert.equal(flat.documentCoverage, "partial");
    assert.equal(flat.stage, 2);
    assert.equal(flat.groups.length, 2);
  });

  it("covers all SuggestStatus values including ignored and unknown-language", () => {
    assert.equal(
      flattenSuggest({
        word: "foo",
        maxEditsApplied: 0,
        results: [baseGroup({ status: "ignored" }), baseGroup({ status: "none" })],
      }).status,
      "ignored",
    );
    assert.equal(
      flattenSuggest({
        word: "foo",
        maxEditsApplied: 0,
        results: [baseGroup({ status: "accepted" }), baseGroup({ status: "ignored" })],
      }).status,
      "accepted",
    );
    assert.equal(
      flattenSuggest({
        word: "foo",
        maxEditsApplied: 0,
        results: [baseGroup({ status: "unknown-language" })],
      }).status,
      "unknown-language",
    );
    assert.equal(
      flattenSuggest({
        word: "foo",
        maxEditsApplied: 0,
        results: [baseGroup({ status: "none" }), baseGroup({ status: "unknown-language" })],
      }).status,
      "none",
    );
    assert.equal(
      flattenSuggest({
        word: "foo",
        maxEditsApplied: 0,
        results: [],
      }).status,
      "none",
    );
  });
});
