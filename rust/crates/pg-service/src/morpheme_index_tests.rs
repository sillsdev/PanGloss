//! Unit and integration tests for `MorphemeIndex` embedded in `VerdictCache`.

use std::collections::HashSet;
use std::sync::Arc;

use pg_featstruct::FeatureStruct;
use pg_grammar::model::{MorphemeId, MprSet, StratumId};
use pg_lexicon::{
    EntryAuthority, EntryId, LexicalDate, LexiconDocument, Revision, SignatureId, SuppliedEntry,
    ValidationState,
};
use pg_parse::{
    AnalysisProvenance, EngineConfig, MorphOccurrence, RootAuthority, SuppliedRoot, WordAnalysis,
};
use serde_json::json;

use super::*;
use crate::morpheme_index::{extract_keys, verdict_uses_any_key, MorphemeKey};
use crate::verdict::Status;
use crate::{CallCtx, CancelToken, Session};

const STAGE_XML: &str = include_str!("../tests/data/screen-template-stage-grammar.xml");
const COMPOUND_XML: &str = include_str!(
    "../../pg-conformance-fixtures/tests/data/edge-cases/compound-first-member-after-optional-starts/grammar.xml"
);

fn rev(n: u64) -> Revision {
    serde_json::from_str(&format!("\"rev_{n}\"")).expect("revision")
}

fn supplied_root(entry_id: &str, authority: RootAuthority) -> SuppliedRoot {
    SuppliedRoot {
        entry_id: entry_id.to_string(),
        realization_id: "r0".to_string(),
        lexical_spelling: "ta".to_string(),
        gloss: "g".to_string(),
        syn_fs: FeatureStruct::EMPTY,
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority,
    }
}

fn grammar_analysis(morpheme_ids: Vec<u32>) -> WordAnalysis {
    let morph_occurrences = morpheme_ids
        .iter()
        .enumerate()
        .map(|(i, &id)| MorphOccurrence {
            allomorph_id: id,
            morpheme_id: id,
            order: i as u32,
            application: None,
            subsumed: None,
        })
        .collect();
    WordAnalysis {
        morpheme_ids,
        morph_occurrences,
        root_morpheme_index: 0,
        pos_id: Some(0),
        syn_fs: FeatureStruct::EMPTY,
        mpr: MprSet::EMPTY,
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: Vec::new(),
        compound_plan: None,
    }
}

fn accepted_verdict(structured: Vec<WordAnalysis>, revision: Revision) -> Arc<WordVerdict> {
    let mut verdict = not_word(3, 11, revision);
    verdict.status = Status::Accepted;
    verdict.structured = structured;
    Arc::new(verdict)
}

fn invalid_shape_verdict(revision: Revision) -> Arc<WordVerdict> {
    let mut verdict = not_word(0, 0, revision);
    verdict.status = Status::Incomplete;
    verdict.invalid_shape = true;
    verdict.invalid_shape_position = Some(0);
    Arc::new(verdict)
}

