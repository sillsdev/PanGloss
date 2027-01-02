//! Deterministic, aggregate-only added-word and typo-hijack stress suite for `speller-bench --added-word-stress` (#2209 S0).

use std::time::Instant;

use pg_lexicon::{
    lexicon_grammar_name, validate_shape, ClassSignature, EntryAuthority, EntryId, LexicalDate,
    LexiconDocument, SuppliedEntry, ValidationState, LEXICON_SCHEMA_VERSION,
};
use pg_service::cost_table::CostTableWire;
use pg_service::ops::lexicon::LexiconRequest;
use pg_service::ops::suggest::MAX_WORD_CHARS;
use pg_service::ops::word_lists::{WordListsMode, WordListsRequest};
use pg_service::{CallCtx, CancelToken, Op, Request, Response, Session, Status, WordListsDocument};
use serde::Serialize;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::corrupt::Rng;
use super::features::{suggest_grammar_word, FeatureRecorder};
use super::{check_grammar_words, percentile_ms, SpellerBenchConfig, SpellerBenchError};

/// Domain separator mixed into `config.seed` so stress generation never perturbs legacy RNG streams.
const STRESS_SEED_MIX: u64 = 0xAADD_ED17_57EE_5501;
/// Hard ceiling on stress cases per run so large grammars stay bounded even at high `--sample-size`.
const MAX_STRESS_CASES: usize = 50;
/// Maximum `(d, t)` candidates probed per accepted word while searching for grammar-rejected pairs.
const MAX_DECOY_PROBES: usize = 16;
/// Maximum `t_d` candidates probed per `(w, d)` pair while searching for a grammar-rejected typo of `d`.
const MAX_TYPO_PROBES: usize = 8;
/// Maximum productive `ClassSignature`s tried when checking whether an added stem surfaces freely.
const MAX_SIGNATURE_CANDIDATES: usize = 3;
/// Fixed timestamp embedded in synthetic `LexiconDocument` entries for byte-exact determinism.
const SYNTHETIC_ENTRY_DATE: &str = "2027-01-01 00:00:00.000";

/// Aggregate-only stress report emitted under `addedWordStress` when `--added-word-stress` is set.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddedWordStressReport {
    pub vouched_hijack: HijackBucketReport,
    pub vouched_typo_recall: RecallBucketReport,
    pub added_stem_hijack: HijackBucketReport,
    pub added_stem_typo_recall: RecallBucketReport,
}

/// Aggregate typo-hijack metrics when a synthetic d=1 decoy shares a d=1 typo with a gold word.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HijackBucketReport {
    pub cases: usize,
    pub gold_top1: usize,
    pub gold_top_k: usize,
    pub hijack_top1: usize,
    pub hijack_top_k: usize,
    pub median_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
}

/// Aggregate typo-recall metrics when corrupting a newly added word or stem by 1 edit.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallBucketReport {
    pub cases: usize,
    pub top1: usize,
    pub top_k: usize,
    pub median_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
}

impl HijackBucketReport {
    fn skipped(reason: &str) -> Self {
        Self {
            cases: 0,
            gold_top1: 0,
            gold_top_k: 0,
            hijack_top1: 0,
            hijack_top_k: 0,
            median_ms: 0.0,
            skipped_reason: Some(reason.to_string()),
        }
    }
}

