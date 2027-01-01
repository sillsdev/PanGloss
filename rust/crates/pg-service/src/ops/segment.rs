//! `segment`: which characters form words, which join them, and where the words of a text are. Wire shape and the
//! offset rules: `docs/formats/serve-protocol.md`, "Op `segment`".

use pg_analyzer::{is_word_forming, joins_words, Joining, HYPHENS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::wire::{OffsetMap, Utf16Index};
use crate::StopReason;

const VERSION: u32 = 1;

impl ServiceOp for SegmentRequest {
    const NAME: &'static str = "segment";
    const PANIC_MESSAGE: &'static str = "segmenter panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "mode",
        "lang",
        "chars",
        "text",
        "spans",
        "offsetMap",
        "hyphens",
        "sentences",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        run(session, &self, bounds).map(|body| (0, AnswerBody::Segment(body)))
    }
}

const MODES: [&str; 3] = ["isWordForming", "joinsWords", "words"];
/// Characters one `isWordForming` or `joinsWords` request may ask about.
pub const MAX_CHARS: usize = 4096;
/// The longest `text`, in UTF-8 bytes: the line limit `serve` applies, held here so every adapter has it.
pub const MAX_TEXT_BYTES: usize = 1 << 20;
/// Spans one `words` request may carry.
pub const MAX_SPANS: usize = 65_536;

/// What a `segment` request asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum SegmentMode {
    /// Is each character in `chars` a word-forming character of the writing system?
    IsWordForming,
    /// Does each character in `chars` stay inside a word when word-forming characters are on both sides?
    JoinsWords,
    /// The words of `text`, with UTF-16 ranges.
    Words,
}

/// What a hyphen does to a word in a `words` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum HyphenMode {
    /// A hyphen ends a word, unless the writing system lists it as a letter. The default.
    End,
    /// One hyphen directly between two word-forming characters stays inside the word (`rata-rata`, `a-b-c`).
    Join,
}

/// A `segment` request. `isWordForming` and `joinsWords` take `chars` and optionally `lang`; `words` takes `text` and
/// optionally `spans` and `offsetMap`. A field of the other mode is refused.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SegmentRequest {
    pub mode: SegmentMode,
    /// A writing system tag of the project; absent means the default vernacular one. Not with `words`, whose spans carry theirs.
    #[serde(default)]
    pub lang: Option<String>,
    /// One Unicode scalar value per string, at most 4096.
    #[serde(default)]
    pub chars: Option<Vec<String>>,
    /// The decoded text, at most 1,048,576 UTF-8 bytes.
    #[serde(default)]
    pub text: Option<String>,
    /// Decoded UTF-16 ranges of `text` to segment, in order, not overlapping. Absent means all of `text`.
    #[serde(default)]
    pub spans: Option<Vec<SpanRequest>>,
    /// Sorted `[decodedIndex, rawOffset]` or `[decodedIndex, rawOffset, skippedBefore]` checkpoints; with it the answer's offsets are raw, without it decoded.
    #[serde(default)]
    pub offset_map: Option<Vec<Vec<u64>>>,
    /// `words` only. `join` keeps one hyphen (U+002D, U+2010, U+2011) between two word-forming characters inside the word; `end`, the default when absent, ends the word there. A hyphen the writing system lists is a letter either way.
    #[serde(default)]
    pub hyphens: Option<HyphenMode>,
    /// `words` only. When `true`, emit `sentences` spans and a 0-based `sentence` index on each word using FieldWorks `SegmentBreaker` rules. Absent or `false` omits both.
    #[serde(default)]
    pub sentences: Option<bool>,
}

/// One stretch of the decoded text and the writing system it is in.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SpanRequest {
    /// Start, in UTF-16 code units of the decoded text.
    pub start: u64,
    /// End, exclusive.
    pub end: u64,
    /// A writing system tag of the project; absent means the default vernacular one.
    #[serde(default)]
    pub lang: Option<String>,
}

