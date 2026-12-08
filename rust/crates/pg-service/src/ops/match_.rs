//! `match`: applies HermitCrab pattern text over a word list with Rust HC's own pattern matcher. Wire shape and limits: `docs/formats/serve-protocol.md`.

use pg_fst::work::WorkBudget;
use pg_grammar::chardef::CharDefId;
use pg_grammar::model::TableId;
use pg_rules::pattern_match::{
    compile_match, compile_match_engine, has_stray_boundary, segment_byte_spans,
};
use pg_rules::pattern_text::{boundary_char_def, parse_pattern, PatternError};
use pg_rules::shape_feat::segment_with_features_load as segment_with_features;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::envelope::{ErrorBody, ErrorCode, OpRequest};
use crate::ops::budget::{
    request_budget, DEFAULT_MAX_WORK, DEFAULT_WORD_TIMEOUT_MS, MAX_WORD_TIMEOUT_MS,
};
use crate::session::Session;

const VERSION: u32 = 1;
const MAX_PATTERN_BYTES: usize = 4096;
const DEFAULT_MAX_WORDS: usize = 100_000;
const HARD_MAX_WORDS: usize = 1_000_000;
const DEFAULT_MAX_MATCHES_PER_WORD: usize = 1000;
const HARD_MAX_MATCHES_PER_WORD: usize = 100_000;
const MAX_MATCHES_TOTAL: usize = 1_000_000;

const SUPPORTED_CONSTRUCTS: [&str; 9] = [
    "naturalClass",
    "literal",
    "optional",
    "repeat",
    "wordEdge",
    "morphemeBoundary",
    "environment",
    "featureBundle",
    "alphaVariable",
];
const GATED_CONSTRUCTS: [&str; 2] = ["featureValue", "alphaAcrossFeatures"];
/// Every error code this op can emit.
const ERROR_CODES: [&str; 11] = [
    "bad_request",
    "pattern_parse",
    "unknown_natural_class",
    "unknown_feature",
    "unsupported_construct",
    "boundary_needs_marked_input",
    "unknown_boundary_marker",
    "too_many_words",
    "words_file_unreadable",
    "pattern_compile_failed",
    "internal",
];
/// Every `reason` an `unsegmentable` word can carry.
const WORD_REASONS: [&str; 3] = [
    "no_character_definition",
    "boundary_in_unmarked_word",
    "unexpected_boundary",
];
const STATUSES: [&str; 3] = ["ok", "unsegmentable", "incomplete"];
const STOP_REASONS: [&str; 4] = ["match_cap", "total_match_cap", "work_limit", "deadline"];
/// What a segment is tested by: `engine` as rule application does (features), `identity` by exact segment and class membership.
const SEGMENT_TESTS: [&str; 2] = ["engine", "identity"];
const DEFAULT_SEGMENT_TEST: &str = "engine";
const REQUEST_FIELDS: [&str; 10] = [
    "pattern",
    "words",
    "wordsFile",
    "boundaryMarker",
    "boundaryMarkers",
    "maxWords",
    "maxMatchesPerWord",
    "maxWork",
    "wordTimeoutMs",
    "segmentTest",
];

/// The `interfaces.serveOps.match` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "constructs": {"supported": SUPPORTED_CONSTRUCTS, "gated": GATED_CONSTRUCTS},
        "errors": ERROR_CODES,
        "statuses": STATUSES,
        "stopReasons": STOP_REASONS,
        "request": REQUEST_FIELDS,
        "wordReasons": WORD_REASONS,
        "segmentTests": SEGMENT_TESTS,
        "defaultSegmentTest": DEFAULT_SEGMENT_TEST,
        "zeroWidth": "reported: a pattern that can match the empty string reports an empty match at every position its anchors allow",
        "offsets": "utf8ByteOffsetsInNfdText",
        "limits": {
            "maxPatternBytes": MAX_PATTERN_BYTES,
            "defaultMaxWords": DEFAULT_MAX_WORDS,
            "maxWords": HARD_MAX_WORDS,
            "defaultMaxMatchesPerWord": DEFAULT_MAX_MATCHES_PER_WORD,
            "maxMatchesPerWord": HARD_MAX_MATCHES_PER_WORD,
            "maxMatchesTotal": MAX_MATCHES_TOTAL,
            "defaultMaxWork": DEFAULT_MAX_WORK,
            "defaultWordTimeoutMs": DEFAULT_WORD_TIMEOUT_MS,
            "maxWordTimeoutMs": MAX_WORD_TIMEOUT_MS,
        },
    })
}