fn assert_consistent_with_cache(cache: &VerdictCache) {
    let index = cache.morpheme_index();
    assert_eq!(cache.bytes(), cache.cache_bytes() + index.bytes());
    assert!(cache.bytes() <= cache.limits().max_bytes);
    assert!(cache.len() <= cache.limits().max_entries);
    assert_eq!(index.bytes(), index.slot_bytes_sum());
    assert_eq!(index.bytes(), index.recompute_bytes());

    let mut expected_postings: usize = 0;
    for (slot, word, verdict) in cache.iter_full() {
        let rev = cache.revision_of(slot).expect("cached slot revision");
        let keys = extract_keys(verdict);
        if verdict.stopped() || verdict.guessed {
            assert!(keys.is_empty());
        }
        for key in &keys {
            let set = cache
                .words_using_for(slot, rev, key)
                .unwrap_or_else(|| panic!("missing posting bucket for slot={slot} key={key:?}"));
            assert!(
                set.contains(word),
                "word {word:?} missing from slot={slot} key={key:?}"
            );
            expected_postings += 1;
        }
        if !keys.is_empty() {
            assert_eq!(index.slot_revision(slot), Some(rev));
            let short = &keys[..1];
            assert!(matches!(
                cache.match_word_for(slot, rev, word, short),
                CachedMorphMatch::Hit(hit) if Arc::ptr_eq(hit, verdict)
            ));
            let mut large: Vec<MorphemeKey> = (900..920).map(MorphemeKey::Grammar).collect();
            large.push(keys[0].clone());
            assert!(matches!(
                cache.match_word_for(slot, rev, word, &large),
                CachedMorphMatch::Hit(hit) if Arc::ptr_eq(hit, verdict)
            ));
            assert!(verdict_uses_any_key(verdict, &large));
        }
    }

    let mut actual_postings: usize = 0;
    for (slot, rev, key, words) in index.live_postings() {
        assert!(!words.is_empty(), "empty bucket leaked for slot={slot}");
        assert_eq!(cache.revision_of(slot), Some(rev));
        for word in words {
            let verdict = cache
                .peek_for(slot, rev, word)
                .unwrap_or_else(|| panic!("dangling posting word={word:?} in slot={slot}"));
            assert!(!verdict.stopped(), "stopped word indexed: {word:?}");
            assert!(!verdict.guessed, "guessed word indexed: {word:?}");
            let keys = extract_keys(&verdict);
            assert!(
                keys.contains(key),
                "posting {key:?} not in extract_keys for {word:?}"
            );
            actual_postings += 1;
        }
    }
    assert_eq!(actual_postings, expected_postings);
}

#[test]
fn stopped_and_guessed_verdicts_are_never_indexed_but_peek_returns_them() {
    let r = rev(0);
    let mut cache = VerdictCache::default();
    let base = accepted_verdict(vec![grammar_analysis(vec![1, 2])], r.clone());

    type VerdictMutator = fn(&mut WordVerdict);
    let cases: [(&str, VerdictMutator); 6] = [
        ("cap", |v| {
            v.status = Status::Incomplete;
            v.capped = true;
        }),
        ("capture_cap", |v| {
            v.status = Status::Incomplete;
            v.capped = true;
            v.capture_capped = true;
        }),
        ("mem_cap", |v| {
            v.status = Status::Incomplete;
            v.capped = true;
            v.word_mem_capped = true;
        }),
        ("timeout", |v| {
            v.status = Status::Incomplete;
            v.timed_out = true;
        }),
        ("cancelled", |v| {
            v.status = Status::Incomplete;
            v.cancelled = true;
        }),
        ("guessed", |v| {
            v.guessed = true;
            v.structured[0].guessed = true;
        }),
    ];

    for (word, mutate) in cases {
        let mut v = (*base).clone();
        mutate(&mut v);
        let v = Arc::new(v);
        cache.insert_for(0, word, Arc::clone(&v));
        assert!(cache.peek_for(0, &r, word).is_some(), "{word} must peek");
        assert!(
            cache
                .words_using_for(0, &r, &MorphemeKey::Grammar(1))
                .is_none(),
            "{word} must not be indexed"
        );
        if word == "guessed" {
            assert!(matches!(
                cache.match_word_for(0, &r, word, &[MorphemeKey::Grammar(1)]),
                CachedMorphMatch::Absent
            ));
        } else {
            assert!(matches!(
                cache.match_word_for(0, &r, word, &[MorphemeKey::Grammar(1)]),
                CachedMorphMatch::Stopped(stopped) if Arc::ptr_eq(stopped, &v)
            ));
        }
    }

    assert_eq!(cache.morpheme_index().bytes(), 0);
    assert_consistent_with_cache(&cache);

    cache.insert_for(0, "inv", invalid_shape_verdict(r.clone()));
    assert!(matches!(
        cache.match_word_for(0, &r, "inv", &[MorphemeKey::Grammar(1)]),
        CachedMorphMatch::FinishedMiss
    ));
    cache.insert_for(0, "miss", Arc::new(not_word(1, 2, r.clone())));
    assert!(matches!(
        cache.match_word_for(0, &r, "miss", &[MorphemeKey::Grammar(1)]),
        CachedMorphMatch::FinishedMiss
    ));
    assert_eq!(cache.morpheme_index().bytes(), 0);
    assert_consistent_with_cache(&cache);
}