impl OpRequest for SegmentRequest {
    fn validate(&self) -> Result<(), String> {
        let char_mode = self.mode != SegmentMode::Words;
        let mode = match self.mode {
            SegmentMode::IsWordForming => "isWordForming",
            SegmentMode::JoinsWords => "joinsWords",
            SegmentMode::Words => "words",
        };
        let refuse = |field: &str, present: bool, wanted: bool| match (present, wanted) {
            (true, false) => Err(format!("\"{field}\" does not go with mode \"{mode}\"")),
            (false, true) => Err(format!("mode \"{mode}\" needs \"{field}\"")),
            _ => Ok(()),
        };
        refuse("chars", self.chars.is_some(), char_mode)?;
        refuse("text", self.text.is_some(), !char_mode)?;
        // `lang` goes with the character modes; a span carries its own.
        refuse("lang", self.lang.is_some() && !char_mode, false)?;
        refuse("spans", self.spans.is_some() && char_mode, false)?;
        refuse("offsetMap", self.offset_map.is_some() && char_mode, false)?;
        refuse("hyphens", self.hyphens.is_some() && char_mode, false)?;
        refuse("sentences", self.sentences.is_some() && char_mode, false)?;
        if let Some(chars) = &self.chars {
            if chars.len() > MAX_CHARS {
                return Err(format!(
                    "\"chars\" has {} entries; the most is {MAX_CHARS}",
                    chars.len()
                ));
            }
            for (i, c) in chars.iter().enumerate() {
                if c.chars().count() != 1 {
                    return Err(format!(
                        "\"chars\"[{i}] must be exactly one Unicode scalar value, not {c:?}"
                    ));
                }
            }
        }
        if let Some(text) = &self.text {
            if text.len() > MAX_TEXT_BYTES {
                return Err(format!(
                    "\"text\" is {} bytes; the most is {MAX_TEXT_BYTES}",
                    text.len()
                ));
            }
        }
        if self.spans.as_ref().is_some_and(|s| s.len() > MAX_SPANS) {
            return Err(format!("\"spans\" has more than {MAX_SPANS} entries"));
        }
        Ok(())
    }
}

/// One sentence, in the coordinates the request asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SentenceSpan {
    /// UTF-16 start; raw when the request had an `offsetMap`, decoded otherwise.
    pub start: usize,
    pub end: usize,
}

/// One word, in the coordinates the request asked for.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Word {
    /// UTF-16 start; raw when the request had an `offsetMap`, decoded otherwise.
    pub start: usize,
    pub end: usize,
    /// The writing system of the span the word is in; absent for a grammar with no writing systems.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// The word as it is in the decoded text, not normalized.
    pub text: String,
    /// Zero-based index into `sentences`; absent unless the request set `sentences: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<usize>,
}

/// The answer to `segment`: `results` for the character modes, `words` for `words`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SegmentAnswer {
    pub mode: SegmentMode,
    /// The writing system the characters were judged in; absent for a grammar with no writing systems.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// One boolean per `chars` entry, in order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub results: Option<Vec<bool>>,
    /// The words of the spans, in text order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<Word>>,
    /// The sentences of the spans, in text order; absent unless the request set `sentences: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentences: Option<Vec<SentenceSpan>>,
    /// Why the answer is partial: the words (or results) finished so far are kept. Absent when it ran to the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.segment` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": SegmentRequest::REQUEST_FIELDS,
        "modes": MODES,
        "errors": SegmentRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
        "units": "UTF-16 code units, half-open; spans and offsetMap indexes are into the decoded text, answers are raw when offsetMap is sent",
        "limits": {"chars": MAX_CHARS, "textBytes": MAX_TEXT_BYTES, "spans": MAX_SPANS},
        "joiners": ["U+0027", "U+2019", "U+200D", "U+200C"],
        "hyphens": {"modes": ["end", "join"], "default": "end", "joiners": HYPHENS.iter().map(|c| format!("U+{:04X}", *c as u32)).collect::<Vec<_>>()},
        "sentences": {"default": false, "rule": "FieldWorks SegmentBreaker"},
        "profile": "the project's writing system, never the request: the default vernacular writing system's LDML exemplar characters plus the Unicode letters, marks and numbers; any other writing system gets the Unicode set alone",
    })
}

