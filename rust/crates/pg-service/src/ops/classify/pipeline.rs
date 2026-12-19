//! Per-type 7-step classification pipeline for `classify`.

use std::borrow::Cow;
use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;
use web_time::Instant;

use super::similarity::{self, SimilarityBudget};
use super::{
    check_batch_stop, ClassifyBucket, ClassifyEvidence, ClassifyNormalized, ClassifyRequest,
    ClassifyResult, ClassifySource, ClassifyStopReason,
};
use crate::bounds::Bounds;
use crate::non_word_rules::match_non_word;
use crate::ops::check::{
    effective_case_eval_for_override, judge_dictionary_with_case_eval, judge_marked_with_case_eval,
    judge_with_marks_bounded, map_sent_to_raw, rejected, CaseEval, Judged, Verdicts,
    SCRIPT_CHECK_INCOMPLETE,
};
use crate::script::{scan_encoding_defects, Analysis};
use crate::session::{Session, SpellingSource};
use crate::text_policy::rewrite::{apply_equivalences, normalize_nfc_with_map, EquivalenceRewrite};
use crate::text_policy::UnicodeNormalizationPolicy;
use crate::verdict::Status;
use crate::{Source, UnsegmentableAt};

fn source_from_check(source: Source) -> ClassifySource {
    match source {
        Source::Wordlist => ClassifySource::Wordlist,
        Source::Fieldworks => ClassifySource::Fieldworks,
        Source::Policy => ClassifySource::Policy,
        Source::Grammar => ClassifySource::Grammar,
        Source::Dictionary => ClassifySource::Dictionary,
    }
}

fn call_bounds_for(
    bounds: &Bounds,
    deadline: Option<Instant>,
) -> Result<Cow<'_, Bounds>, ClassifyStopReason> {
    if bounds.is_cancelled() {
        return Err(ClassifyStopReason::Cancelled);
    }
    match deadline {
        Some(dl) => {
            let remaining = dl.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ClassifyStopReason::TimedOut);
            }
            Ok(Cow::Owned(bounds.within(remaining)))
        }
        None => Ok(Cow::Borrowed(bounds)),
    }
}

fn check_stop_after_judged(
    bounds: &Bounds,
    verdicts: &Verdicts<'_>,
    judged: &Judged,
    deadline: Option<Instant>,
) -> Result<(), ClassifyStopReason> {
    if bounds.is_cancelled() || verdicts.cancelled {
        return Err(ClassifyStopReason::Cancelled);
    }
    if deadline.is_some_and(|dl| Instant::now() >= dl)
        && judged.limits.iter().any(|l| l == "timed_out")
    {
        return Err(ClassifyStopReason::TimedOut);
    }
    Ok(())
}

fn build_result(
    bucket: ClassifyBucket,
    source: Option<ClassifySource>,
    rule_id: Option<&str>,
    language: Option<String>,
    normalized: Option<ClassifyNormalized>,
    evidence: ClassifyEvidence,
) -> ClassifyResult {
    ClassifyResult {
        bucket,
        source,
        rule_id: rule_id.map(str::to_string),
        language,
        normalized,
        evidence: (!evidence.is_empty()).then_some(evidence),
    }
}

fn accepted_or_ignored_result(
    judged: &Judged,
    primary_lang: Option<&str>,
    normalized: Option<ClassifyNormalized>,
) -> Option<ClassifyResult> {
    match judged.status {
        Status::Ignored => Some(build_result(
            ClassifyBucket::Ignored,
            Some(ClassifySource::Wordlist),
            Some("wordlist.ignored"),
            primary_lang.map(str::to_string),
            normalized,
            ClassifyEvidence::default(),
        )),
        Status::Accepted => {
            let (source, rule_id) = match judged.by {
                Some(Source::Wordlist) => (ClassifySource::Wordlist, Some("wordlist.accepted")),
                Some(Source::Fieldworks) => {
                    (ClassifySource::Fieldworks, Some("fieldworks.correct"))
                }
                Some(other) => (source_from_check(other), None),
                None => (ClassifySource::Grammar, None),
            };
            Some(build_result(
                ClassifyBucket::Accepted,
                Some(source),
                rule_id,
                primary_lang.map(str::to_string),
                normalized,
                ClassifyEvidence::default(),
            ))
        }
        _ => None,
    }
}