#[test]
fn revision_mismatch_clears_old_postings_even_when_incoming_verdict_is_oversized() {
    let r0 = rev(0);
    let r1 = rev(1);
    let mut cache = VerdictCache::with_limits(CacheLimits::new(100, 4096));
    cache.insert_for(
        0,
        "old_word",
        accepted_verdict(vec![grammar_analysis(vec![5, 6])], r0.clone()),
    );
    cache.insert_for(
        1,
        "other_slot",
        accepted_verdict(vec![grammar_analysis(vec![5])], r0.clone()),
    );
    assert!(cache
        .words_using_for(0, &r0, &MorphemeKey::Grammar(5))
        .is_some());
    assert_consistent_with_cache(&cache);

    let mut huge = (*accepted_verdict(vec![grammar_analysis(vec![7])], r1.clone())).clone();
    huge.analyses = vec![("m".repeat(5000), String::new())];
    cache.insert_for(0, "huge", Arc::new(huge));

    assert!(cache
        .words_using_for(0, &r0, &MorphemeKey::Grammar(5))
        .is_none());
    assert!(cache
        .words_using_for(0, &r1, &MorphemeKey::Grammar(7))
        .is_none());
    assert!(cache.peek_for(0, &r1, "huge").is_none());
    assert!(cache
        .words_using_for(1, &r0, &MorphemeKey::Grammar(5))
        .is_some_and(|set| set.contains("other_slot")));
    assert_eq!(cache.revision_of(0), Some(&r1));
    assert_consistent_with_cache(&cache);
}

#[test]
fn combined_byte_cap_refuses_index_pushing_entry_over_limit_without_evicting() {
    let r = rev(0);
    let kept = Arc::new(not_word(1, 2, r.clone()));
    let kept_bytes = ENTRY_OVERHEAD + "kept".len();
    let candidate = accepted_verdict(vec![grammar_analysis(vec![10, 11, 12])], r.clone());
    let candidate_verdict_bytes = ENTRY_OVERHEAD + "cand".len() + verdict_bytes(&candidate);

    let limit = candidate_verdict_bytes + 50;
    let mut cache = VerdictCache::with_limits(CacheLimits::new(100, limit));
    assert!(kept_bytes <= limit);
    cache.insert_for(0, "kept", kept);
    cache.insert_for(0, "cand", candidate);

    assert_eq!(cache.len(), 1);
    assert!(cache.peek_for(0, &r, "kept").is_some());
    assert!(cache.peek_for(0, &r, "cand").is_none());
    assert_eq!(cache.morpheme_index().bytes(), 0);
    assert_consistent_with_cache(&cache);
}