fn bad(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

fn policy_slot_for(session: &Session, lang: Option<&str>) -> usize {
    lang.and_then(|tag| match session.spelling_source(tag) {
        Some((_, crate::session::SpellingSource::Grammar(idx))) => Some(idx),
        _ => None,
    })
    .unwrap_or(0)
}

/// Answers one `segment` request.
pub(crate) fn run(
    session: &Session,
    request: &SegmentRequest,
    bounds: &Bounds,
) -> Result<SegmentAnswer, ErrorBody> {
    match request.mode {
        SegmentMode::Words => words(session, request, bounds),
        mode => {
            let (lang, profile) = session.segmentation_profile(request.lang.as_deref())?;
            let policy = &bounds
                .text_policy_of(policy_slot_for(session, lang))
                .effective;
            let chars = request.chars.as_deref().unwrap_or_default();
            let mut results = Vec::new();
            let mut stop_reason = None;
            for c in chars {
                stop_reason = bounds.stop_now(results.len());
                if stop_reason.is_some() {
                    break;
                }
                let ch = c.chars().next().expect("validated to be one scalar value");
                results.push(match mode {
                    SegmentMode::IsWordForming => is_word_forming(profile, ch),
                    _ => joins_words(ch) || policy.segmentation.has_joiner(ch),
                });
            }
            Ok(SegmentAnswer {
                mode,
                lang: lang.map(str::to_string),
                results: Some(results),
                words: None,
                sentences: None,
                stop_reason,
            })
        }
    }
}

fn words(
    session: &Session,
    request: &SegmentRequest,
    bounds: &Bounds,
) -> Result<SegmentAnswer, ErrorBody> {
    let text = request.text.as_deref().unwrap_or_default();
    let index = Utf16Index::new(text);
    let map = match &request.offset_map {
        Some(checkpoints) => OffsetMap::new(checkpoints, index.len()).map_err(bad)?,
        None => OffsetMap::IDENTITY,
    };
    let whole = [SpanRequest {
        start: 0,
        end: index.len() as u64,
        lang: None,
    }];
    let spans = match &request.spans {
        Some(s) => s.as_slice(),
        None => {
            if session.is_multi_grammar() {
                return Err(bad(
                    "this session holds multiple grammars; \"spans\" with \"lang\" is required",
                )
                .with_field("reason", "language_required"));
            }
            if index.len() == 0 {
                &[][..]
            } else {
                &whole[..]
            }
        }
    };
    let joining = match request.hyphens {
        Some(HyphenMode::Join) => Joining::JoinersAndHyphens,
        _ => Joining::Joiners,
    };
    let want_sentences = request.sentences.unwrap_or(false);
    let mut out = Vec::new();
    let mut out_sentences = Vec::new();
    let mut floor = 0usize;
    let mut stop_reason = None;
    'spans: for (i, span) in spans.iter().enumerate() {
        stop_reason = bounds.stop_now(out.len());
        if stop_reason.is_some() {
            break;
        }
        let (start, end) = (
            usize::try_from(span.start).unwrap_or(usize::MAX),
            usize::try_from(span.end).unwrap_or(usize::MAX),
        );
        if start >= end || end > index.len() || start < floor {
            return Err(bad(format!(
                "\"spans\"[{i}]: {start}..{end} must be non-empty, in order, not overlapping and within the text's {} UTF-16 units",
                index.len()
            )));
        }
        let (Some(from), Some(to)) = (index.byte(start), index.byte(end)) else {
            return Err(bad(format!(
                "\"spans\"[{i}]: {start}..{end} splits a surrogate pair"
            )));
        };
        floor = end;
        let (lang, profile) = session.segmentation_profile(span.lang.as_deref())?;
        let policy = &bounds
            .text_policy_of(policy_slot_for(session, lang))
            .effective;
        let slice = &text[from..to];
        let words =
            crate::text_policy::segment::segment_words_with_policy(slice, profile, joining, policy);
        let raw_sentences = if want_sentences {
            sentence_spans(slice, profile, &words)
        } else {
            Vec::new()
        };
        let mut sent_cursor = 0usize;
        let mut last_raw_sent: Option<usize> = None;
        let mut last_out_sent = 0usize;
        for word in words {
            if out.len() % 1024 == 1023 {
                stop_reason = bounds.stop_now(out.len());
                if stop_reason.is_some() {
                    break 'spans;
                }
            }
            let sentence = want_sentences.then(|| {
                while sent_cursor + 1 < raw_sentences.len()
                    && raw_sentences[sent_cursor].1 <= word.utf16[0]
                {
                    sent_cursor += 1;
                }
                if last_raw_sent != Some(sent_cursor) {
                    let (ss, se) = raw_sentences[sent_cursor];
                    debug_assert!(ss <= word.utf16[0] && word.utf16[1] <= se);
                    let s_idx = out_sentences.len();
                    out_sentences.push(SentenceSpan {
                        start: map.raw(start + ss),
                        end: map.raw_end(start + se),
                    });
                    last_raw_sent = Some(sent_cursor);
                    last_out_sent = s_idx;
                }
                last_out_sent
            });
            out.push(Word {
                start: map.raw(start + word.utf16[0]),
                end: map.raw_end(start + word.utf16[1]),
                lang: lang.map(str::to_string),
                text: word.text,
                sentence,
            });
        }
    }
    Ok(SegmentAnswer {
        mode: SegmentMode::Words,
        lang: None,
        results: None,
        words: Some(out),
        sentences: want_sentences.then_some(out_sentences),
        stop_reason,
    })
}