/// How a segment is tested against a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum SegmentTest {
    /// As rule application does, by features.
    Engine,
    /// By exact segment and class membership.
    Identity,
}

/// A `match` request: one pattern over a word list, from `words` or `wordsFile` (exactly one).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MatchRequest {
    /// HermitCrab pattern text, at most 4096 bytes, with natural classes in brackets.
    pub pattern: String,
    /// The words, in the order the answer returns them.
    #[serde(default)]
    pub words: Option<Vec<String>>,
    /// A file with one word per line (blank lines skipped), read by the server.
    #[serde(default)]
    pub words_file: Option<String>,
    /// The surface table's boundary character the words mark morpheme boundaries with; needed by a pattern with `+`.
    #[serde(default)]
    pub boundary_marker: Option<String>,
    /// More boundary characters the words may carry.
    #[serde(default)]
    pub boundary_markers: Vec<String>,
    /// Most words one request may carry, 1 to 1000000; default 100000.
    #[serde(default)]
    pub max_words: Option<u64>,
    /// Most spans kept for one word, 1 to 100000; default 1000.
    #[serde(default)]
    pub max_matches_per_word: Option<u64>,
    /// Matcher work units per word; lowers the server's cap for this request.
    #[serde(default)]
    pub max_work: Option<u64>,
    /// Wall-clock deadline per word in milliseconds; 0 takes the server's.
    #[serde(default)]
    pub word_timeout_ms: Option<u64>,
    /// `engine` (default) or `identity`.
    #[serde(default)]
    pub segment_test: Option<SegmentTest>,
}

/// A count request field's value: absent is `default`, else 1 to `hard`.
fn bounded(field: &str, given: Option<u64>, default: usize, hard: usize) -> Result<usize, String> {
    match given {
        None => Ok(default),
        Some(n) if n >= 1 && n as usize <= hard => Ok(n as usize),
        Some(_) => Err(format!("\"{field}\" must be an integer from 1 to {hard}")),
    }
}

impl OpRequest for MatchRequest {
    fn validate(&self) -> Result<(), String> {
        if self.pattern.len() > MAX_PATTERN_BYTES {
            return Err(format!("\"pattern\" exceeds {MAX_PATTERN_BYTES} bytes"));
        }
        if self.boundary_marker.as_deref() == Some("") {
            return Err("\"boundaryMarker\" must be a non-empty string".into());
        }
        if self.boundary_markers.iter().any(String::is_empty) {
            return Err("every entry of \"boundaryMarkers\" must be a non-empty string".into());
        }
        bounded(
            "maxWords",
            self.max_words,
            DEFAULT_MAX_WORDS,
            HARD_MAX_WORDS,
        )?;
        bounded(
            "maxMatchesPerWord",
            self.max_matches_per_word,
            DEFAULT_MAX_MATCHES_PER_WORD,
            HARD_MAX_MATCHES_PER_WORD,
        )?;
        match (&self.words, &self.words_file) {
            (Some(_), Some(_)) => Err("send \"words\" or \"wordsFile\", not both".into()),
            (None, None) => Err("\"words\" or \"wordsFile\" is required".into()),
            _ => Ok(()),
        }
    }
}

/// Why a word or the request stopped before every match was listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MatchStop {
    /// The word has more matches than `maxMatchesPerWord`.
    MatchCap,
    /// The request reached its total of 1000000 matches.
    TotalMatchCap,
    WorkLimit,
    Deadline,
}

/// What became of one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WordStatus {
    Ok,
    Unsegmentable,
    Incomplete,
}

/// Why a word has no segmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WordReason {
    NoCharacterDefinition,
    BoundaryInUnmarkedWord,
    UnexpectedBoundary,
}

/// Where a word stops segmenting.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UnsegmentableAt {
    /// The character index of the first character no definition covers.
    pub char_index: usize,
    /// Its UTF-8 byte offset in the word as sent.
    pub offset: usize,
}

/// One matched span.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MatchSpan {
    /// `[start, end)` in segments.
    pub segments: [usize; 2],
    /// `[start, end)` as UTF-8 byte offsets in the NFD text.
    pub offsets: [usize; 2],
    /// The segments left of the span, `[0, start)`.
    pub left: [usize; 2],
    /// The segments right of the span, `[end, count)`.
    pub right: [usize; 2],
}

/// One word's answer, in request order.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WordMatches {
    pub word: String,
    pub status: WordStatus,
    /// Why an `incomplete` word stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<MatchStop>,
    pub matches: Vec<MatchSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<UnsegmentableAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<WordReason>,
    /// The NFD text the offsets index, when it differs from `word`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalized: Option<String>,
}