#[test]
fn supplied_override_and_compound_non_head_keys_are_indexed_and_removed() {
    let r = rev(0);
    let mut cache = VerdictCache::default();

    let mut supplied = grammar_analysis(vec![MorphemeId::GUESSED.0, 2]);
    supplied.provenance = AnalysisProvenance::Supplied {
        entry_id: "pgl_sup".to_string(),
    };
    supplied.supplied_root = Some(supplied_root("pgl_sup", RootAuthority::Supplied));
    supplied.morpheme_roots = vec![
        Some(supplied_root("pgl_sup", RootAuthority::Supplied)),
        None,
    ];

    let mut overridden = grammar_analysis(vec![MorphemeId::GUESSED.0, 3]);
    overridden.provenance = AnalysisProvenance::SuppliedOverride {
        entry_id: "pgl_ovr".to_string(),
        overridden_grammar_entry_id: "off_1".to_string(),
    };
    overridden.supplied_root = Some(supplied_root(
        "pgl_ovr",
        RootAuthority::SuppliedOverride {
            official_entry_id: "off_1".to_string(),
        },
    ));

    let mut compound = grammar_analysis(vec![MorphemeId::GUESSED.0, 4]);
    compound.provenance = AnalysisProvenance::Grammar;
    compound.morpheme_roots = vec![
        Some(supplied_root("pgl_nonhead", RootAuthority::Supplied)),
        None,
    ];

    cache.insert_for(0, "w_sup", accepted_verdict(vec![supplied], r.clone()));
    cache.insert_for(0, "w_ovr", accepted_verdict(vec![overridden], r.clone()));
    cache.insert_for(0, "w_cmp", accepted_verdict(vec![compound], r.clone()));
    assert_consistent_with_cache(&cache);

    let k_guessed = MorphemeKey::Grammar(MorphemeId::GUESSED.0);
    assert!(cache.words_using_for(0, &r, &k_guessed).is_none());
    let k_sup = MorphemeKey::Supplied(Arc::from("pgl_sup"));
    let k_ovr = MorphemeKey::Supplied(Arc::from("pgl_ovr"));
    let k_nh = MorphemeKey::Supplied(Arc::from("pgl_nonhead"));

    assert!(cache
        .words_using_for(0, &r, &k_sup)
        .is_some_and(|s| s.contains("w_sup") && s.len() == 1));
    assert!(cache
        .words_using_for(0, &r, &k_ovr)
        .is_some_and(|s| s.contains("w_ovr") && s.len() == 1));
    assert!(cache
        .words_using_for(0, &r, &k_nh)
        .is_some_and(|s| s.contains("w_cmp") && s.len() == 1));

    let r1 = rev(1);
    assert!(cache.advance_revision(0, &r, &r1, |word, _| word != "w_cmp", |_| true));
    assert!(cache.words_using_for(0, &r1, &k_nh).is_none());
    assert!(cache
        .words_using_for(0, &r1, &k_sup)
        .is_some_and(|s| s.contains("w_sup")));
    assert_consistent_with_cache(&cache);

    cache.clear_slot(0);
    assert_eq!(cache.morpheme_index().bytes(), 0);
    assert_consistent_with_cache(&cache);
}

#[test]
fn peek_and_match_do_not_disturb_second_chance_eviction_order() {
    let r = rev(0);
    let mut cache = VerdictCache::with_limits(CacheLimits::new(2, 64 * 1024));
    cache.insert_for(
        0,
        "first",
        accepted_verdict(vec![grammar_analysis(vec![1])], r.clone()),
    );
    cache.insert_for(
        0,
        "second",
        accepted_verdict(vec![grammar_analysis(vec![2])], r.clone()),
    );
    let stats_before = cache.stats();

    assert!(cache.peek_for(0, &r, "first").is_some());
    assert!(matches!(
        cache.match_word_for(0, &r, "first", &[MorphemeKey::Grammar(1)]),
        CachedMorphMatch::Hit(_)
    ));
    assert_eq!(cache.stats(), stats_before);

    cache.insert_for(
        0,
        "third",
        accepted_verdict(vec![grammar_analysis(vec![3])], r.clone()),
    );
    assert!(cache.peek_for(0, &r, "first").is_none());
    assert!(cache.peek_for(0, &r, "second").is_some());
    assert!(cache.peek_for(0, &r, "third").is_some());
    assert_consistent_with_cache(&cache);
}

#[test]
fn morph_occurrences_extra_id_is_indexed_and_word_arcs_are_shared() {
    let r = rev(0);
    let mut analysis = grammar_analysis(vec![1]);
    analysis.morph_occurrences.push(MorphOccurrence {
        allomorph_id: 99,
        morpheme_id: 42,
        order: 1,
        application: Some(0),
        subsumed: Some(true),
    });
    analysis.morph_occurrences.push(MorphOccurrence {
        allomorph_id: MorphemeId::GUESSED.0,
        morpheme_id: MorphemeId::GUESSED.0,
        order: 2,
        application: None,
        subsumed: None,
    });

    let mut cache = VerdictCache::default();
    cache.insert_for(
        0,
        "shared_word",
        accepted_verdict(vec![analysis], r.clone()),
    );

    let set_1 = cache
        .words_using_for(0, &r, &MorphemeKey::Grammar(1))
        .expect("id 1 bucket");
    let set_42 = cache
        .words_using_for(0, &r, &MorphemeKey::Grammar(42))
        .expect("id 42 bucket");
    assert!(cache
        .words_using_for(0, &r, &MorphemeKey::Grammar(MorphemeId::GUESSED.0))
        .is_none());
    let arc_1 = set_1.get("shared_word").expect("shared_word in 1");
    let arc_42 = set_42.get("shared_word").expect("shared_word in 42");
    assert!(Arc::ptr_eq(arc_1, arc_42));
    assert_consistent_with_cache(&cache);
}