struct CharInfo {
    ch: char,
    u16_start: usize,
    u16_end: usize,
    word_forming: bool,
}

/// Hard line/paragraph breaks: LF, CR, Unicode Line Separator (FieldWorks `kChHardLB`), and Paragraph Separator.
fn is_hard_line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// FieldWorks `TsStringUtils.IsEndOfSentenceChar` (`liblcm`) table plus `U+00A7` forced segment break.
fn is_end_of_sentence_char(ch: char) -> bool {
    matches!(
        ch,
        '!' | '.'
            | '?'
            | '\u{055C}'
            | '\u{055E}'
            | '\u{0589}'
            | '\u{061F}'
            | '\u{06D4}'
            | '\u{0700}'
            | '\u{0701}'
            | '\u{0702}'
            | '\u{0964}'
            | '\u{0965}'
            | '\u{104A}'
            | '\u{104B}'
            | '\u{1362}'
            | '\u{1367}'
            | '\u{1368}'
            | '\u{166E}'
            | '\u{17D4}'
            | '\u{17D5}'
            | '\u{1803}'
            | '\u{1809}'
            | '\u{1944}'
            | '\u{1945}'
            | '\u{203C}'
            | '\u{203D}'
            | '\u{2047}'
            | '\u{2048}'
            | '\u{2049}'
            | '\u{3002}'
            | '\u{FE52}'
            | '\u{FE56}'
            | '\u{FE57}'
            | '\u{FF01}'
            | '\u{FF0E}'
            | '\u{FF1F}'
            | '\u{FF61}'
            | '\u{00A7}'
    )
}

