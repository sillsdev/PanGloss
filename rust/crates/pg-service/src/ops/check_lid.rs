//! Sentence-level language detection (`#916`), `text`/`spans` segmentation, and `documentLanguage` summary for `check`.

use std::collections::{BTreeMap, HashMap, HashSet};

use pg_analyzer::intake::PreparedToken;
use pg_analyzer::{Joining, NgramProfile, SegmentationProfile, MIN_NGRAM_CHARS};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use super::check::{
    check_non_word_policy, flag_script, remap_check_offsets, result, slot_policy_of,
    strip_nfc_decomposed_defects, CheckItem, CheckRequest, CheckResult,
};
use super::segment::HyphenMode;
use crate::bounds::Bounds;
use crate::envelope::{ErrorBody, ErrorCode};
use crate::non_word_rules::match_non_word;
use crate::session::{Session, SpellingSource};
use crate::text_policy::segment::segment_words_with_policy;
use crate::text_policy::TextPolicySnapshot;
use crate::verdict::{
    effective_case_eval, judge_dictionary_with_case_eval, judge_marked_with_case_eval,
    judge_with_marks, prepare_policy_word, rejected, Judged, Status, Verdicts,
};
use crate::wire::Utf16Index;
use crate::{Source, StopReason, UnsegmentableAt};

/// Minimum lead (in whole percent points) in mean trigram coverage for Rule A to break a vote tie.
pub(crate) const MIN_SENTENCE_NGRAM_MARGIN_PERCENT: usize = 10;

/// One decoded UTF-16 span over `CheckRequest::text`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckSpan {
    /// Start, in UTF-16 code units of the decoded text.
    pub start: u64,
    /// End, exclusive, in UTF-16 code units of the decoded text.
    pub end: u64,
    /// Ordered language set for this span; absent inherits `request.languages` (or session language).
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// True when `languages` came from explicit inline markup; never overridden by sentence detection.
    #[serde(default)]
    pub explicit: bool,
    /// True when a word spans multiple explicit runs/tags (`mixed` without parsing).
    #[serde(default)]
    pub mixed: bool,
}

/// How a sentence's winning language was selected when `assumed` and `explicit` are both `false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TieBreaker {
    AcceptedWords,
    Trigram,
    DeclaredOrder,
}

/// Accepted word count for one candidate language inside a sentence.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LanguageVote {
    pub language: String,
    pub accepted_words: usize,
}

/// Per-sentence language detection outcome emitted when `detectLanguages: true`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SentenceResult {
    /// UTF-16 half-open start offset in decoded `text` (present in `text` mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    /// UTF-16 half-open end offset in decoded `text` (present in `text` mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    /// Chosen language for non-explicit words in this sentence (or the fallback primary when `assumed: true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// True when zero non-explicit words were accepted by any declared language.
    pub assumed: bool,
    /// True when every word in the sentence was governed by explicit markup (no voting ran).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    /// Accepted word counts per candidate language in declared order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub votes: Vec<LanguageVote>,
    /// Total non-explicit words evaluated in this sentence.
    pub total_words: usize,
    /// How the winner was chosen when `assumed == false` and `explicit == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tie_breaker: Option<TieBreaker>,
}

/// Accepted word and character share for one language in `documentLanguage`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LanguageShare {
    pub language: String,
    pub words: usize,
    /// Word-forming grapheme clusters (`[\p{L}\p{N}]`).
    pub chars: usize,
    /// Share of accepted words in `0.0..=1.0`.
    pub share: f64,
}

/// Document-level primary language summary over accepted words (90% threshold).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DocumentLanguageSummary {
    /// Highest-share language, or `None` when zero words were accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    /// True when `acceptedWords > 0` and `top_words * 10 < accepted_words * 9`.
    pub multilingual: bool,
    /// False when zero words were accepted or the request stopped early (`cancelled`).
    pub complete: bool,
    /// Total `Status::Accepted` words across all `results`.
    pub accepted_words: usize,
    /// Per-language shares sorted descending by words, chars, then language tag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<LanguageShare>,
}

/// How one word entered checking.
enum WordKind<'a> {
    /// Returns `Status::Mixed` without parsing.
    Mixed,
    /// Checked against a single explicit run tag (never votes, never overridden).
    ExplicitRun(&'a str),
    /// Normal word or all-`None` runs.
    Word {
        languages: Option<&'a [String]>,
        detected_language: Option<&'a str>,
        explicit: bool,
    },
}

pub(super) struct PreparedWord<'a> {
    pub(super) sent: String,
    pub(super) nfd: String,
    pub(super) nfc: String,
    pub(super) start: Option<usize>,
    pub(super) end: Option<usize>,
    pub(super) sent_range: Option<(usize, usize)>,
    pub(super) sent_key: Option<usize>,
    kind: WordKind<'a>,
}

struct EvalEntry {
    language: Option<String>,
    source: Source,
    judged: Judged,
    grammar_slot: Option<usize>,
    dict_scripts: Option<HashSet<unicode_script::Script>>,
}

struct Pass1Item {
    final_result: Option<CheckResult>,
    evals: Vec<EvalEntry>,
    saw_grammar: bool,
    all_dict_scripts: Option<HashSet<unicode_script::Script>>,
}

struct SentenceGroup {
    start: Option<usize>,
    end: Option<usize>,
    word_indices: Vec<usize>,
    declared: Vec<String>,
    votes: HashMap<String, usize>,
    declared_pos: HashMap<String, usize>,
    voting_words: usize,
    winner: Option<String>,
    assumed: bool,
    explicit: bool,
    tie_breaker: Option<TieBreaker>,
}