#[test]
fn randomized_operations_preserve_index_consistency_and_byte_bounds() {
    let mut cache = VerdictCache::with_limits(CacheLimits::new(12, 16 * 1024));
    let mut revs = [0u64, 0, 0];
    let mut rng = 0x51a7_c0de_1234_9876u64;
    let mut next_rand = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    for step in 0..800usize {
        let op = next_rand() % 100;
        let slot = (next_rand() % 3) as usize;
        let word = format!("w{}", next_rand() % 24);
        match op {
            0..=44 => {
                let bump = if next_rand() % 12 == 0 { 1 } else { 0 };
                let r = rev(revs[slot] + bump);
                let kind = next_rand() % 6;
                let verdict = match kind {
                    0 => Arc::new(not_word(1, step, r)),
                    1 => invalid_shape_verdict(r),
                    2 => {
                        let mut v = (*accepted_verdict(
                            vec![grammar_analysis(vec![(next_rand() % 6) as u32])],
                            r,
                        ))
                        .clone();
                        v.status = Status::Incomplete;
                        v.capped = true;
                        Arc::new(v)
                    }
                    3 => {
                        let mut a = grammar_analysis(vec![
                            (next_rand() % 5) as u32,
                            (next_rand() % 5) as u32,
                        ]);
                        let sid = format!("pgl_{}", next_rand() % 4);
                        a.provenance = AnalysisProvenance::Supplied {
                            entry_id: sid.clone(),
                        };
                        a.supplied_root = Some(supplied_root(&sid, RootAuthority::Supplied));
                        accepted_verdict(vec![a], r)
                    }
                    4 => {
                        let mut a = grammar_analysis(vec![(next_rand() % 5) as u32]);
                        let nh = format!("pgl_nh{}", next_rand() % 3);
                        a.morpheme_roots = vec![Some(supplied_root(&nh, RootAuthority::Supplied))];
                        accepted_verdict(vec![a], r)
                    }
                    _ => {
                        let ids: Vec<u32> = (0..(1 + next_rand() % 4))
                            .map(|_| (next_rand() % 8) as u32)
                            .collect();
                        accepted_verdict(vec![grammar_analysis(ids)], r)
                    }
                };
                if bump > 0 {
                    revs[slot] += 1;
                }
                cache.insert_for(slot, &word, verdict);
            }
            45..=59 => {
                let r = rev(revs[slot]);
                let _ = cache.get_for(slot, &r, &word);
            }
            60..=69 => {
                let r = rev(revs[slot]);
                let _ = cache.peek_for(slot, &r, &word);
                let keys = vec![
                    MorphemeKey::Grammar((next_rand() % 8) as u32),
                    MorphemeKey::Supplied(Arc::from("pgl_0")),
                ];
                let _ = cache.match_word_for(slot, &r, &word, &keys);
            }
            70..=79 => {
                let max_entries = (next_rand() % 18) as usize;
                let max_bytes = 512 + (next_rand() as usize % (16 * 1024));
                cache.set_limits(CacheLimits::new(max_entries, max_bytes));
            }
            80..=86 => {
                cache.clear_slot(slot);
            }
            87..=91 => {
                let newer = rev(revs[slot] + (next_rand() % 2));
                cache.clear_slot_if_older_than(slot, &newer);
            }
            _ => {
                let old_rev = rev(revs[slot]);
                let new_rev = rev(revs[slot] + 1);
                let modulus = 2 + (next_rand() % 3) as usize;
                let applied = cache.advance_revision(
                    slot,
                    &old_rev,
                    &new_rev,
                    |w, v| !v.stopped() && w.len() % modulus != 0,
                    |w| w.len() % modulus != 0,
                );
                if applied {
                    revs[slot] += 1;
                }
            }
        }
        assert_consistent_with_cache(&cache);
    }
}