/// Unicode 16.0 `General_Category=Decimal_Number` (`Nd`) ranges for FieldWorks `IsSpecialPeriod` parity.
const DECIMAL_DIGIT_RANGES: &[(u32, u32)] = &[
    (0x0030, 0x0039),
    (0x0660, 0x0669),
    (0x06F0, 0x06F9),
    (0x07C0, 0x07C9),
    (0x0966, 0x096F),
    (0x09E6, 0x09EF),
    (0x0A66, 0x0A6F),
    (0x0AE6, 0x0AEF),
    (0x0B66, 0x0B6F),
    (0x0BE6, 0x0BEF),
    (0x0C66, 0x0C6F),
    (0x0CE6, 0x0CEF),
    (0x0D66, 0x0D6F),
    (0x0DE6, 0x0DEF),
    (0x0E50, 0x0E59),
    (0x0ED0, 0x0ED9),
    (0x0F20, 0x0F29),
    (0x1040, 0x1049),
    (0x1090, 0x1099),
    (0x17E0, 0x17E9),
    (0x1810, 0x1819),
    (0x1946, 0x194F),
    (0x19D0, 0x19D9),
    (0x1A80, 0x1A89),
    (0x1A90, 0x1A99),
    (0x1B50, 0x1B59),
    (0x1BB0, 0x1BB9),
    (0x1C40, 0x1C49),
    (0x1C50, 0x1C59),
    (0xA620, 0xA629),
    (0xA8D0, 0xA8D9),
    (0xA900, 0xA909),
    (0xA9D0, 0xA9D9),
    (0xA9F0, 0xA9F9),
    (0xAA50, 0xAA59),
    (0xABF0, 0xABF9),
    (0xFF10, 0xFF19),
    (0x104A0, 0x104A9),
    (0x10D30, 0x10D39),
    (0x10D40, 0x10D49),
    (0x11066, 0x1106F),
    (0x110F0, 0x110F9),
    (0x11136, 0x1113F),
    (0x111D0, 0x111D9),
    (0x112F0, 0x112F9),
    (0x11450, 0x11459),
    (0x114D0, 0x114D9),
    (0x11650, 0x11659),
    (0x116C0, 0x116C9),
    (0x116D0, 0x116E3),
    (0x11730, 0x11739),
    (0x118E0, 0x118E9),
    (0x11950, 0x11959),
    (0x11BF0, 0x11BF9),
    (0x11C50, 0x11C59),
    (0x11D50, 0x11D59),
    (0x11DA0, 0x11DA9),
    (0x11F50, 0x11F59),
    (0x16130, 0x16139),
    (0x16A60, 0x16A69),
    (0x16AC0, 0x16AC9),
    (0x16B50, 0x16B59),
    (0x16D70, 0x16D79),
    (0x1CCF0, 0x1CCF9),
    (0x1D7CE, 0x1D7FF),
    (0x1E140, 0x1E149),
    (0x1E2F0, 0x1E2F9),
    (0x1E4F0, 0x1E4F9),
    (0x1E5F1, 0x1E5FA),
    (0x1E950, 0x1E959),
    (0x1FBF0, 0x1FBF9),
];