fn bad(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

fn languages_required() -> ErrorBody {
    bad("this session holds multiple grammars; \"languages\" is required")
        .with_field("reason", "languages_required")
}

fn same_lang_set(a: Option<&[String]>, b: Option<&[String]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(x, y)| x.eq_ignore_ascii_case(y))
        }
        _ => false,
    }
}

fn profile_for_languages<'a>(
    session: &'a Session,
    languages: Option<&[String]>,
) -> Result<&'a SegmentationProfile, ErrorBody> {
    let Some(langs) = languages else {
        if session.is_multi_grammar() {
            return Err(languages_required());
        }
        let (_, profile) = session.segmentation_profile(None)?;
        return Ok(profile);
    };
    for tag in langs {
        if let Some((own, SpellingSource::Grammar(slot_idx))) = session.spelling_source(tag) {
            if let Ok((_, profile)) = session.segmentation_profile_of(slot_idx, Some(own)) {
                return Ok(profile);
            }
            if let Ok((_, profile)) = session.segmentation_profile_of(slot_idx, None) {
                return Ok(profile);
            }
        }
    }
    Ok(session.baseline_segmentation_profile())
}

/// Validate and extract words from `request.text` (and optional `request.spans`).
pub(super) fn prepare_text_words<'a>(
    session: &Session,
    request: &'a CheckRequest,
    bounds: &Bounds,
) -> Result<Vec<PreparedWord<'a>>, ErrorBody> {
    let text = request.text.as_deref().unwrap_or_default();
    let index = Utf16Index::new(text);
    // Validate all spans up front (same rules as `segment.rs`).
    let mut validated: Vec<(usize, usize, usize, usize, Option<&'a CheckSpan>)> = Vec::new();
    match &request.spans {
        Some(spans) => {
            validated.reserve(spans.len());
            let mut floor = 0usize;
            for (i, span) in spans.iter().enumerate() {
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
                if session.is_multi_grammar()
                    && !span.mixed
                    && span.languages.is_none()
                    && request.languages.is_none()
                {
                    return Err(languages_required());
                }
                floor = end;
                validated.push((start, end, from, to, Some(span)));
            }
        }
        None => {
            if session.is_multi_grammar() && request.languages.is_none() {
                return Err(languages_required());
            }
            if index.len() > 0 {
                validated.push((0, index.len(), 0, text.len(), None));
            }
        }
    }

    // UAX #29 sentence boundaries across the full decoded text.
    let mut u16_pos = 0usize;
    let sent_bounds: Vec<(usize, usize, usize, usize)> = text
        .split_sentence_bound_indices()
        .map(|(byte_start, slice)| {
            let u16_start = u16_pos;
            u16_pos += slice.encode_utf16().count();
            (byte_start, byte_start + slice.len(), u16_start, u16_pos)
        })
        .collect();

    let joining = match request.hyphens {
        Some(HyphenMode::Join) => Joining::JoinersAndHyphens,
        _ => Joining::Joiners,
    };

    let mut out = Vec::new();
    let mut sent_cursor = 0usize;
    let mut idx = 0usize;
    while idx < validated.len() {
        let run_start = idx;
        let mut run_end = idx + 1;
        while run_end < validated.len() && validated[run_end - 1].1 == validated[run_end].0 {
            run_end += 1;
        }
        let chunk = &validated[run_start..run_end];
        let u16_base = chunk[0].0;
        let byte_from = chunk[0].2;
        let byte_to = validated[run_end - 1].3;
        let all_mixed = chunk
            .iter()
            .all(|(_, _, _, _, span)| span.is_some_and(|s| s.mixed));
        let (profile, policy) = if all_mixed {
            (
                session.baseline_segmentation_profile(),
                &bounds.text_policy().effective,
            )
        } else {
            let profile_langs = chunk
                .iter()
                .find_map(|(_, _, _, _, span)| span.filter(|s| !s.mixed))
                .and_then(|s| s.languages.as_deref())
                .or(request.languages.as_deref());
            let slot_idx = profile_langs
                .into_iter()
                .flatten()
                .find_map(|tag| match session.spelling_source(tag) {
                    Some((_, SpellingSource::Grammar(idx))) => Some(idx),
                    _ => None,
                })
                .unwrap_or(0);
            (
                profile_for_languages(session, profile_langs)?,
                &bounds.text_policy_of(slot_idx).effective,
            )
        };

        for occ in segment_words_with_policy(&text[byte_from..byte_to], profile, joining, policy) {
            let w_u16_start = u16_base + occ.utf16[0];
            let w_u16_end = u16_base + occ.utf16[1];
            let w_byte_start = byte_from + occ.utf8[0];

            while sent_cursor + 1 < sent_bounds.len() && sent_bounds[sent_cursor].1 <= w_byte_start
            {
                sent_cursor += 1;
            }
            let sent_range = sent_bounds.get(sent_cursor).map(|&(_, _, ss, se)| (ss, se));
            let sent_key = (!sent_bounds.is_empty()).then_some(sent_cursor);

            let overlapping: Vec<&'a CheckSpan> = chunk
                .iter()
                .filter(|&&(ss, se, _, _, _)| ss < w_u16_end && se > w_u16_start)
                .filter_map(|&(_, _, _, _, span)| span)
                .collect();

            let kind = if overlapping.is_empty() {
                WordKind::Word {
                    languages: request.languages.as_deref(),
                    detected_language: None,
                    explicit: false,
                }
            } else if overlapping.iter().any(|s| s.mixed) {
                WordKind::Mixed
            } else if overlapping.len() == 1 {
                let s = overlapping[0];
                WordKind::Word {
                    languages: s.languages.as_deref().or(request.languages.as_deref()),
                    detected_language: None,
                    explicit: s.explicit,
                }
            } else {
                let explicit_spans: Vec<&'a CheckSpan> =
                    overlapping.iter().copied().filter(|s| s.explicit).collect();
                if explicit_spans.len() >= 2 {
                    let first_langs = explicit_spans[0]
                        .languages
                        .as_deref()
                        .or(request.languages.as_deref());
                    let differs = explicit_spans[1..].iter().any(|s| {
                        !same_lang_set(
                            first_langs,
                            s.languages.as_deref().or(request.languages.as_deref()),
                        )
                    });
                    if differs {
                        WordKind::Mixed
                    } else {
                        WordKind::Word {
                            languages: first_langs,
                            detected_language: None,
                            explicit: true,
                        }
                    }
                } else if let Some(only) = explicit_spans.first() {
                    WordKind::Word {
                        languages: only.languages.as_deref().or(request.languages.as_deref()),
                        detected_language: None,
                        explicit: true,
                    }
                } else {
                    let first = overlapping[0];
                    WordKind::Word {
                        languages: first.languages.as_deref().or(request.languages.as_deref()),
                        detected_language: None,
                        explicit: false,
                    }
                }
            };

            let nfd: String = occ.text.nfd().collect();
            let nfc: String = if request.detect_languages {
                occ.text.nfc().collect()
            } else {
                String::new()
            };
            out.push(PreparedWord {
                sent: occ.text,
                nfd,
                nfc,
                start: Some(w_u16_start),
                end: Some(w_u16_end),
                sent_range,
                sent_key,
                kind,
            });
        }
        idx = run_end;
    }
    Ok(out)
}