fn send_lexicon(session: &Session, doc: &LexiconDocument) {
    let mut doc = doc.clone();
    if doc.gloss_language.is_none() {
        for entry in &mut doc.entries {
            entry.gloss.clear();
        }
    }
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let req = json!({
        "op": "lexicon",
        "id": "lex",
        "document": doc,
    });
    let resp = crate::handle_line(session, &req.to_string(), &ctx);
    let val = serde_json::to_value(&resp).unwrap();
    assert_eq!(val["type"], "result", "{val}");
}

fn make_entry(id: u128, stem: &str, gloss: &str, sig: &SignatureId) -> SuppliedEntry {
    let d = LexicalDate::parse("2026-01-01 00:00:00.000").unwrap();
    SuppliedEntry {
        id: EntryId::from_bytes(id.to_be_bytes()),
        stem: stem.to_string(),
        gloss: gloss.to_string(),
        signatures: vec![sig.clone()],
        date_created: d.clone(),
        date_modified: d,
        authority: EntryAuthority::Supplied,
        state: ValidationState::Active,
    }
}

fn empty_doc(session: &Session) -> LexiconDocument {
    let mut doc = session.lexicon().unwrap().export_document();
    doc.entries.clear();
    doc.signatures.clear();
    doc
}

fn add_sig_if_missing(doc: &mut LexiconDocument, session: &Session, sig: &SignatureId) {
    if !doc.signatures.iter().any(|s| &s.id == sig) {
        let info = session
            .lexicon()
            .unwrap()
            .catalog()
            .resolved(sig)
            .unwrap()
            .signature
            .clone();
        doc.signatures.push(info);
    }
}

fn check(session: &Session, word: &str) -> Arc<WordVerdict> {
    session.check_word(
        word,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    )
}

#[test]
fn lexicon_diff_pure_remove_and_add_remove_keep_index_consistent() {
    let session = Session::open_hc_xml(STAGE_XML, EngineConfig::cli().with_guess(Some(false)))
        .expect("open stage grammar");
    session.build_screens();
    let sig = session.lexicon().unwrap().catalog().signatures()[0]
        .id
        .clone();

    let id_sat = 10u128;
    let id_mas = 11u128;
    let mut doc1 = empty_doc(&session);
    add_sig_if_missing(&mut doc1, &session, &sig);
    doc1.entries.push(make_entry(id_sat, "sat", "g-sat", &sig));
    send_lexicon(&session, &doc1);

    let ta = check(&session, "ta");
    let sat = check(&session, "sat");
    assert_eq!(ta.status, Status::Accepted);
    assert_eq!(sat.status, Status::Accepted);
    let rev1 = session.lexicon().unwrap().snapshot().revision().clone();
    let k_sat = MorphemeKey::Supplied(Arc::from(
        EntryId::from_bytes(id_sat.to_be_bytes()).as_str(),
    ));
    let k_mas = MorphemeKey::Supplied(Arc::from(
        EntryId::from_bytes(id_mas.to_be_bytes()).as_str(),
    ));
    let k_ta = MorphemeKey::Grammar(ta.structured[0].morpheme_ids[0]);

    {
        let cache = session.overlay.verdicts.lock().unwrap();
        assert_consistent_with_cache(&cache);
        assert!(cache
            .words_using_for(0, &rev1, &k_sat)
            .is_some_and(|s| s.contains("sat")));
        assert!(cache
            .words_using_for(0, &rev1, &k_ta)
            .is_some_and(|s| s.contains("ta")));
        for (_, _, verdict) in cache.iter_full() {
            for analysis in &verdict.structured {
                let ids: HashSet<u32> = analysis.morpheme_ids.iter().copied().collect();
                for occ in &analysis.morph_occurrences {
                    assert!(
                        ids.contains(&occ.morpheme_id),
                        "morph_occurrences had id {} absent from morpheme_ids {:?}",
                        occ.morpheme_id,
                        analysis.morpheme_ids
                    );
                }
            }
        }
    }

    // Add+remove: drop `sat`, add `mas`.
    let mut doc2 = empty_doc(&session);
    add_sig_if_missing(&mut doc2, &session, &sig);
    doc2.entries.push(make_entry(id_mas, "mas", "g-mas", &sig));
    send_lexicon(&session, &doc2);
    let rev2 = session.lexicon().unwrap().snapshot().revision().clone();
    assert_ne!(rev1, rev2);
    {
        let cache = session.overlay.verdicts.lock().unwrap();
        assert_consistent_with_cache(&cache);
        assert!(cache.words_using_for(0, &rev2, &k_sat).is_none());
        assert!(cache
            .words_using_for(0, &rev2, &k_ta)
            .is_some_and(|s| s.contains("ta")));
    }

    assert_eq!(check(&session, "mas").status, Status::Accepted);
    {
        let cache = session.overlay.verdicts.lock().unwrap();
        assert_consistent_with_cache(&cache);
        assert!(cache
            .words_using_for(0, &rev2, &k_mas)
            .is_some_and(|s| s.contains("mas")));
    }

    // Pure removal: drop `mas`.
    let doc3 = empty_doc(&session);
    send_lexicon(&session, &doc3);
    let rev3 = session.lexicon().unwrap().snapshot().revision().clone();
    {
        let cache = session.overlay.verdicts.lock().unwrap();
        assert_consistent_with_cache(&cache);
        assert!(cache.words_using_for(0, &rev3, &k_mas).is_none());
        assert!(cache
            .words_using_for(0, &rev3, &k_ta)
            .is_some_and(|s| s.contains("ta")));
    }
}