impl WordMatches {
    fn new(word: &str, status: WordStatus) -> Self {
        Self {
            word: word.to_string(),
            status,
            stop: None,
            matches: Vec::new(),
            at: None,
            reason: None,
            normalized: None,
        }
    }
}

/// The answer to `match`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MatchAnswer {
    pub complete: bool,
    pub stop_reason: Option<MatchStop>,
    pub words: Vec<WordMatches>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boundary_marker: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub boundary_markers: Vec<String>,
}

fn pattern_error(e: PatternError) -> ErrorBody {
    match e {
        PatternError::Parse {
            token,
            offset,
            expected,
        } => ErrorBody::new(
            ErrorCode::PatternParse,
            format!(
                "unexpected {token:?} at offset {offset}; expected {}",
                expected.join(", ")
            ),
        )
        .with_field("token", token)
        .with_field("offset", offset)
        .with_field("expected", expected),
        PatternError::UnknownNaturalClass { name, offset, near } => ErrorBody::new(
            ErrorCode::UnknownNaturalClass,
            format!("no natural class named {name:?}"),
        )
        .with_field("name", name)
        .with_field("offset", offset)
        .with_field("near", json!(near)),
        PatternError::UnknownFeature { name, offset, near } => ErrorBody::new(
            ErrorCode::UnknownFeature,
            format!("no phonological feature named {name:?}"),
        )
        .with_field("name", name)
        .with_field("offset", offset)
        .with_field("near", json!(near)),
        PatternError::Unsupported { construct, offset } => ErrorBody::new(
            ErrorCode::UnsupportedConstruct,
            format!("{construct} is not served yet"),
        )
        .with_field("construct", construct)
        .with_field("offset", offset),
        PatternError::BoundaryNeedsMarkedInput { offset } => ErrorBody::new(
            ErrorCode::BoundaryNeedsMarkedInput,
            "a pattern with '+' needs words with marked boundaries; send \"boundaryMarker\"",
        )
        .with_field("offset", offset),
    }
}

fn too_many(got: usize, max: usize) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::TooManyWords,
        format!("{got} words exceed the limit of {max}"),
    )
    .with_field("words", got)
    .with_field("maxWords", max)
}

fn unknown_marker(marker: &str) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::UnknownBoundaryMarker,
        format!("{marker:?} is not a boundary character definition of the surface table"),
    )
    .with_field("boundaryMarker", marker)
}