fn is_decimal_digit(ch: char) -> bool {
    let cp = ch as u32;
    DECIMAL_DIGIT_RANGES
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// FieldWorks `SegmentBreaker.IsSpecialPeriod`: non-leading `.`, exact 3-dot ellipsis `...`, or `Nd` decimal (`3.14`).
fn is_special_period(chars: &[CharInfo], i: usize) -> bool {
    if i > 0 && chars[i - 1].ch == '.' {
        return true;
    }
    if i + 1 >= chars.len() {
        return false;
    }
    if chars[i + 1].ch == '.' {
        if i + 2 >= chars.len() || chars[i + 2].ch != '.' {
            return false;
        }
        return i + 3 >= chars.len() || chars[i + 3].ch != '.';
    }
    i > 0 && is_decimal_digit(chars[i - 1].ch) && is_decimal_digit(chars[i + 1].ch)
}

fn is_eos_at(chars: &[CharInfo], i: usize) -> bool {
    let ch = chars[i].ch;
    if ch == '.' {
        return !is_special_period(chars, i);
    }
    is_end_of_sentence_char(ch)
}

/// Trimmed UTF-16 `[start, end)` sentences for one host span (FieldWorks `SegmentBreaker`); `words` stay word-forming (so `"1."` forms its own sentence when `"1"` is a word).
fn sentence_spans(
    slice: &str,
    profile: &pg_analyzer::SegmentationProfile,
    words: &[pg_analyzer::Occurrence],
) -> Vec<(usize, usize)> {
    if words.is_empty() {
        return Vec::new();
    }
    let mut chars = Vec::new();
    let mut u16_pos = 0usize;
    let mut word_idx = 0usize;
    for ch in slice.chars() {
        let u16_end = u16_pos + ch.len_utf16();
        while word_idx < words.len() && words[word_idx].utf16[1] <= u16_pos {
            word_idx += 1;
        }
        let in_word = words
            .get(word_idx)
            .is_some_and(|w| w.utf16[0] <= u16_pos && u16_end <= w.utf16[1]);
        chars.push(CharInfo {
            ch,
            u16_start: u16_pos,
            u16_end,
            word_forming: in_word || is_word_forming(profile, ch),
        });
        u16_pos = u16_end;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        AwaitingFirstWord,
        Building,
        FoundEos,
        AfterEosSpace,
    }

    let mut out = Vec::new();
    let mut state = State::AwaitingFirstWord;
    let mut cand_start: Option<usize> = None;
    let mut next_start: Option<usize> = None;
    let mut last_non_ws_end = 0usize;
    let mut sent_end = 0usize;

    for i in 0..chars.len() {
        let info = &chars[i];
        let ch = info.ch;
        if !info.word_forming && is_hard_line_break(ch) {
            match state {
                State::Building => {
                    if let Some(s) = cand_start {
                        out.push((s, last_non_ws_end));
                    }
                }
                State::FoundEos | State::AfterEosSpace => {
                    if let Some(s) = cand_start {
                        out.push((s, sent_end));
                    }
                }
                State::AwaitingFirstWord => {}
            }
            state = State::AwaitingFirstWord;
            cand_start = None;
            next_start = None;
            continue;
        }
        let is_ws = !info.word_forming && ch.is_whitespace();
        match state {
            State::AwaitingFirstWord => {
                if !is_ws {
                    if cand_start.is_none() {
                        cand_start = Some(info.u16_start);
                    }
                    last_non_ws_end = info.u16_end;
                    if info.word_forming {
                        state = State::Building;
                    }
                }
            }
            State::Building => {
                if !is_ws {
                    last_non_ws_end = info.u16_end;
                    if !info.word_forming && is_eos_at(&chars, i) {
                        state = State::FoundEos;
                        sent_end = info.u16_end;
                    }
                }
            }
            State::FoundEos => {
                if is_ws {
                    state = State::AfterEosSpace;
                    next_start = None;
                } else if info.word_forming {
                    if let Some(s) = cand_start {
                        out.push((s, sent_end));
                    }
                    cand_start = Some(info.u16_start);
                    last_non_ws_end = info.u16_end;
                    state = State::Building;
                } else {
                    last_non_ws_end = info.u16_end;
                    sent_end = info.u16_end;
                }
            }
            State::AfterEosSpace => {
                if !is_ws {
                    if info.word_forming {
                        if let Some(s) = cand_start {
                            out.push((s, sent_end));
                        }
                        cand_start = Some(next_start.unwrap_or(info.u16_start));
                        next_start = None;
                        last_non_ws_end = info.u16_end;
                        state = State::Building;
                    } else if next_start.is_none() {
                        next_start = Some(info.u16_start);
                    }
                }
            }
        }
    }

    match state {
        State::Building => {
            if let Some(s) = cand_start {
                out.push((s, last_non_ws_end));
            }
        }
        State::FoundEos | State::AfterEosSpace => {
            if let Some(s) = cand_start {
                out.push((s, sent_end));
            }
        }
        State::AwaitingFirstWord => {}
    }

    out
}