#[test]
fn real_compound_non_head_is_indexed_and_dropped_on_lexicon_remove() {
    let session = Session::open_hc_xml(COMPOUND_XML, EngineConfig::cli().with_guess(Some(false)))
        .expect("open compound grammar");
    let lex = session.lexicon().unwrap();
    let mpr_sig = lex
        .catalog()
        .signatures()
        .iter()
        .find(|s| format!("{s:?}").contains("mprOk") || format!("{s:?}").contains("ok"))
        .unwrap()
        .id
        .clone();
    let id_ba = 20u128;
    let mut doc1 = empty_doc(&session);
    add_sig_if_missing(&mut doc1, &session, &mpr_sig);
    doc1.entries
        .push(make_entry(id_ba, "ba", "nonhead", &mpr_sig));
    send_lexicon(&session, &doc1);

    let bakan = check(&session, "bakan");
    assert_eq!(bakan.status, Status::Accepted);
    let rev1 = session.lexicon().unwrap().snapshot().revision().clone();
    let k_ba = MorphemeKey::Supplied(Arc::from(EntryId::from_bytes(id_ba.to_be_bytes()).as_str()));
    {
        let cache = session.overlay.verdicts.lock().unwrap();
        assert_consistent_with_cache(&cache);
        assert!(cache
            .words_using_for(0, &rev1, &k_ba)
            .is_some_and(|s| s.contains("bakan")));
    }

    let doc2 = empty_doc(&session);
    send_lexicon(&session, &doc2);
    let rev2 = session.lexicon().unwrap().snapshot().revision().clone();
    {
        let cache = session.overlay.verdicts.lock().unwrap();
        assert_consistent_with_cache(&cache);
        assert!(cache.words_using_for(0, &rev2, &k_ba).is_none());
    }
}

#[test]
fn invalid_shape_verdict_extracts_no_keys_even_with_synthetic_structured() {
    use crate::morpheme_index::{verdict_uses_any_in_set, MorphemeKeySet};

    let r = rev(0);
    let mut verdict = (*accepted_verdict(vec![grammar_analysis(vec![1, 2])], r.clone())).clone();
    verdict.invalid_shape = true;
    assert!(extract_keys(&verdict).is_empty());
    let targets = MorphemeKeySet::from_keys([MorphemeKey::Grammar(1)]);
    assert!(!verdict_uses_any_in_set(&verdict, &targets));
    assert!(!verdict_uses_any_key(&verdict, &[MorphemeKey::Grammar(1)]));

    let mut cache = VerdictCache::with_limits(CacheLimits::new(32, 64 * 1024));
    cache.insert_for(0, "bad", Arc::new(verdict));
    assert_consistent_with_cache(&cache);
    assert!(cache
        .words_using_for(0, &r, &MorphemeKey::Grammar(1))
        .is_none());
    assert!(matches!(
        cache.match_word_with_set(0, &r, "bad", &targets),
        CachedMorphMatch::FinishedMiss
    ));
}