/// Extract words from `request.checks`, validating partial runs (`reason: "partial_run_language"`).
pub(super) fn prepare_check_words<'a>(
    checks: &'a [CheckItem],
    request: &'a CheckRequest,
) -> Result<Vec<PreparedWord<'a>>, ErrorBody> {
    let mut out = Vec::with_capacity(checks.len());
    for (i, check) in checks.iter().enumerate() {
        let (sent, kind) = match (&check.word, &check.runs) {
            (Some(word), _) => (
                word.clone(),
                WordKind::Word {
                    languages: check.languages.as_deref().or(request.languages.as_deref()),
                    detected_language: check.detected_language.as_deref(),
                    explicit: check.explicit == Some(true),
                },
            ),
            (None, Some(runs)) => {
                let all_some = runs.iter().all(|r| r.language.is_some());
                let all_none = runs.iter().all(|r| r.language.is_none());
                if !all_some && !all_none {
                    return Err(bad(format!(
                        "\"checks\"[{i}]: \"runs\" must have either all entries tagged with \"language\" or none"
                    ))
                    .with_field("reason", "partial_run_language"));
                }
                let joined: String = runs.iter().map(|r| r.text.as_str()).collect();
                if all_some {
                    let first = runs[0].language.as_deref().expect("all_some");
                    if runs
                        .iter()
                        .any(|r| !r.language.as_deref().unwrap().eq_ignore_ascii_case(first))
                    {
                        (joined, WordKind::Mixed)
                    } else {
                        (joined, WordKind::ExplicitRun(first))
                    }
                } else {
                    (
                        joined,
                        WordKind::Word {
                            languages: check.languages.as_deref().or(request.languages.as_deref()),
                            detected_language: check.detected_language.as_deref(),
                            explicit: check.explicit == Some(true),
                        },
                    )
                }
            }
            (None, None) => unreachable!("validated to carry a word or runs"),
        };
        let nfd: String = sent.nfd().collect();
        let nfc: String = if request.detect_languages {
            sent.nfc().collect()
        } else {
            String::new()
        };
        out.push(PreparedWord {
            sent,
            nfd,
            nfc,
            start: None,
            end: None,
            sent_range: None,
            sent_key: check.sentence,
            kind,
        });
    }
    Ok(out)
}

fn with_offsets(
    mut r: CheckResult,
    word: &PreparedWord<'_>,
    sentence: Option<usize>,
) -> CheckResult {
    r.start = word.start;
    r.end = word.end;
    r.sentence = sentence;
    r
}