/// Runs one `match` request; `Err` means it never ran, a limit is an `Ok` answer with `complete: false`.
pub(crate) fn run(session: &Session<'_>, request: &MatchRequest) -> Result<MatchAnswer, ErrorBody> {
    let g = session.grammar();
    let marker = request.boundary_marker.as_deref();
    let extra_markers = &request.boundary_markers;
    let max_words = bounded(
        "maxWords",
        request.max_words,
        DEFAULT_MAX_WORDS,
        HARD_MAX_WORDS,
    )
    .map_err(|m| ErrorBody::new(ErrorCode::BadRequest, m))?;
    let per_word = bounded(
        "maxMatchesPerWord",
        request.max_matches_per_word,
        DEFAULT_MAX_MATCHES_PER_WORD,
        HARD_MAX_MATCHES_PER_WORD,
    )
    .map_err(|m| ErrorBody::new(ErrorCode::BadRequest, m))?;
    let identity = request.segment_test == Some(SegmentTest::Identity);
    let (max_work, word_timeout) =
        request_budget(request.max_work, request.word_timeout_ms, session.morpher())?;
    let words: Vec<String> = match (&request.words, &request.words_file) {
        (Some(items), None) => {
            if items.len() > max_words {
                return Err(too_many(items.len(), max_words));
            }
            items.clone()
        }
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                ErrorBody::new(ErrorCode::WordsFileUnreadable, format!("{path}: {e}"))
                    .with_field("path", path.as_str())
            })?;
            let words: Vec<String> = text
                .lines()
                .map(|l| l.trim_end_matches('\r'))
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            if words.len() > max_words {
                return Err(too_many(words.len(), max_words));
            }
            words
        }
        _ => unreachable!("validate refused a request without exactly one word source"),
    };

    let Some(stratum) = g.strata.last() else {
        return Err(ErrorBody::new(ErrorCode::Internal, "grammar has no strata"));
    };
    let table_id: TableId = stratum.table;
    let table = &g.char_tables[table_id.0 as usize];
    let boundary: Option<CharDefId> = match marker {
        None => None,
        Some(m) => Some(boundary_char_def(table, m).ok_or_else(|| unknown_marker(m))?),
    };
    let mut allowed: Vec<CharDefId> = boundary.into_iter().collect();
    for m in extra_markers {
        let cd = boundary_char_def(table, m).ok_or_else(|| unknown_marker(m))?;
        if !allowed.contains(&cd) {
            allowed.push(cd);
        }
    }
    let parsed = parse_pattern(g, table, &request.pattern, boundary).map_err(pattern_error)?;
    let compile = if identity {
        compile_match
    } else {
        compile_match_engine
    };
    let compiled = compile(g, table_id, &parsed)
        .map_err(|e| ErrorBody::new(ErrorCode::PatternCompileFailed, e.0))?;

    let mut stop_reason: Option<MatchStop> = None;
    let mut total = 0usize;
    let mut out_words = Vec::with_capacity(words.len());
    for word in &words {
        if total >= MAX_MATCHES_TOTAL {
            stop_reason.get_or_insert(MatchStop::TotalMatchCap);
            let mut entry = WordMatches::new(word, WordStatus::Incomplete);
            entry.stop = Some(MatchStop::TotalMatchCap);
            out_words.push(entry);
            continue;
        }
        let shape = match segment_with_features(g, table, word) {
            Ok(s) => s,
            Err(e) => {
                let offset = word
                    .char_indices()
                    .nth(e.position)
                    .map_or(word.len(), |(b, _)| b);
                let mut entry = WordMatches::new(word, WordStatus::Unsegmentable);
                entry.at = Some(UnsegmentableAt {
                    char_index: e.position,
                    offset,
                });
                entry.reason = Some(WordReason::NoCharacterDefinition);
                out_words.push(entry);
                continue;
            }
        };
        if has_stray_boundary(&shape, &allowed) {
            let mut entry = WordMatches::new(word, WordStatus::Unsegmentable);
            entry.reason = Some(if !allowed.is_empty() {
                WordReason::UnexpectedBoundary
            } else {
                WordReason::BoundaryInUnmarkedWord
            });
            out_words.push(entry);
            continue;
        }
        let nfd = pg_grammar::nfd::nfd(word);
        let Some(seg_spans) = segment_byte_spans(table, &shape, &nfd) else {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                format!("cannot place segments of {word:?}"),
            ));
        };
        let n = seg_spans.len();
        let pos = |i: usize| seg_spans.get(i).map_or(nfd.len(), |s| s.0);
        let budget = WorkBudget::new(max_work).with_timeout(Some(word_timeout));
        let mut matches = {
            let _scope = budget.enter();
            compiled.matches(g, &shape)
        };
        if budget.stopped() || budget.retained_capped() {
            let stop = if budget.timed_out() {
                MatchStop::Deadline
            } else {
                MatchStop::WorkLimit
            };
            stop_reason.get_or_insert(stop);
            let mut entry = WordMatches::new(word, WordStatus::Incomplete);
            entry.stop = Some(stop);
            out_words.push(entry);
            continue;
        }
        let room = MAX_MATCHES_TOTAL - total;
        let all = matches.len();
        let stop = if all > room && room <= per_word {
            Some(MatchStop::TotalMatchCap)
        } else if all > per_word {
            Some(MatchStop::MatchCap)
        } else {
            None
        };
        matches.truncate(per_word.min(room));
        total += matches.len();
        let mut entry = WordMatches::new(word, WordStatus::Ok);
        entry.matches = matches
            .iter()
            .map(|m| {
                let start = pos(m.start);
                let end = if m.end > m.start {
                    seg_spans[m.end - 1].1
                } else {
                    start
                };
                MatchSpan {
                    segments: [m.start, m.end],
                    offsets: [start, end],
                    left: [0, m.start],
                    right: [m.end, n],
                }
            })
            .collect();
        if let Some(stop) = stop {
            entry.status = WordStatus::Incomplete;
            entry.stop = Some(stop);
            stop_reason.get_or_insert(stop);
        }
        if nfd != *word {
            entry.normalized = Some(nfd);
        }
        out_words.push(entry);
    }
    Ok(MatchAnswer {
        complete: stop_reason.is_none(),
        stop_reason,
        words: out_words,
        boundary_marker: marker.map(str::to_string),
        boundary_markers: extra_markers.clone(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::MatchRequest>(
            &super::REQUEST_FIELDS,
        );
    }
}