fn remap_evidence(
    evidence: &mut ClassifyEvidence,
    nfc_rw: Option<&EquivalenceRewrite>,
    eq_rw: Option<&EquivalenceRewrite>,
) {
    let has_nfc = nfc_rw.is_some_and(|r| !r.replacements.is_empty());
    let has_eq = eq_rw.is_some_and(|r| !r.replacements.is_empty());
    if !has_nfc && !has_eq {
        return;
    }
    if let Some(ua) = &mut evidence.unsegmentable_at {
        let (char_index, offset) = map_sent_to_raw(ua.char_index, ua.offset, nfc_rw, eq_rw);
        ua.char_index = char_index;
        ua.offset = offset;
    }
    if let Some(fix) = &mut evidence.fix {
        for c in &mut fix.changes {
            c.at = map_sent_to_raw(c.at, 0, nfc_rw, eq_rw).0;
        }
    }
    for l in &mut evidence.foreign_letters {
        l.at = map_sent_to_raw(l.at, 0, nfc_rw, eq_rw).0;
    }
    for l in &mut evidence.out_of_inventory_letters {
        l.at = map_sent_to_raw(l.at, 0, nfc_rw, eq_rw).0;
    }
}

fn unsegmentable_for(sent: &str, judged: &Judged) -> Option<UnsegmentableAt> {
    if judged.status != Status::Incomplete {
        return None;
    }
    judged
        .invalid_shape_position
        .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(sent, pos))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn classify_one(
    session: &Session,
    request: &ClassifyRequest,
    raw_word: &str,
    verdicts: &mut Verdicts<'_>,
    sim_budget: &mut SimilarityBudget,
    deadline: Option<Instant>,
) -> Result<ClassifyResult, ClassifyStopReason> {
    if let Some(reason) = check_batch_stop(verdicts.bounds, verdicts, deadline) {
        return Err(reason);
    }
    let primary_lang = session.check_language_of(0);
    let policy_snap = verdicts.bounds.text_policy();
    let policy_active = !policy_snap.is_default();
    let primary_case_eval =
        effective_case_eval_for_override(session, policy_snap, request.case_policy, primary_lang);

    // Step 1: wordLists/v2 (accepted / ignored) & spelling-marks/v1 (correct -> accepted).
    let raw_nfd: String = raw_word.nfd().collect();
    let mut hit = HashSet::new();
    if let Some(judged) = judge_marked_with_case_eval(
        verdicts.bounds.marks(),
        &verdicts.lists,
        primary_lang,
        &mut hit,
        &raw_nfd,
        primary_case_eval,
    ) {
        if let Some(res) = accepted_or_ignored_result(&judged, primary_lang, None) {
            return Ok(res);
        }
    }

    // Step 2: encoding_defects on raw_word BEFORE non_word_rules, nfc(), and apply_equivalences() (ADR 0024; no NFKC/NFC folding).
    let defects = scan_encoding_defects(raw_word);
    if !defects.is_empty() {
        return Ok(build_result(
            ClassifyBucket::EncodingDefect,
            None,
            Some("script.encoding-defect"),
            primary_lang.map(str::to_string),
            None,
            ClassifyEvidence {
                encoding_defects: defects,
                ..ClassifyEvidence::default()
            },
        ));
    }

    // Step 3: [non_word_rules] on effective textPolicy (after raw encoding-defect scan per ADR 0024).
    if policy_active && policy_snap.effective.non_word_rules.any_enabled() {
        if let Some(non_word) = match_non_word(raw_word, &policy_snap.effective.non_word_rules) {
            return Ok(build_result(
                ClassifyBucket::NonWord,
                Some(ClassifySource::Policy),
                Some(non_word.rule_id.as_str()),
                primary_lang.map(str::to_string),
                None,
                ClassifyEvidence {
                    matched: Some(non_word.evidence),
                    ..ClassifyEvidence::default()
                },
            ));
        }
    }

    // Step 4: reversible NFC normalization (with map) & [normalization].equivalences.
    let nfc_rewrite = if policy_active
        && policy_snap.effective.normalization.unicode == UnicodeNormalizationPolicy::Nfc
        && !unicode_normalization::is_nfc(raw_word)
    {
        Some(normalize_nfc_with_map(raw_word))
    } else {
        None
    };
    let unicode_normalized: &str = nfc_rewrite
        .as_ref()
        .map_or(raw_word, |rw| rw.rewritten.as_str());
    let eq_rewrite =
        if policy_active && !policy_snap.effective.normalization.equivalences.is_empty() {
            Some(apply_equivalences(
                unicode_normalized,
                &policy_snap.effective.normalization.equivalences,
            ))
        } else {
            None
        };
    let sent: &str = eq_rewrite
        .as_ref()
        .map_or(unicode_normalized, |rw| rw.rewritten.as_str());
    let mut applied_equivalences: Vec<String> = Vec::new();
    if let Some(rw) = &eq_rewrite {
        for rep in &rw.replacements {
            if !applied_equivalences.contains(&rep.rule_id) {
                applied_equivalences.push(rep.rule_id.clone());
            }
        }
    }
    let normalized =
        (sent != raw_word || !applied_equivalences.is_empty()).then(|| ClassifyNormalized {
            text: sent.to_string(),
            applied_equivalences,
        });

    // Step 5: primary grammar check & script_and_inventory.
    let word_nfd: String = sent.nfd().collect();
    let call_bounds = call_bounds_for(verdicts.bounds, deadline)?;
    let judged = judge_with_marks_bounded(
        verdicts,
        0,
        primary_lang,
        None,
        &word_nfd,
        primary_case_eval,
        &call_bounds,
    );
    check_stop_after_judged(verdicts.bounds, verdicts, &judged, deadline)?;
    if let Some(res) = accepted_or_ignored_result(&judged, primary_lang, normalized.clone()) {
        return Ok(res);
    }

    let judged_source = judged.by.unwrap_or(Source::Grammar);
    let classify_source = Some(source_from_check(judged_source));

    if !rejected(judged.status, &judged.limits) {
        let mut evidence = ClassifyEvidence {
            unsegmentable_at: unsegmentable_for(sent, &judged),
            limits: judged.limits,
            ..ClassifyEvidence::default()
        };
        remap_evidence(&mut evidence, nfc_rewrite.as_ref(), eq_rewrite.as_ref());
        return Ok(build_result(
            ClassifyBucket::Incomplete,
            classify_source,
            None,
            primary_lang.map(str::to_string),
            normalized,
            evidence,
        ));
    }

    let has_inventory = !session.script_inventory_of(0).is_empty();
    let mut script_incomplete = false;
    let mut swapped_mapped: Option<String> = None;
    if has_inventory && judged_source == Source::Grammar {
        let analysis = session.script_inventory_of(0).analyse(sent);
        if let Some(res) = classify_script(
            &analysis,
            sent,
            &judged,
            primary_lang,
            primary_case_eval,
            verdicts,
            normalized.clone(),
            nfc_rewrite.as_ref(),
            eq_rewrite.as_ref(),
            deadline,
            &mut script_incomplete,
            &mut swapped_mapped,
        )? {
            return Ok(res);
        }
    }

    if judged.status == Status::Incomplete {
        let unsegmentable_at = unsegmentable_for(sent, &judged);
        let mut limits = judged.limits;
        if script_incomplete && !limits.iter().any(|l| l == SCRIPT_CHECK_INCOMPLETE) {
            limits.push(SCRIPT_CHECK_INCOMPLETE.to_string());
        }
        let mut evidence = ClassifyEvidence {
            unsegmentable_at,
            limits,
            ..ClassifyEvidence::default()
        };
        remap_evidence(&mut evidence, nfc_rewrite.as_ref(), eq_rewrite.as_ref());
        return Ok(build_result(
            ClassifyBucket::Incomplete,
            classify_source,
            None,
            primary_lang.map(str::to_string),
            normalized,
            evidence,
        ));
    }

    // Step 6: contact_languages (ONLY when primary grammar verdict is `misspelled`).
    let contact_order: &[String] = match &request.languages {
        Some(langs) => langs.as_slice(),
        None => policy_snap.effective.contact_languages.ordered.as_slice(),
    };
    if let Some(other) = check_contact_languages(
        session,
        contact_order,
        request.case_policy,
        policy_snap,
        &word_nfd,
        verdicts,
        normalized.clone(),
        deadline,
    )? {
        return Ok(other);
    }

    // Step 7: bounded similarity (ONLY on remaining `misspelled` tokens when enabled).
    if sim_budget.enabled {
        let search_word = swapped_mapped.as_deref().unwrap_or(&word_nfd);
        if search_word.nfc().count() > crate::ops::suggest::MAX_WORD_CHARS {
            return Ok(build_result(
                ClassifyBucket::Unknown,
                classify_source,
                None,
                primary_lang.map(str::to_string),
                normalized,
                ClassifyEvidence {
                    similarity_skipped: Some("word_too_long".to_string()),
                    ..ClassifyEvidence::default()
                },
            ));
        }
        if !sim_budget.can_take() {
            return Ok(build_result(
                ClassifyBucket::Unknown,
                classify_source,
                None,
                primary_lang.map(str::to_string),
                normalized,
                ClassifyEvidence {
                    similarity_skipped: Some("max_similarity_words".to_string()),
                    ..ClassifyEvidence::default()
                },
            ));
        }
        sim_budget.take();
        let near_misses = similarity::find_near_misses(
            session,
            verdicts,
            primary_lang,
            &word_nfd,
            search_word,
            sim_budget.max_candidates,
            sim_budget.max_results,
            deadline,
        )?;
        if !near_misses.is_empty() {
            return Ok(build_result(
                ClassifyBucket::LikelyTypo,
                Some(ClassifySource::Similarity),
                Some("similarity.near-miss"),
                primary_lang.map(str::to_string),
                normalized,
                ClassifyEvidence {
                    near_misses,
                    ..ClassifyEvidence::default()
                },
            ));
        }
    }

    Ok(build_result(
        ClassifyBucket::Unknown,
        classify_source,
        None,
        primary_lang.map(str::to_string),
        normalized,
        ClassifyEvidence::default(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn classify_script(
    analysis: &Analysis,
    sent: &str,
    judged: &Judged,
    primary_lang: Option<&str>,
    primary_case_eval: CaseEval<'_>,
    verdicts: &mut Verdicts<'_>,
    normalized: Option<ClassifyNormalized>,
    nfc_rw: Option<&EquivalenceRewrite>,
    eq_rw: Option<&EquivalenceRewrite>,
    deadline: Option<Instant>,
    script_incomplete: &mut bool,
    swapped_mapped: &mut Option<String>,
) -> Result<Option<ClassifyResult>, ClassifyStopReason> {
    if analysis.has_candidate_fix() {
        let mapped_nfd: String = analysis.mapped.nfd().collect();
        let call_bounds = call_bounds_for(verdicts.bounds, deadline)?;
        let swap_judged = judge_with_marks_bounded(
            verdicts,
            0,
            primary_lang,
            None,
            &mapped_nfd,
            primary_case_eval,
            &call_bounds,
        );
        check_stop_after_judged(verdicts.bounds, verdicts, &swap_judged, deadline)?;
        if swap_judged.status == Status::Accepted {
            let source = swap_judged
                .by
                .map_or(ClassifySource::Grammar, source_from_check);
            let mut evidence = ClassifyEvidence {
                fix: Some(analysis.clone().into_fix()),
                ..ClassifyEvidence::default()
            };
            remap_evidence(&mut evidence, nfc_rw, eq_rw);
            return Ok(Some(build_result(
                ClassifyBucket::WrongScript,
                Some(source),
                Some("script.wrong-script"),
                primary_lang.map(str::to_string),
                normalized,
                evidence,
            )));
        }
        if swap_judged.status == Status::Incomplete
            && swap_judged.limits.iter().any(|l| l != "invalid_shape")
        {
            *script_incomplete = true;
        }
        *swapped_mapped = Some(mapped_nfd);
    }

    if analysis.wholly_other_script() {
        let mut evidence = ClassifyEvidence {
            foreign_letters: analysis.unmapped.clone(),
            ..ClassifyEvidence::default()
        };
        remap_evidence(&mut evidence, nfc_rw, eq_rw);
        return Ok(Some(build_result(
            ClassifyBucket::OtherScript,
            Some(ClassifySource::Grammar),
            Some("script.other-script"),
            primary_lang.map(str::to_string),
            normalized,
            evidence,
        )));
    }

    if analysis.is_mixed_script() {
        let mut evidence = ClassifyEvidence {
            foreign_letters: analysis.unmapped.clone(),
            ..ClassifyEvidence::default()
        };
        remap_evidence(&mut evidence, nfc_rw, eq_rw);
        return Ok(Some(build_result(
            ClassifyBucket::MixedScript,
            Some(ClassifySource::Grammar),
            Some("script.mixed-script"),
            primary_lang.map(str::to_string),
            normalized,
            evidence,
        )));
    }

    if !analysis.out_of_inventory.is_empty() {
        let mut evidence = ClassifyEvidence {
            out_of_inventory_letters: analysis.out_of_inventory.clone(),
            unsegmentable_at: unsegmentable_for(sent, judged),
            ..ClassifyEvidence::default()
        };
        remap_evidence(&mut evidence, nfc_rw, eq_rw);
        return Ok(Some(build_result(
            ClassifyBucket::OutOfInventory,
            Some(ClassifySource::Grammar),
            Some("script.out-of-inventory"),
            primary_lang.map(str::to_string),
            normalized,
            evidence,
        )));
    }

    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn check_contact_languages(
    session: &Session,
    contact_order: &[String],
    request_case_policy: Option<super::CasePolicy>,
    policy_snap: &crate::text_policy::TextPolicySnapshot,
    word_nfd: &str,
    verdicts: &mut Verdicts<'_>,
    normalized: Option<ClassifyNormalized>,
    deadline: Option<Instant>,
) -> Result<Option<ClassifyResult>, ClassifyStopReason> {
    for tag in contact_order {
        if let Some(reason) = check_batch_stop(verdicts.bounds, verdicts, deadline) {
            return Err(reason);
        }
        let Some((own, spelling_source)) = session.spelling_source(tag) else {
            continue;
        };
        let case_eval =
            effective_case_eval_for_override(session, policy_snap, request_case_policy, Some(own));
        match spelling_source {
            // Primary grammar (slot 0) was already checked in Step 5.
            SpellingSource::Grammar(0) => continue,
            SpellingSource::Grammar(slot_idx) => {
                let call_bounds = call_bounds_for(verdicts.bounds, deadline)?;
                let judged = judge_with_marks_bounded(
                    verdicts,
                    slot_idx,
                    Some(own),
                    None,
                    word_nfd,
                    case_eval,
                    &call_bounds,
                );
                check_stop_after_judged(verdicts.bounds, verdicts, &judged, deadline)?;
                if judged.status == Status::Accepted {
                    let source = judged.by.map_or(ClassifySource::Grammar, source_from_check);
                    return Ok(Some(build_result(
                        ClassifyBucket::OtherLanguage,
                        Some(source),
                        None,
                        Some(own.to_string()),
                        normalized,
                        ClassifyEvidence::default(),
                    )));
                }
            }
            SpellingSource::Dictionary(pack) => {
                let mut hit = HashSet::new();
                let decided = judge_marked_with_case_eval(
                    verdicts.bounds.marks(),
                    &verdicts.lists,
                    Some(own),
                    &mut hit,
                    word_nfd,
                    case_eval,
                );
                let (source, judged) = match decided {
                    Some(judged) => (
                        judged
                            .by
                            .map_or(ClassifySource::Fieldworks, source_from_check),
                        judged,
                    ),
                    None => (
                        ClassifySource::Dictionary,
                        judge_dictionary_with_case_eval(pack, word_nfd, case_eval),
                    ),
                };
                if judged.status == Status::Accepted {
                    return Ok(Some(build_result(
                        ClassifyBucket::OtherLanguage,
                        Some(source),
                        None,
                        Some(own.to_string()),
                        normalized,
                        ClassifyEvidence::default(),
                    )));
                }
            }
        }
    }
    Ok(None)
}