fn resolve_held<'a>(
    session: &'a Session,
    order: &[Option<&'a str>],
) -> Result<Vec<(Option<String>, SpellingSource<'a>)>, ErrorBody> {
    let mut held = Vec::with_capacity(order.len());
    for &tag in order {
        match tag {
            None => {
                if session.is_multi_grammar() {
                    return Err(languages_required());
                }
                held.push((
                    session.check_language().map(str::to_string),
                    SpellingSource::Grammar(0),
                ));
            }
            Some(tag) => {
                if let Some((own, source)) = session.spelling_source(tag) {
                    held.push((Some(own.to_string()), source));
                }
            }
        }
    }
    Ok(held)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_source<'a>(
    verdicts: &mut Verdicts<'_>,
    policy_snap: &TextPolicySnapshot,
    request_policy: Option<pg_analyzer::CasePolicy>,
    marked: &mut HashSet<(Option<usize>, String)>,
    raw_word: &str,
    raw_nfd: &str,
    default_pw: &PreparedToken<'_>,
    language: Option<String>,
    spelling_source: SpellingSource<'a>,
) -> EvalEntry {
    let slot_policy = slot_policy_of(verdicts.bounds, spelling_source);
    let slot_pw = (slot_policy.stamp_sha256 != policy_snap.stamp_sha256)
        .then(|| prepare_policy_word(slot_policy, raw_word, raw_nfd));
    let nfd = slot_pw.as_ref().unwrap_or(default_pw).nfd.as_ref();
    let case_eval = effective_case_eval(
        verdicts.session,
        slot_policy,
        request_policy,
        language.as_deref(),
    );
    match spelling_source {
        SpellingSource::Grammar(slot_idx) => {
            let judged = judge_with_marks(
                verdicts,
                slot_idx,
                language.as_deref(),
                marked,
                nfd,
                case_eval,
            );
            let source = judged.by.unwrap_or(Source::Grammar);
            EvalEntry {
                language,
                source,
                judged,
                grammar_slot: Some(slot_idx),
                dict_scripts: None,
            }
        }
        SpellingSource::Dictionary(pack) => {
            let dict_scripts = (!pack.scripts().is_empty()).then(|| pack.scripts().clone());
            let mut hit = HashSet::new();
            let decided = judge_marked_with_case_eval(
                verdicts.bounds.marks(),
                &verdicts.lists,
                language.as_deref(),
                &mut hit,
                nfd,
                case_eval,
            );
            for w in hit {
                marked.insert((None, w));
            }
            let (source, judged) = match decided {
                Some(judged) => (judged.by.unwrap_or(Source::Fieldworks), judged),
                None => (
                    Source::Dictionary,
                    judge_dictionary_with_case_eval(pack, nfd, case_eval),
                ),
            };
            EvalEntry {
                language,
                source,
                judged,
                grammar_slot: None,
                dict_scripts,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_evals(
    session: &Session,
    policy_snap: &TextPolicySnapshot,
    request_policy: Option<pg_analyzer::CasePolicy>,
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
    raw_word: &str,
    pw: &PreparedToken<'_>,
    ordered_evals: Vec<&EvalEntry>,
    saw_grammar: bool,
    all_dict_scripts: Option<HashSet<unicode_script::Script>>,
) -> CheckResult {
    let mut undecided: Option<(Option<String>, Source, &Judged)> = None;
    let mut grammar_rejected: Option<(usize, Option<String>)> = None;
    for entry in ordered_evals {
        if entry.source == Source::Grammar
            && rejected(entry.judged.status, &entry.judged.limits)
            && grammar_rejected.is_none()
        {
            if let Some(slot_idx) = entry.grammar_slot {
                grammar_rejected = Some((slot_idx, entry.language.clone()));
            }
        }
        if matches!(entry.judged.status, Status::Accepted | Status::Ignored) {
            return CheckResult {
                status: entry.judged.status,
                language: entry.language.clone(),
                source: Some(entry.source),
                form: entry.judged.form,
                ..result(entry.judged.status)
            };
        }
        let better = match &undecided {
            None => true,
            Some((_, _, kept)) => {
                kept.status == Status::Misspelled && entry.judged.status == Status::Incomplete
            }
        };
        if better {
            undecided = Some((entry.language.clone(), entry.source, &entry.judged));
        }
    }
    let (language, source, judged) = undecided.expect("at least one language was held");
    let unsegmentable_at = if judged.status == Status::Incomplete {
        judged
            .invalid_shape_position
            .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(&pw.sent, pos))
    } else {
        None
    };
    let mut answer = CheckResult {
        status: judged.status,
        language,
        source: Some(source),
        form: judged.form,
        limits: judged.limits.clone(),
        unsegmentable_at,
        fix: None,
        foreign_letters: Vec::new(),
        out_of_inventory_letters: Vec::new(),
        encoding_defects: Vec::new(),
        rule_id: None,
        start: None,
        end: None,
        sentence: None,
    };
    if let (true, Some((slot_idx, language))) =
        (rejected(answer.status, &answer.limits), grammar_rejected)
    {
        let flag_policy = verdicts.bounds.text_policy_of(slot_idx);
        let flag_nfd = (flag_policy.stamp_sha256 != policy_snap.stamp_sha256)
            .then(|| raw_word.nfd().collect::<String>());
        let flag_pw = flag_nfd
            .as_deref()
            .map(|nfd| prepare_policy_word(flag_policy, raw_word, nfd));
        let active_pw = flag_pw.as_ref().unwrap_or(pw);
        let pre = active_pw.nfc_rewrite.as_ref().map(|_| {
            (
                answer.status,
                answer.form,
                answer.limits.clone(),
                answer.unsegmentable_at,
            )
        });
        let flag_lang = language.clone();
        let flag_case_eval =
            effective_case_eval(session, flag_policy, request_policy, flag_lang.as_deref());
        flag_script(
            session,
            slot_idx,
            flag_case_eval,
            verdicts,
            marked,
            &active_pw.sent,
            language,
            &mut answer,
        );
        if answer.status != Status::WrongScript
            && (active_pw.nfc_rewrite.is_some() || active_pw.eq_rewrite.is_some())
        {
            let raw_defects = crate::script::scan_encoding_defects(raw_word);
            if !raw_defects.is_empty() {
                if let Some(pre_saved) = pre {
                    strip_nfc_decomposed_defects(&mut answer, &raw_defects, active_pw, pre_saved);
                }
                answer.encoding_defects = raw_defects;
            }
        }
        if active_pw.changed() {
            remap_check_offsets(&mut answer, active_pw);
        }
        return answer;
    } else if !saw_grammar
        && answer.status == Status::Misspelled
        && answer.source == Some(Source::Dictionary)
    {
        if let Some(known) = all_dict_scripts {
            if let Some(foreign) = crate::script::foreign_if_wholly_other_script(&pw.sent, &known) {
                answer.status = Status::OtherScript;
                answer.form = None;
                answer.limits.clear();
                answer.foreign_letters = foreign;
            }
        }
    }
    if pw.changed() {
        remap_check_offsets(&mut answer, pw);
    }
    answer
}

fn eval_short_circuit_word(
    session: &Session,
    request: &CheckRequest,
    w: &PreparedWord<'_>,
    order: &[Option<&str>],
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
) -> Result<CheckResult, ErrorBody> {
    let held = resolve_held(session, order)?;
    if held.is_empty() {
        return Ok(result(Status::UnknownLanguage));
    }
    let policy_snap = slot_policy_of(verdicts.bounds, held[0].1);
    let pw = prepare_policy_word(policy_snap, &w.sent, &w.nfd);
    if policy_snap.effective.non_word_rules.any_enabled() {
        if let Some(early) = check_non_word_policy(
            request.case_policy,
            verdicts,
            marked,
            &held,
            policy_snap,
            &w.sent,
            &w.nfd,
            &pw,
        ) {
            return Ok(early);
        }
    }
    let (evals, saw_grammar, scripts) = eval_held_short_circuit(
        verdicts,
        marked,
        policy_snap,
        &w.sent,
        &w.nfd,
        &pw,
        request.case_policy,
        held,
    );
    let refs: Vec<&EvalEntry> = evals.iter().collect();
    Ok(finalize_evals(
        session,
        policy_snap,
        request.case_policy,
        verdicts,
        marked,
        &w.sent,
        &pw,
        refs,
        saw_grammar,
        scripts,
    ))
}

fn word_order<'a>(
    languages: Option<&'a [String]>,
    detected: Option<&'a str>,
) -> Vec<Option<&'a str>> {
    let Some(set) = languages else {
        return vec![None];
    };
    detected
        .into_iter()
        .chain(
            set.iter()
                .map(String::as_str)
                .filter(|tag| detected.is_none_or(|d| !d.eq_ignore_ascii_case(tag))),
        )
        .map(Some)
        .collect()
}

/// Evaluate `text`-mode words without sentence detection (`detectLanguages: false`).
pub(super) fn run_text_plain(
    session: &Session,
    request: &CheckRequest,
    words: &[PreparedWord<'_>],
    bounds: &Bounds,
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
) -> Result<(Vec<CheckResult>, Option<StopReason>), ErrorBody> {
    let mut results = Vec::with_capacity(words.len());
    let mut stop_reason = None;
    for w in words {
        if bounds.is_cancelled() || verdicts.cancelled {
            stop_reason = Some(StopReason::Cancelled);
            results.push(with_offsets(result(Status::Skipped), w, None));
            continue;
        }
        let one = match &w.kind {
            WordKind::Mixed => result(Status::Mixed),
            WordKind::ExplicitRun(tag) => {
                eval_short_circuit_word(session, request, w, &[Some(*tag)], verdicts, marked)?
            }
            WordKind::Word {
                languages,
                detected_language,
                ..
            } => {
                let order = word_order(*languages, *detected_language);
                eval_short_circuit_word(session, request, w, &order, verdicts, marked)?
            }
        };
        results.push(with_offsets(one, w, None));
    }
    Ok((results, stop_reason))
}

#[allow(clippy::too_many_arguments)]
fn eval_held_short_circuit(
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
    policy_snap: &TextPolicySnapshot,
    raw_word: &str,
    raw_nfd: &str,
    default_pw: &PreparedToken<'_>,
    request_policy: Option<pg_analyzer::CasePolicy>,
    held: Vec<(Option<String>, SpellingSource<'_>)>,
) -> (
    Vec<EvalEntry>,
    bool,
    Option<HashSet<unicode_script::Script>>,
) {
    let mut evals = Vec::with_capacity(held.len());
    let mut saw_grammar = false;
    let mut scripts: Option<HashSet<unicode_script::Script>> = Some(HashSet::new());
    for (language, source) in held {
        if matches!(source, SpellingSource::Grammar(_)) {
            saw_grammar = true;
        }
        let entry = evaluate_source(
            verdicts,
            policy_snap,
            request_policy,
            marked,
            raw_word,
            raw_nfd,
            default_pw,
            language,
            source,
        );
        if let Some(acc) = &mut scripts {
            if entry.grammar_slot.is_none() {
                match &entry.dict_scripts {
                    Some(s) => acc.extend(s.iter().copied()),
                    None => scripts = None,
                }
            }
        }
        let done = matches!(entry.judged.status, Status::Accepted | Status::Ignored);
        evals.push(entry);
        if done {
            break;
        }
    }
    (evals, saw_grammar, scripts)
}

fn active_supplied_ngrams(session: &Session, slot_idx: usize) -> Option<NgramProfile> {
    let snapshot = session.lexicon_snapshot_of(slot_idx)?;
    let mut extra = NgramProfile::default();
    let mut any = false;
    for entry in snapshot.entries() {
        if matches!(entry.state, pg_lexicon::ValidationState::Active) {
            let nfc: String = entry.stem.nfc().collect();
            extra.add(&nfc);
            any = true;
        }
    }
    any.then_some(extra)
}

/// Rule A tie-breaker: mean trigram coverage over eligible words (`len >= MIN_NGRAM_CHARS`).
fn trigram_tie_breaker(
    session: &Session,
    tied: &[String],
    declared_pos: &HashMap<String, usize>,
    words: &[&PreparedWord<'_>],
) -> Option<String> {
    let eligible: Vec<&str> = words
        .iter()
        .map(|w| w.nfc.as_str())
        .filter(|w| w.chars().count() >= MIN_NGRAM_CHARS)
        .collect();
    if eligible.is_empty() {
        return None;
    }
    let mut ranked: Vec<(&str, usize, usize)> = Vec::with_capacity(tied.len());
    for lang in tied {
        let pos = declared_pos.get(lang).copied().unwrap_or(usize::MAX);
        let sum = match session.spelling_source(lang) {
            Some((_, SpellingSource::Dictionary(pack))) => eligible
                .iter()
                .map(|w| pack.ngram_coverage_percent(w))
                .sum::<usize>(),
            Some((_, SpellingSource::Grammar(slot_idx))) => {
                let static_ngrams = session.static_ngrams_of(slot_idx);
                let live_extra = active_supplied_ngrams(session, slot_idx);
                eligible
                    .iter()
                    .map(|w| static_ngrams.coverage_percent_with(w, live_extra.as_ref()))
                    .sum::<usize>()
            }
            None => 0,
        };
        ranked.push((lang.as_str(), sum, pos));
    }
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
    let (top, second) = (ranked.first()?, ranked.get(1)?);
    let required_lead = MIN_SENTENCE_NGRAM_MARGIN_PERCENT * eligible.len();
    (top.1 >= second.1 + required_lead).then(|| top.0.to_string())
}

fn word_forming_graphemes(word: &str) -> usize {
    word.graphemes(true)
        .filter(|g| g.chars().any(char::is_alphanumeric))
        .count()
}

fn summarize_accepted(
    words: &[PreparedWord<'_>],
    results: &[CheckResult],
    complete_when_nonzero: bool,
) -> DocumentLanguageSummary {
    let mut accepted_words = 0usize;
    let mut by_lang: HashMap<String, (String, usize, usize)> = HashMap::new();
    for (w, r) in words.iter().zip(results.iter()) {
        if r.status != Status::Accepted {
            continue;
        }
        accepted_words += 1;
        if let Some(lang) = &r.language {
            let key = lang.to_ascii_lowercase();
            let chars = word_forming_graphemes(&w.nfc);
            let entry = by_lang
                .entry(key)
                .or_insert_with(|| (lang.clone(), 0usize, 0usize));
            entry.1 += 1;
            entry.2 += chars;
        }
    }
    let mut shares: Vec<LanguageShare> = by_lang
        .into_values()
        .map(|(language, count, chars)| LanguageShare {
            language,
            words: count,
            chars,
            share: if accepted_words > 0 {
                count as f64 / accepted_words as f64
            } else {
                0.0
            },
        })
        .collect();
    shares.sort_by(|a, b| {
        b.words
            .cmp(&a.words)
            .then_with(|| b.chars.cmp(&a.chars))
            .then_with(|| {
                a.language
                    .to_ascii_lowercase()
                    .cmp(&b.language.to_ascii_lowercase())
            })
    });
    let primary = shares.first().map(|s| s.language.clone());
    let multilingual = accepted_words > 0
        && shares
            .first()
            .is_some_and(|top| top.words * 10 < accepted_words * 9);
    let complete = complete_when_nonzero && accepted_words > 0;
    DocumentLanguageSummary {
        primary,
        multilingual,
        complete,
        accepted_words,
        shares,
    }
}

/// Group words into ordered sentence groups.
fn build_sentences(words: &[PreparedWord<'_>]) -> (Vec<SentenceGroup>, Vec<usize>) {
    let mut some_groups: BTreeMap<usize, usize> = BTreeMap::new();
    let mut none_group: Option<usize> = None;
    let mut groups: Vec<SentenceGroup> = Vec::new();
    let mut word_to_sent = Vec::with_capacity(words.len());

    // Pre-assign `Some(key)` groups in sorted key order so contiguous 0..N keys keep their indices.
    let mut keys: Vec<usize> = words.iter().filter_map(|w| w.sent_key).collect();
    keys.sort_unstable();
    keys.dedup();
    for key in keys {
        let idx = groups.len();
        some_groups.insert(key, idx);
        groups.push(SentenceGroup {
            start: None,
            end: None,
            word_indices: Vec::new(),
            declared: Vec::new(),
            votes: HashMap::new(),
            declared_pos: HashMap::new(),
            voting_words: 0,
            winner: None,
            assumed: false,
            explicit: false,
            tie_breaker: None,
        });
    }

    for (wi, w) in words.iter().enumerate() {
        let si = match w.sent_key {
            Some(key) => some_groups[&key],
            None => *none_group.get_or_insert_with(|| {
                let idx = groups.len();
                groups.push(SentenceGroup {
                    start: None,
                    end: None,
                    word_indices: Vec::new(),
                    declared: Vec::new(),
                    votes: HashMap::new(),
                    declared_pos: HashMap::new(),
                    voting_words: 0,
                    winner: None,
                    assumed: false,
                    explicit: false,
                    tie_breaker: None,
                });
                idx
            }),
        };
        let g = &mut groups[si];
        if g.start.is_none() {
            if let Some((ss, se)) = w.sent_range {
                g.start = Some(ss);
                g.end = Some(se);
            }
        }
        g.word_indices.push(wi);
        word_to_sent.push(si);
    }
    (groups, word_to_sent)
}

/// Run sentence-level LID (`detectLanguages: true`): Pass 1 votes via `Verdicts`, Pass 2 emits from the matrix.
#[allow(clippy::type_complexity)]
pub(super) fn run_with_lid(
    session: &Session,
    request: &CheckRequest,
    words: &[PreparedWord<'_>],
    bounds: &Bounds,
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
) -> Result<
    (
        Vec<CheckResult>,
        Vec<SentenceResult>,
        DocumentLanguageSummary,
        Option<StopReason>,
    ),
    ErrorBody,
> {
    let (mut groups, word_to_sent) = build_sentences(words);
    let mut pass1: Vec<Pass1Item> = Vec::with_capacity(words.len());
    let mut stop_reason = None;

    let policy_snap = verdicts.bounds.text_policy();

    // Pass 1: evaluate all held candidate languages once through Verdicts and collect sentence votes.
    for (wi, w) in words.iter().enumerate() {
        let si = word_to_sent[wi];
        if bounds.is_cancelled() || verdicts.cancelled {
            stop_reason = Some(StopReason::Cancelled);
            pass1.push(Pass1Item {
                final_result: Some(with_offsets(result(Status::Skipped), w, Some(si))),
                evals: Vec::new(),
                saw_grammar: false,
                all_dict_scripts: None,
            });
            continue;
        }
        match &w.kind {
            WordKind::Mixed => pass1.push(Pass1Item {
                final_result: Some(with_offsets(result(Status::Mixed), w, Some(si))),
                evals: Vec::new(),
                saw_grammar: false,
                all_dict_scripts: None,
            }),
            WordKind::ExplicitRun(tag) => {
                let res =
                    eval_short_circuit_word(session, request, w, &[Some(*tag)], verdicts, marked)?;
                pass1.push(Pass1Item {
                    final_result: Some(with_offsets(res, w, Some(si))),
                    evals: Vec::new(),
                    saw_grammar: false,
                    all_dict_scripts: None,
                });
            }
            WordKind::Word {
                languages,
                detected_language,
                explicit: true,
            } => {
                let order = word_order(*languages, *detected_language);
                let res = eval_short_circuit_word(session, request, w, &order, verdicts, marked)?;
                pass1.push(Pass1Item {
                    final_result: Some(with_offsets(res, w, Some(si))),
                    evals: Vec::new(),
                    saw_grammar: false,
                    all_dict_scripts: None,
                });
            }
            WordKind::Word {
                languages,
                explicit: false,
                ..
            } => {
                // Keep declared order for `votes[]`, `declared-order`, and `assumed` `D[0]`; Pass 2 applies per-item `detectedLanguage`.
                let order = word_order(*languages, None);
                let held = resolve_held(session, &order)?;
                let g = &mut groups[si];
                g.voting_words += 1;
                if held.is_empty() {
                    pass1.push(Pass1Item {
                        final_result: Some(with_offsets(
                            result(Status::UnknownLanguage),
                            w,
                            Some(si),
                        )),
                        evals: Vec::new(),
                        saw_grammar: false,
                        all_dict_scripts: None,
                    });
                    continue;
                }
                for (language, _) in &held {
                    if let Some(lang) = language {
                        if !g.declared_pos.contains_key(lang) {
                            let pos = g.declared.len();
                            g.declared.push(lang.clone());
                            g.declared_pos.insert(lang.clone(), pos);
                        }
                    }
                }
                let primary_policy = slot_policy_of(verdicts.bounds, held[0].1);
                let pw = prepare_policy_word(primary_policy, &w.sent, &w.nfd);
                if primary_policy.effective.non_word_rules.any_enabled()
                    && match_non_word(&pw.sent, &primary_policy.effective.non_word_rules).is_some()
                {
                    if let Some(early) = check_non_word_policy(
                        request.case_policy,
                        verdicts,
                        marked,
                        &held,
                        primary_policy,
                        &w.sent,
                        &w.nfd,
                        &pw,
                    ) {
                        if early.status == Status::Accepted {
                            if let Some(lang) = &early.language {
                                *g.votes.entry(lang.clone()).or_default() += 1;
                            }
                        }
                        pass1.push(Pass1Item {
                            final_result: Some(with_offsets(early, w, Some(si))),
                            evals: Vec::new(),
                            saw_grammar: false,
                            all_dict_scripts: None,
                        });
                        continue;
                    }
                }
                let mut evals = Vec::with_capacity(held.len());
                let mut saw_grammar = false;
                let mut scripts: Option<HashSet<unicode_script::Script>> = Some(HashSet::new());
                for (language, source) in held {
                    if matches!(source, SpellingSource::Grammar(_)) {
                        saw_grammar = true;
                    }
                    let entry = evaluate_source(
                        verdicts,
                        primary_policy,
                        request.case_policy,
                        marked,
                        &w.sent,
                        &w.nfd,
                        &pw,
                        language,
                        source,
                    );
                    if let Some(acc) = &mut scripts {
                        if entry.grammar_slot.is_none() {
                            match &entry.dict_scripts {
                                Some(s) => acc.extend(s.iter().copied()),
                                None => scripts = None,
                            }
                        }
                    }
                    if entry.judged.status == Status::Accepted {
                        if let Some(lang) = &entry.language {
                            *g.votes.entry(lang.clone()).or_default() += 1;
                        }
                    }
                    evals.push(entry);
                }
                pass1.push(Pass1Item {
                    final_result: None,
                    evals,
                    saw_grammar,
                    all_dict_scripts: scripts,
                });
            }
        }
    }

    // Decide non-assumed sentences (voting_words > 0 && best_votes > 0) and truly explicit sentences.
    for g in &mut groups {
        let has_non_explicit = g.word_indices.iter().any(|&wi| {
            matches!(
                words[wi].kind,
                WordKind::Word {
                    explicit: false,
                    ..
                }
            )
        });
        let has_explicit = g.word_indices.iter().any(|&wi| {
            !matches!(
                words[wi].kind,
                WordKind::Word {
                    explicit: false,
                    ..
                }
            )
        });
        if !has_non_explicit && has_explicit {
            g.explicit = true;
            continue;
        }
        if g.voting_words == 0 {
            continue;
        }
        let best_votes = g
            .declared
            .iter()
            .map(|l| g.votes.get(l).copied().unwrap_or(0))
            .max()
            .unwrap_or(0);
        if best_votes == 0 {
            g.assumed = true;
            continue;
        }
        let tied: Vec<String> = g
            .declared
            .iter()
            .filter(|l| g.votes.get(*l).copied().unwrap_or(0) == best_votes)
            .cloned()
            .collect();
        if tied.len() == 1 {
            g.winner = Some(tied[0].clone());
            g.tie_breaker = Some(TieBreaker::AcceptedWords);
        } else {
            let voting_word_refs: Vec<&PreparedWord<'_>> = g
                .word_indices
                .iter()
                .filter_map(|&wi| match words[wi].kind {
                    WordKind::Word {
                        explicit: false, ..
                    } => Some(&words[wi]),
                    _ => None,
                })
                .collect();
            if let Some(tri_winner) =
                trigram_tie_breaker(session, &tied, &g.declared_pos, &voting_word_refs)
            {
                g.winner = Some(tri_winner);
                g.tie_breaker = Some(TieBreaker::Trigram);
            } else {
                g.winner = Some(tied[0].clone());
                g.tie_breaker = Some(TieBreaker::DeclaredOrder);
            }
        }
    }

    // Pass 2a: emit results for explicit words and non-assumed sentences so we can compute the exact document primary.
    let mut results: Vec<Option<CheckResult>> = vec![None; words.len()];
    for (wi, item) in pass1.iter().enumerate() {
        let si = word_to_sent[wi];
        if let Some(final_res) = &item.final_result {
            results[wi] = Some(final_res.clone());
            continue;
        }
        let g = &groups[si];
        if g.assumed {
            continue;
        }
        let explicit_detected = match words[wi].kind {
            WordKind::Word {
                detected_language, ..
            } => detected_language,
            _ => None,
        };
        let preferred = explicit_detected.or(g.winner.as_deref());
        let ordered = order_evals(&item.evals, preferred);
        let eval_policy = ordered
            .first()
            .and_then(|e| e.grammar_slot)
            .map_or(policy_snap, |s| verdicts.bounds.text_policy_of(s));
        let pw = prepare_policy_word(eval_policy, &words[wi].sent, &words[wi].nfd);
        let res = finalize_evals(
            session,
            eval_policy,
            request.case_policy,
            verdicts,
            marked,
            &words[wi].sent,
            &pw,
            ordered,
            item.saw_grammar,
            item.all_dict_scripts.clone(),
        );
        results[wi] = Some(with_offsets(res, &words[wi], Some(si)));
    }

    // Compute document >= 90% primary language from all accepted words (assumed sentences have 0 accepted words).
    let partial_summary = {
        let mut accepted_words = 0usize;
        let mut by_lang: HashMap<String, (String, usize)> = HashMap::new();
        for (wi, res_opt) in results.iter().enumerate() {
            if let Some(r) = res_opt {
                if r.status == Status::Accepted {
                    accepted_words += 1;
                    if let Some(lang) = &r.language {
                        let key = lang.to_ascii_lowercase();
                        let entry = by_lang.entry(key).or_insert_with(|| (lang.clone(), 0usize));
                        entry.1 += 1;
                    }
                    let _ = wi;
                }
            }
        }
        let top = by_lang.into_values().max_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| b.0.to_ascii_lowercase().cmp(&a.0.to_ascii_lowercase()))
        });
        top.filter(|(_, count)| accepted_words > 0 && count * 10 >= accepted_words * 9)
            .map(|(lang, _)| lang)
    };

    // Pass 2b: finalize assumed sentences using >= 90% document primary if it is in D, else D[0].
    for g in &mut groups {
        if !g.assumed {
            continue;
        }
        let fallback = partial_summary
            .as_deref()
            .and_then(|prim| g.declared.iter().find(|l| l.eq_ignore_ascii_case(prim)))
            .cloned()
            .or_else(|| g.declared.first().cloned());
        g.winner = fallback;
        g.tie_breaker = None;
    }

    for (wi, item) in pass1.iter().enumerate() {
        if results[wi].is_some() {
            continue;
        }
        let si = word_to_sent[wi];
        let g = &groups[si];
        let ordered = order_evals(&item.evals, g.winner.as_deref());
        let eval_policy = ordered
            .first()
            .and_then(|e| e.grammar_slot)
            .map_or(policy_snap, |s| verdicts.bounds.text_policy_of(s));
        let pw = prepare_policy_word(eval_policy, &words[wi].sent, &words[wi].nfd);
        let res = finalize_evals(
            session,
            eval_policy,
            request.case_policy,
            verdicts,
            marked,
            &words[wi].sent,
            &pw,
            ordered,
            item.saw_grammar,
            item.all_dict_scripts.clone(),
        );
        results[wi] = Some(with_offsets(res, &words[wi], Some(si)));
    }

    let final_results: Vec<CheckResult> = results
        .into_iter()
        .map(|r| r.expect("every word received a result in Pass 2"))
        .collect();
    let sentences: Vec<SentenceResult> = groups
        .into_iter()
        .map(|g| {
            let votes = g
                .declared
                .iter()
                .map(|lang| LanguageVote {
                    accepted_words: g.votes.get(lang).copied().unwrap_or(0),
                    language: lang.clone(),
                })
                .collect();
            SentenceResult {
                start: g.start,
                end: g.end,
                language: g.winner,
                assumed: g.assumed,
                explicit: g.explicit,
                votes,
                total_words: g.voting_words,
                tie_breaker: g.tie_breaker,
            }
        })
        .collect();
    if stop_reason.is_none() && verdicts.cancelled {
        stop_reason = Some(StopReason::Cancelled);
    }
    let document_language = summarize_accepted(words, &final_results, stop_reason.is_none());
    Ok((final_results, sentences, document_language, stop_reason))
}

fn order_evals<'a>(evals: &'a [EvalEntry], preferred: Option<&str>) -> Vec<&'a EvalEntry> {
    let Some(pref) = preferred else {
        return evals.iter().collect();
    };
    let mut out = Vec::with_capacity(evals.len());
    for entry in evals {
        if entry
            .language
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case(pref))
        {
            out.push(entry);
        }
    }
    for entry in evals {
        if !entry
            .language
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case(pref))
        {
            out.push(entry);
        }
    }
    out
}