impl RecallBucketReport {
    fn skipped(reason: &str) -> Self {
        Self {
            cases: 0,
            top1: 0,
            top_k: 0,
            median_ms: 0.0,
            skipped_reason: Some(reason.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
struct StressCase {
    gold: String,
    decoy: String,
    shared_typo: String,
    decoy_typo: Option<String>,
}

fn replace_char(chars: &[char], idx: usize, replacement: char) -> String {
    let mut out = String::with_capacity(chars.len());
    for (pos, &ch) in chars.iter().enumerate() {
        out.push(if pos == idx { replacement } else { ch });
    }
    out.nfc().collect()
}

fn delete_char(chars: &[char], idx: usize) -> String {
    let mut out = String::with_capacity(chars.len().saturating_sub(1));
    for (pos, &ch) in chars.iter().enumerate() {
        if pos != idx {
            out.push(ch);
        }
    }
    out.nfc().collect()
}

fn eq_case_folded_nfc(a: &str, b: &str) -> bool {
    a.to_lowercase().nfc().eq(b.to_lowercase().nfc())
}

/// Generates `(decoy, shared_typo)` pairs with edit distance 1 between all three of `gold`, `decoy`, and `shared_typo`.
fn candidate_decoy_pairs(
    gold: &str,
    alphabet: &[char],
    rng: &mut Rng,
) -> Vec<(String, String, usize)> {
    let chars: Vec<char> = gold.nfc().collect();
    let base_alpha: Vec<char> = alphabet
        .iter()
        .copied()
        .filter(|ch| !ch.is_whitespace() && !is_combining_mark(*ch))
        .collect();
    if chars.len() < 2 || base_alpha.len() < 2 {
        return Vec::new();
    }
    let start_pos = rng.gen_range(chars.len());
    let start_alpha = rng.gen_range(base_alpha.len());
    let mut out = Vec::new();

    // Primary: substitution-substitution at a non-combining position (`c -> a` for decoy, `c -> b` for typo).
    if base_alpha.len() >= 3 {
        for pos_off in 0..chars.len() {
            let idx = (start_pos + pos_off) % chars.len();
            let orig = chars[idx];
            if is_combining_mark(orig) {
                continue;
            }
            let mut choices = Vec::with_capacity(2);
            for a_off in 0..base_alpha.len() {
                let ch = base_alpha[(start_alpha + a_off) % base_alpha.len()];
                if ch != orig && !eq_case_folded_nfc(&ch.to_string(), &orig.to_string()) {
                    choices.push(ch);
                    if choices.len() == 2 {
                        break;
                    }
                }
            }
            if choices.len() == 2 {
                let decoy = replace_char(&chars, idx, choices[0]);
                let typo = replace_char(&chars, idx, choices[1]);
                if decoy.chars().count() == chars.len()
                    && typo.chars().count() == chars.len()
                    && !eq_case_folded_nfc(&decoy, gold)
                    && !eq_case_folded_nfc(&typo, gold)
                    && !eq_case_folded_nfc(&decoy, &typo)
                {
                    out.push((decoy, typo, idx));
                    if out.len() >= MAX_DECOY_PROBES {
                        return out;
                    }
                }
            }
        }
    }

    // Fallback (works for alphabet size >= 2): decoy substitutes `c -> a`, shared typo deletes `c`.
    for pos_off in 0..chars.len() {
        let idx = (start_pos + pos_off) % chars.len();
        let orig = chars[idx];
        if is_combining_mark(orig) {
            continue;
        }
        let Some(rep) = (0..base_alpha.len())
            .map(|a_off| base_alpha[(start_alpha + a_off) % base_alpha.len()])
            .find(|&ch| ch != orig && !eq_case_folded_nfc(&ch.to_string(), &orig.to_string()))
        else {
            continue;
        };
        let decoy = replace_char(&chars, idx, rep);
        let typo = delete_char(&chars, idx);
        if decoy.chars().count() == chars.len()
            && typo.chars().count() + 1 == chars.len()
            && !typo.is_empty()
            && !eq_case_folded_nfc(&decoy, gold)
            && !eq_case_folded_nfc(&typo, gold)
            && !eq_case_folded_nfc(&decoy, &typo)
        {
            out.push((decoy, typo, idx));
            if out.len() >= MAX_DECOY_PROBES {
                break;
            }
        }
    }
    out
}

/// Generates deterministic 1-edit corruptions of `decoy` distinct from `gold`, `decoy`, and `shared_typo`.
fn candidate_decoy_typos(
    gold: &str,
    decoy: &str,
    shared_typo: &str,
    avoid_idx: usize,
    alphabet: &[char],
    rng: &mut Rng,
) -> Vec<String> {
    let chars: Vec<char> = decoy.nfc().collect();
    let base_alpha: Vec<char> = alphabet
        .iter()
        .copied()
        .filter(|ch| !ch.is_whitespace() && !is_combining_mark(*ch))
        .collect();
    if chars.len() < 2 || base_alpha.is_empty() {
        return Vec::new();
    }
    let start_alpha = rng.gen_range(base_alpha.len());
    let mut out = Vec::new();

    for offset in 1..=chars.len() {
        let idx = (avoid_idx + offset) % chars.len();
        let orig = chars[idx];
        if is_combining_mark(orig) {
            continue;
        }
        for a_off in 0..base_alpha.len() {
            let ch = base_alpha[(start_alpha + a_off) % base_alpha.len()];
            if ch == orig || eq_case_folded_nfc(&ch.to_string(), &orig.to_string()) {
                continue;
            }
            let cand = replace_char(&chars, idx, ch);
            if cand.chars().count() == chars.len()
                && !eq_case_folded_nfc(&cand, gold)
                && !eq_case_folded_nfc(&cand, decoy)
                && !eq_case_folded_nfc(&cand, shared_typo)
            {
                out.push(cand);
                if out.len() >= MAX_TYPO_PROBES {
                    return out;
                }
                break;
            }
        }
    }
    if chars.len() >= 3 {
        let del_idx = (avoid_idx + 1) % chars.len();
        if !is_combining_mark(chars[del_idx]) {
            let cand = delete_char(&chars, del_idx);
            if !cand.is_empty()
                && cand.chars().count() + 1 == chars.len()
                && !eq_case_folded_nfc(&cand, gold)
                && !eq_case_folded_nfc(&cand, decoy)
                && !eq_case_folded_nfc(&cand, shared_typo)
            {
                out.push(cand);
            }
        }
    }
    out
}

fn build_stress_cases(
    session: &Session,
    accepted_words: &[String],
    alphabet: &[char],
    sample_size: usize,
    seed: u64,
) -> Result<Vec<StressCase>, String> {
    let limit = sample_size.min(MAX_STRESS_CASES);
    if limit == 0 || accepted_words.is_empty() || alphabet.len() < 2 {
        return Ok(Vec::new());
    }
    let mut rng = Rng::new(seed ^ STRESS_SEED_MIX);
    let grammar = session.grammar();
    let mut cases = Vec::new();
    for raw_gold in accepted_words {
        if cases.len() >= limit {
            break;
        }
        let gold: String = raw_gold.nfc().collect();
        let len = gold.chars().count();
        if !(2..MAX_WORD_CHARS).contains(&len) || gold.chars().any(char::is_whitespace) {
            continue;
        }
        let pairs = candidate_decoy_pairs(&gold, alphabet, &mut rng);
        if pairs.is_empty() {
            continue;
        }
        // Prefer shape-valid decoys so vouched and added-stem buckets compare the exact same triples.
        let mut chosen = None;
        for prefer_shape_valid in [true, false] {
            for (decoy, shared_typo, idx) in &pairs {
                if prefer_shape_valid && validate_shape(grammar, decoy).is_err() {
                    continue;
                }
                let statuses = check_grammar_words(session, &[decoy.clone(), shared_typo.clone()])?;
                if statuses.len() == 2
                    && statuses[0].0 == Status::Misspelled
                    && statuses[1].0 == Status::Misspelled
                {
                    chosen = Some((decoy.clone(), shared_typo.clone(), *idx));
                    break;
                }
            }
            if chosen.is_some() {
                break;
            }
        }
        let Some((decoy, shared_typo, idx)) = chosen else {
            continue;
        };
        let typo_cands =
            candidate_decoy_typos(&gold, &decoy, &shared_typo, idx, alphabet, &mut rng);
        let mut decoy_typo = None;
        if !typo_cands.is_empty() {
            let statuses = check_grammar_words(session, &typo_cands)?;
            for (cand, (status, _)) in typo_cands.into_iter().zip(statuses) {
                if status == Status::Misspelled {
                    decoy_typo = Some(cand);
                    break;
                }
            }
        }
        cases.push(StressCase {
            gold,
            decoy,
            shared_typo,
            decoy_typo,
        });
    }
    Ok(cases)
}

fn replace_vouched_word(session: &Session, lang: &str, decoy: Option<&str>) -> Result<(), String> {
    let accepted = decoy.into_iter();
    let doc = WordListsDocument::from_lists(lang, accepted, std::iter::empty::<&str>())
        .map_err(|e| e.message)?;
    let token = CancelToken::new();
    let ctx = CallCtx {
        cancel: &token,
        marks: None,
    };
    let req = Request {
        id: "bench-stress-wordlists".to_string(),
        schema_version: None,
        max_work: None,
        word_timeout_ms: None,
        max_mem_mib: None,
        op: Op::WordLists(WordListsRequest {
            mode: Some(WordListsMode::Replace),
            document: Some(doc.to_file_text()),
            path: None,
            language: None,
            edits: None,
        }),
    };
    match pg_service::handle(session, req, &ctx) {
        Response::Result(_) => Ok(()),
        Response::Error(err) => Err(err.message),
        Response::Partial(_) | Response::Bye(_) => {
            Err("unexpected non-result response for wordLists".to_string())
        }
    }
}

fn select_candidate_signatures(session: &Session) -> Result<Vec<ClassSignature>, String> {
    let lex = session.lexicon().map_err(|e| e.message)?;
    let mut sigs: Vec<ClassSignature> = lex.catalog().signatures().to_vec();
    sigs.sort_by(|a, b| {
        b.pos
            .is_some()
            .cmp(&a.pos.is_some())
            .then_with(|| (b.entry_count > 0).cmp(&(a.entry_count > 0)))
            .then_with(|| b.entry_count.cmp(&a.entry_count))
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
    sigs.truncate(MAX_SIGNATURE_CANDIDATES);
    Ok(sigs)
}

fn replace_single_stem_lexicon(
    session: &Session,
    grammar_name: &str,
    source_fingerprint: &str,
    sig: &ClassSignature,
    stem: &str,
    case_idx: u64,
) -> Result<(), String> {
    let mut id_bytes = [0u8; 16];
    id_bytes[..8].copy_from_slice(&0x2209_57EE_5500_0001u64.to_be_bytes());
    id_bytes[8..].copy_from_slice(&case_idx.to_be_bytes());
    let id = EntryId::from_bytes(id_bytes);
    let date = LexicalDate::parse(SYNTHETIC_ENTRY_DATE).map_err(|e| e.message)?;
    let doc = LexiconDocument {
        schema_version: LEXICON_SCHEMA_VERSION,
        grammar_name: grammar_name.to_string(),
        source_grammar_fingerprint: source_fingerprint.to_string(),
        gloss_language: None,
        signatures: vec![sig.clone()],
        entries: vec![SuppliedEntry {
            id,
            stem: stem.to_string(),
            gloss: String::new(),
            signatures: vec![sig.id.clone()],
            date_created: date.clone(),
            date_modified: date,
            authority: EntryAuthority::Supplied,
            state: ValidationState::Active,
        }],
    };
    let doc_value = serde_json::to_value(&doc).map_err(|e| e.to_string())?;
    let token = CancelToken::new();
    let ctx = CallCtx {
        cancel: &token,
        marks: None,
    };
    let req = Request {
        id: "bench-stress-lexicon".to_string(),
        schema_version: None,
        max_work: None,
        word_timeout_ms: None,
        max_mem_mib: None,
        op: Op::Lexicon(LexiconRequest {
            document: Some(doc_value),
            path: None,
            expected_revision: None,
            language: None,
            grammar_id: None,
        }),
    };
    match pg_service::handle(session, req, &ctx) {
        Response::Result(_) => Ok(()),
        Response::Error(err) => Err(err.message),
        Response::Partial(_) | Response::Bye(_) => {
            Err("unexpected non-result response for lexicon".to_string())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_vouched_buckets(
    session: &Session,
    cases: &[StressCase],
    config: &SpellerBenchConfig,
    cost_table: Option<&CostTableWire>,
    suggest_weights: Option<&pg_service::suggest_weights::SuggestWeights>,
    mut recorder: Option<&mut FeatureRecorder>,
) -> Result<(HijackBucketReport, RecallBucketReport), SpellerBenchError> {
    let capture = recorder.is_some();
    if cases.is_empty() {
        return Ok((
            HijackBucketReport::skipped("no_eligible_word_pairs"),
            RecallBucketReport::skipped("no_eligible_word_pairs"),
        ));
    }
    // Probe once before looping so a bound-language mismatch skips cleanly instead of failing.
    if replace_vouched_word(session, &config.lang, Some(&cases[0].decoy)).is_err() {
        return Ok((
            HijackBucketReport::skipped("word_lists_rejected"),
            RecallBucketReport::skipped("word_lists_rejected"),
        ));
    }

    let mut h_cases = 0usize;
    let mut h_gold_t1 = 0usize;
    let mut h_gold_tk = 0usize;
    let mut h_hijack_t1 = 0usize;
    let mut h_hijack_tk = 0usize;
    let mut h_latencies = Vec::with_capacity(cases.len());

    let mut r_cases = 0usize;
    let mut r_t1 = 0usize;
    let mut r_tk = 0usize;
    let mut r_latencies = Vec::with_capacity(cases.len());

    for (idx, case) in cases.iter().enumerate() {
        if idx > 0 {
            replace_vouched_word(session, &config.lang, Some(&case.decoy))
                .map_err(SpellerBenchError::Internal)?;
        }
        // Re-check after vouching so a newly accepted typo never counts as a false miss.
        let mut to_check = vec![case.shared_typo.clone()];
        if let Some(dt) = &case.decoy_typo {
            to_check.push(dt.clone());
        }
        let recheck =
            check_grammar_words(session, &to_check).map_err(SpellerBenchError::Internal)?;
        if recheck
            .first()
            .is_some_and(|(s, _)| *s == Status::Misspelled)
        {
            h_cases += 1;
            let started = Instant::now();
            let outcome = suggest_grammar_word(
                session,
                &case.shared_typo,
                config,
                cost_table,
                suggest_weights,
                &[],
                &[],
                capture,
            )
            .map_err(SpellerBenchError::Internal)?;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            h_latencies.push(elapsed_ms);
            if let Some(rec) = recorder.as_deref_mut() {
                rec.record(
                    "added_word_stress",
                    "vouched_hijack",
                    &case.shared_typo,
                    &case.gold,
                    Some(&case.decoy),
                    &[],
                    &[],
                    elapsed_ms,
                    &outcome,
                )
                .map_err(SpellerBenchError::OutputUnwritable)?;
            }
            if let Some(pos) = outcome.words.iter().position(|w| w == &case.gold) {
                if pos == 0 {
                    h_gold_t1 += 1;
                }
                h_gold_tk += 1;
            }
            if let Some(pos) = outcome.words.iter().position(|w| w == &case.decoy) {
                if pos == 0 {
                    h_hijack_t1 += 1;
                }
                h_hijack_tk += 1;
            }
        }
        if let Some(decoy_typo) = case.decoy_typo.as_deref() {
            if recheck
                .get(1)
                .is_some_and(|(s, _)| *s == Status::Misspelled)
            {
                r_cases += 1;
                let started = Instant::now();
                let recall_out = suggest_grammar_word(
                    session,
                    decoy_typo,
                    config,
                    cost_table,
                    suggest_weights,
                    &[],
                    &[],
                    capture,
                )
                .map_err(SpellerBenchError::Internal)?;
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                r_latencies.push(elapsed_ms);
                if let Some(rec) = recorder.as_deref_mut() {
                    rec.record(
                        "added_word_stress",
                        "vouched_typo_recall",
                        decoy_typo,
                        &case.decoy,
                        None,
                        &[],
                        &[],
                        elapsed_ms,
                        &recall_out,
                    )
                    .map_err(SpellerBenchError::OutputUnwritable)?;
                }
                if let Some(pos) = recall_out.words.iter().position(|w| w == &case.decoy) {
                    if pos == 0 {
                        r_t1 += 1;
                    }
                    r_tk += 1;
                }
            }
        }
    }
    let hijack = if h_cases == 0 {
        HijackBucketReport::skipped("no_eligible_word_pairs")
    } else {
        HijackBucketReport {
            cases: h_cases,
            gold_top1: h_gold_t1,
            gold_top_k: h_gold_tk,
            hijack_top1: h_hijack_t1,
            hijack_top_k: h_hijack_tk,
            median_ms: percentile_ms(&mut h_latencies, 0.50),
            skipped_reason: None,
        }
    };
    let recall = if r_cases == 0 {
        RecallBucketReport::skipped("no_eligible_typo_pairs")
    } else {
        RecallBucketReport {
            cases: r_cases,
            top1: r_t1,
            top_k: r_tk,
            median_ms: percentile_ms(&mut r_latencies, 0.50),
            skipped_reason: None,
        }
    };
    Ok((hijack, recall))
}

#[allow(clippy::too_many_arguments)]
fn evaluate_added_stem_buckets(
    session: &Session,
    cases: &[StressCase],
    config: &SpellerBenchConfig,
    cost_table: Option<&CostTableWire>,
    suggest_weights: Option<&pg_service::suggest_weights::SuggestWeights>,
    mut recorder: Option<&mut FeatureRecorder>,
) -> Result<(HijackBucketReport, RecallBucketReport), SpellerBenchError> {
    let capture = recorder.is_some();
    if cases.is_empty() {
        return Ok((
            HijackBucketReport::skipped("no_eligible_word_pairs"),
            RecallBucketReport::skipped("no_eligible_word_pairs"),
        ));
    }
    let lex = match session.lexicon() {
        Ok(lex) => lex,
        Err(_) => {
            return Ok((
                HijackBucketReport::skipped("lexicon_unavailable"),
                RecallBucketReport::skipped("lexicon_unavailable"),
            ));
        }
    };
    let grammar_name = lexicon_grammar_name(session.grammar()).unwrap_or_default();
    let fingerprint = lex.source_fingerprint().to_string();
    let sigs = match select_candidate_signatures(session) {
        Ok(sigs) if !sigs.is_empty() => sigs,
        Ok(_) => {
            return Ok((
                HijackBucketReport::skipped("no_productive_class_signature"),
                RecallBucketReport::skipped("no_productive_class_signature"),
            ));
        }
        Err(_) => {
            return Ok((
                HijackBucketReport::skipped("lexicon_unavailable"),
                RecallBucketReport::skipped("lexicon_unavailable"),
            ));
        }
    };

    let mut preferred_sig: Option<usize> = None;
    let mut saw_lexicon_error = false;
    let mut saw_accepted_attempt = false;
    let mut h_cases = 0usize;
    let mut h_gold_t1 = 0usize;
    let mut h_gold_tk = 0usize;
    let mut h_hijack_t1 = 0usize;
    let mut h_hijack_tk = 0usize;
    let mut h_latencies = Vec::with_capacity(cases.len());

    let mut r_cases = 0usize;
    let mut r_t1 = 0usize;
    let mut r_tk = 0usize;
    let mut r_latencies = Vec::with_capacity(cases.len());

    for (idx, case) in cases.iter().enumerate() {
        if validate_shape(session.grammar(), &case.decoy).is_err() {
            continue;
        }
        let order: Vec<usize> = match preferred_sig {
            Some(best) => std::iter::once(best)
                .chain((0..sigs.len()).filter(|&i| i != best))
                .collect(),
            None => (0..sigs.len()).collect(),
        };
        let mut accepted = false;
        for sig_idx in order {
            if replace_single_stem_lexicon(
                session,
                &grammar_name,
                &fingerprint,
                &sigs[sig_idx],
                &case.decoy,
                idx as u64,
            )
            .is_err()
            {
                saw_lexicon_error = true;
                continue;
            }
            saw_accepted_attempt = true;
            let statuses = check_grammar_words(session, std::slice::from_ref(&case.decoy))
                .map_err(SpellerBenchError::Internal)?;
            if statuses
                .first()
                .is_some_and(|(s, _)| *s == Status::Accepted)
            {
                preferred_sig = Some(sig_idx);
                accepted = true;
                break;
            }
        }
        if !accepted {
            continue;
        }

        // Re-check after adding the stem so a stem that causes a typo to parse is skipped.
        let mut to_check = vec![case.shared_typo.clone()];
        if let Some(dt) = &case.decoy_typo {
            to_check.push(dt.clone());
        }
        let recheck =
            check_grammar_words(session, &to_check).map_err(SpellerBenchError::Internal)?;
        if recheck
            .first()
            .is_some_and(|(s, _)| *s == Status::Misspelled)
        {
            h_cases += 1;
            let started = Instant::now();
            let outcome = suggest_grammar_word(
                session,
                &case.shared_typo,
                config,
                cost_table,
                suggest_weights,
                &[],
                &[],
                capture,
            )
            .map_err(SpellerBenchError::Internal)?;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            h_latencies.push(elapsed_ms);
            if let Some(rec) = recorder.as_deref_mut() {
                rec.record(
                    "added_word_stress",
                    "added_stem_hijack",
                    &case.shared_typo,
                    &case.gold,
                    Some(&case.decoy),
                    &[],
                    &[],
                    elapsed_ms,
                    &outcome,
                )
                .map_err(SpellerBenchError::OutputUnwritable)?;
            }
            if let Some(pos) = outcome.words.iter().position(|w| w == &case.gold) {
                if pos == 0 {
                    h_gold_t1 += 1;
                }
                h_gold_tk += 1;
            }
            if let Some(pos) = outcome.words.iter().position(|w| w == &case.decoy) {
                if pos == 0 {
                    h_hijack_t1 += 1;
                }
                h_hijack_tk += 1;
            }
        }
        if let Some(decoy_typo) = case.decoy_typo.as_deref() {
            if recheck
                .get(1)
                .is_some_and(|(s, _)| *s == Status::Misspelled)
            {
                r_cases += 1;
                let started = Instant::now();
                let recall_out = suggest_grammar_word(
                    session,
                    decoy_typo,
                    config,
                    cost_table,
                    suggest_weights,
                    &[],
                    &[],
                    capture,
                )
                .map_err(SpellerBenchError::Internal)?;
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                r_latencies.push(elapsed_ms);
                if let Some(rec) = recorder.as_deref_mut() {
                    rec.record(
                        "added_word_stress",
                        "added_stem_typo_recall",
                        decoy_typo,
                        &case.decoy,
                        None,
                        &[],
                        &[],
                        elapsed_ms,
                        &recall_out,
                    )
                    .map_err(SpellerBenchError::OutputUnwritable)?;
                }
                if let Some(pos) = recall_out.words.iter().position(|w| w == &case.decoy) {
                    if pos == 0 {
                        r_t1 += 1;
                    }
                    r_tk += 1;
                }
            }
        }
    }

    if h_cases == 0 {
        let reason = if saw_lexicon_error && !saw_accepted_attempt {
            "lexicon_rejected"
        } else if saw_accepted_attempt {
            "no_eligible_word_pairs"
        } else {
            "no_free_stem_class_signature"
        };
        return Ok((
            HijackBucketReport::skipped(reason),
            RecallBucketReport::skipped(reason),
        ));
    }
    let hijack = HijackBucketReport {
        cases: h_cases,
        gold_top1: h_gold_t1,
        gold_top_k: h_gold_tk,
        hijack_top1: h_hijack_t1,
        hijack_top_k: h_hijack_tk,
        median_ms: percentile_ms(&mut h_latencies, 0.50),
        skipped_reason: None,
    };
    let recall = if r_cases == 0 {
        RecallBucketReport::skipped("no_eligible_typo_pairs")
    } else {
        RecallBucketReport {
            cases: r_cases,
            top1: r_t1,
            top_k: r_tk,
            median_ms: percentile_ms(&mut r_latencies, 0.50),
            skipped_reason: None,
        }
    };
    Ok((hijack, recall))
}

/// Runs the added-word and typo-hijack stress suite on isolated sessions without mutating `base_session` or legacy RNG state.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_added_word_stress(
    base_session: &Session,
    grammar_sha: &str,
    accepted_words: &[String],
    alphabet: &[char],
    config: &SpellerBenchConfig,
    cost_table: Option<&CostTableWire>,
    suggest_weights: Option<&pg_service::suggest_weights::SuggestWeights>,
    mut recorder: Option<&mut FeatureRecorder>,
) -> Result<AddedWordStressReport, SpellerBenchError> {
    if accepted_words.is_empty() {
        return Ok(AddedWordStressReport {
            vouched_hijack: HijackBucketReport::skipped("no_accepted_words"),
            vouched_typo_recall: RecallBucketReport::skipped("no_accepted_words"),
            added_stem_hijack: HijackBucketReport::skipped("no_accepted_words"),
            added_stem_typo_recall: RecallBucketReport::skipped("no_accepted_words"),
        });
    }
    let cases = build_stress_cases(
        base_session,
        accepted_words,
        alphabet,
        config.sample_size,
        config.seed,
    )
    .map_err(SpellerBenchError::Internal)?;

    if cases.is_empty() {
        return Ok(AddedWordStressReport {
            vouched_hijack: HijackBucketReport::skipped("no_eligible_word_pairs"),
            vouched_typo_recall: RecallBucketReport::skipped("no_eligible_word_pairs"),
            added_stem_hijack: HijackBucketReport::skipped("no_eligible_word_pairs"),
            added_stem_typo_recall: RecallBucketReport::skipped("no_eligible_word_pairs"),
        });
    }

    let vouched_session = super::open_grammar_session(&config.grammar_path, grammar_sha)
        .map_err(SpellerBenchError::Internal)?;
    vouched_session.build_screens();
    let (vouched_hijack, vouched_typo_recall) = evaluate_vouched_buckets(
        &vouched_session,
        &cases,
        config,
        cost_table,
        suggest_weights,
        recorder.as_deref_mut(),
    )?;
    drop(vouched_session);

    let lex_session = super::open_grammar_session(&config.grammar_path, grammar_sha)
        .map_err(SpellerBenchError::Internal)?;
    lex_session.build_screens();
    let (added_stem_hijack, added_stem_typo_recall) = evaluate_added_stem_buckets(
        &lex_session,
        &cases,
        config,
        cost_table,
        suggest_weights,
        recorder,
    )?;

    Ok(AddedWordStressReport {
        vouched_hijack,
        vouched_typo_recall,
        added_stem_hijack,
        added_stem_typo_recall,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::speller_bench::{CorpusMeta, SpellerBenchConfig};

    fn fixture_config() -> SpellerBenchConfig {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        SpellerBenchConfig {
            grammar_path: dir
                .join("tests/data/speller_measure_fixture.xml")
                .display()
                .to_string(),
            corpus_path: dir
                .join("tests/data/speller_measure_fixture_types.txt")
                .display()
                .to_string(),
            never_forms_path: None,
            dictionary_path: None,
            incumbent_licence: None,
            contextual_path: None,
            dump_cases_path: None,
            dump_features_path: None,
            suggest_weights_path: None,
            lm_units_per_nat: None,
            lm_affix_weight: None,
            lm_bayes_lift_alpha: None,
            lm_entropy_gate_strength: None,
            lm_temperature: None,
            added_word_stress: true,
            lang: "und".to_string(),
            seed: 42,
            max_candidates: 20_000,
            sample_size: 10,
            suggest_budget_ms: 0,
            max_edits: 2,
            top_k: 5,
            corpus: CorpusMeta {
                id: "fixture".to_string(),
                name: "fixture".to_string(),
                licence: "CC0-1.0".to_string(),
                url: None,
                relation: "consulted".to_string(),
            },
        }
    }

    #[test]
    fn decoy_and_typo_candidates_satisfy_equidistant_d1_relation() {
        let alphabet = vec!['a', 'k', 't'];
        let mut rng = Rng::new(42 ^ STRESS_SEED_MIX);
        let pairs = candidate_decoy_pairs("kat", &alphabet, &mut rng);
        assert!(!pairs.is_empty());
        for (decoy, typo, _) in &pairs {
            assert_ne!(decoy, "kat");
            assert_ne!(typo, "kat");
            assert_ne!(decoy, typo);
            assert_eq!(damerau_lev("kat", decoy), 1);
            assert_eq!(damerau_lev("kat", typo), 1);
            assert_eq!(damerau_lev(decoy, typo), 1);
        }

        // Works with a 2-letter alphabet via substitution-deletion fallback.
        let tiny = vec!['a', 'b'];
        let pairs_tiny = candidate_decoy_pairs("aba", &tiny, &mut rng);
        assert!(!pairs_tiny.is_empty());
        for (decoy, typo, _) in &pairs_tiny {
            assert_eq!(damerau_lev("aba", decoy), 1);
            assert_eq!(damerau_lev("aba", typo), 1);
            assert_eq!(damerau_lev(decoy, typo), 1);
        }

        // Excludes combining marks and case-equivalent replacements.
        let combining_and_case = vec!['\u{0301}', 'K', 'a', 't'];
        let pairs_filtered = candidate_decoy_pairs("kat", &combining_and_case, &mut rng);
        assert!(!pairs_filtered.is_empty());
        for (decoy, typo, _) in &pairs_filtered {
            assert!(!decoy.nfd().any(is_combining_mark));
            assert!(!typo.nfd().any(is_combining_mark));
            assert!(!eq_case_folded_nfc(decoy, "kat"));
            assert!(!eq_case_folded_nfc(typo, "kat"));
            assert!(!eq_case_folded_nfc(decoy, typo));
            assert_eq!(damerau_lev("kat", decoy), 1);
            assert_eq!(damerau_lev("kat", typo), 1);
            assert_eq!(damerau_lev(decoy, typo), 1);
        }
        let typos_filtered =
            candidate_decoy_typos("kat", "aat", "tat", 0, &combining_and_case, &mut rng);
        assert!(!typos_filtered.is_empty());
        for cand in &typos_filtered {
            assert!(!cand.nfd().any(is_combining_mark));
            assert!(!eq_case_folded_nfc(cand, "aat"));
            assert!(!eq_case_folded_nfc(cand, "kat"));
            assert!(!eq_case_folded_nfc(cand, "tat"));
        }
    }

    fn damerau_lev(a: &str, b: &str) -> usize {
        let ac: Vec<char> = a.chars().collect();
        let bc: Vec<char> = b.chars().collect();
        let mut dp = vec![vec![0usize; bc.len() + 1]; ac.len() + 1];
        for (i, row) in dp.iter_mut().enumerate() {
            row[0] = i;
        }
        for (j, cell) in dp[0].iter_mut().enumerate() {
            *cell = j;
        }
        for i in 1..=ac.len() {
            for j in 1..=bc.len() {
                let cost = usize::from(ac[i - 1] != bc[j - 1]);
                dp[i][j] = (dp[i - 1][j] + 1)
                    .min(dp[i][j - 1] + 1)
                    .min(dp[i - 1][j - 1] + cost);
            }
        }
        dp[ac.len()][bc.len()]
    }

    #[test]
    fn added_word_stress_populates_all_four_buckets_deterministically_and_without_word_leaks() {
        let cfg = fixture_config();
        let corpus_text = std::fs::read_to_string(&cfg.corpus_path).expect("read corpus");
        let corpus = crate::speller_bench::load_corpus(&corpus_text).expect("parse corpus");
        let alphabet = crate::speller_bench::corrupt::corpus_alphabet(&corpus);
        let accepted: Vec<String> = corpus.iter().map(|(w, _)| w.clone()).collect();
        let sha = crate::speller_bench::read_grammar_sha(&cfg.grammar_path).expect("sha");
        let session = crate::speller_bench::open_grammar_session(&cfg.grammar_path, &sha)
            .expect("open session");
        session.build_screens();

        let r1 =
            run_added_word_stress(&session, &sha, &accepted, &alphabet, &cfg, None, None, None)
                .expect("stress run 1");
        let r2 =
            run_added_word_stress(&session, &sha, &accepted, &alphabet, &cfg, None, None, None)
                .expect("stress run 2");

        assert_eq!(r1.vouched_hijack.cases, 6);
        assert_eq!(r1.vouched_typo_recall.cases, 6);
        assert_eq!(r1.added_stem_hijack.cases, 6);
        assert_eq!(r1.added_stem_typo_recall.cases, 6);
        assert!(r1.vouched_hijack.skipped_reason.is_none());
        assert!(r1.vouched_typo_recall.skipped_reason.is_none());
        assert!(r1.added_stem_hijack.skipped_reason.is_none());
        assert!(r1.added_stem_typo_recall.skipped_reason.is_none());

        let mut j1 = serde_json::to_value(&r1).expect("serialize 1");
        let mut j2 = serde_json::to_value(&r2).expect("serialize 2");
        strip_median_ms(&mut j1);
        strip_median_ms(&mut j2);
        assert_eq!(j1, j2);

        let raw = j1.to_string();
        for word in &accepted {
            assert!(
                !raw.contains(word),
                "addedWordStress leaked corpus word `{word}`: {raw}"
            );
        }
        assert!(
            !raw.contains(&cfg.grammar_path),
            "addedWordStress leaked grammar path: {raw}"
        );
    }

    fn strip_median_ms(value: &mut serde_json::Value) {
        if let Some(obj) = value.as_object_mut() {
            obj.remove("medianMs");
            for v in obj.values_mut() {
                strip_median_ms(v);
            }
        }
    }
}
