use super::*;
use pg_parse::EngineConfig;

fn session() -> Session {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    )
    .load_grammar_xml();
    Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap()
}

fn fresh_stats(session: &Session, text: &str) -> MorphemeStats {
    count_texts(session, [text.as_bytes()], 1).unwrap()
}

fn stats_bytes(stats: &MorphemeStats) -> Vec<u8> {
    serde_json::to_vec(stats).unwrap()
}

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

#[test]
fn default_limits_match_target_policy() {
    let limits = DocumentStatsLimits::default();
    assert_eq!(limits.max_docs, 8);
    if cfg!(target_arch = "wasm32") {
        assert_eq!(limits.max_bytes, 4 * 1024 * 1024);
    } else {
        assert_eq!(limits.max_bytes, 8 * 1024 * 1024);
    }
}

#[test]
fn random_edit_series_matches_fresh_counting_byte_for_byte() {
    let session = session();
    // Mix of parsed (1, 2, 4 readings), uppercase-to-lowercase fallback, and unparsed words.
    let vocab = [
        "bolu",
        "boluit",
        "boluitma",
        "keli",
        "KELI",
        "kelesu",
        "boluitmamata",
        "kelesusu",
        "xyz",
        "unknownword",
        "e\u{0301}xtra",
        "\u{00e9}xtra",
    ];
    let mut rng = Rng(0x5EED_1339_CAFE_BABEu64);
    let mut docs = Documents::default();
    let mut tokens: Vec<String> = Vec::new();

    for step_idx in 0..300 {
        let do_remove = !tokens.is_empty() && rng.range(10) < 4;
        if do_remove {
            let count = (1 + rng.range(3)).min(tokens.len());
            let mut removed = Vec::with_capacity(count);
            for _ in 0..count {
                let idx = rng.range(tokens.len());
                removed.push(tokens.swap_remove(idx));
            }
            let rem_text = removed.join(" ");
            let add_text = if rng.range(3) == 0 {
                let w = vocab[rng.range(vocab.len())].to_string();
                tokens.push(w.clone());
                w
            } else {
                String::new()
            };
            docs.apply_text_edits(
                "d1",
                &session,
                &[TextEdit {
                    removed: &rem_text,
                    added: &add_text,
                }],
            )
            .unwrap();
        } else {
            let count = 1 + rng.range(4);
            let mut added = Vec::with_capacity(count);
            for _ in 0..count {
                let w = vocab[rng.range(vocab.len())].to_string();
                tokens.push(w.clone());
                added.push(w);
            }
            let add_text = added.join(" ");
            if step_idx % 2 == 0 {
                docs.apply_text_edits(
                    "d1",
                    &session,
                    &[TextEdit {
                        removed: "",
                        added: &add_text,
                    }],
                )
                .unwrap();
            } else {
                let refs: Vec<&str> = added.iter().map(String::as_str).collect();
                docs.apply_word_deltas("d1", &session, &[], &refs).unwrap();
            }
        }

        if step_idx % 25 == 24 || step_idx == 299 {
            let final_text = tokens.join(" ");
            let live = docs.snapshot("d1", &session).unwrap();
            let fresh = fresh_stats(&session, &final_text);
            assert_eq!(
                stats_bytes(&live),
                stats_bytes(&fresh),
                "mismatch at step {step_idx}"
            );
            let cov = docs.coverage("d1").unwrap();
            assert_eq!(cov.state, CoverageState::Complete);
            assert_eq!(cov.reason, None);
            assert_eq!(cov.tokens, fresh.totals.tokens);
            assert_eq!(cov.types, fresh.totals.types);
        }
    }
}

#[test]
fn add_then_subtract_is_exact_and_leaves_no_empty_buckets() {
    let session = session();
    let mut docs = Documents::default();
    docs.open("d1", &session).unwrap();
    let empty_bytes = docs.get("d1").unwrap().bytes();

    let text = "bolu bolu boluit boluitma keli kelesu xyz";
    docs.apply_text_edits(
        "d1",
        &session,
        &[TextEdit {
            removed: "",
            added: text,
        }],
    )
    .unwrap();
    assert!(docs.get("d1").unwrap().bytes() > empty_bytes);
    assert!(!docs.get("d1").unwrap().shape().is_empty());

    // Remove partially first and verify remaining snapshot matches.
    docs.apply_text_edits(
        "d1",
        &session,
        &[TextEdit {
            removed: "bolu boluit xyz",
            added: "",
        }],
    )
    .unwrap();
    let partial_live = docs.snapshot("d1", &session).unwrap();
    let partial_fresh = fresh_stats(&session, "bolu boluitma keli kelesu");
    assert_eq!(stats_bytes(&partial_live), stats_bytes(&partial_fresh));

    // Remove everything remaining.
    docs.apply_text_edits(
        "d1",
        &session,
        &[TextEdit {
            removed: "bolu boluitma keli kelesu",
            added: "",
        }],
    )
    .unwrap();

    let doc = docs.get("d1").unwrap();
    assert_eq!(doc.totals(), Totals::default());
    assert_eq!(doc.word_count(), 0);
    assert!(doc.shape().is_empty());
    assert_eq!(doc.shape().class_rows().count(), 0);
    assert_eq!(doc.shape().root_rows().count(), 0);
    assert_eq!(doc.shape().root_totals().count(), 0);
    assert_eq!(doc.bytes(), empty_bytes);
    assert_eq!(
        stats_bytes(&docs.snapshot("d1", &session).unwrap()),
        stats_bytes(&fresh_stats(&session, ""))
    );
}

#[test]
fn two_documents_are_independent_and_closing_frees_tracked_bytes() {
    let session = session();
    let mut docs = Documents::default();

    let text_a = "bolu boluit keli";
    let text_b = "boluitma kelesu xyz xyz";
    docs.replace_text("docA", &session, text_a).unwrap();
    docs.replace_text("docB", &session, text_b).unwrap();

    assert_eq!(docs.doc_count(), 2);
    let bytes_a = docs.get("docA").unwrap().bytes();
    let bytes_b = docs.get("docB").unwrap().bytes();
    assert_eq!(docs.bytes(), bytes_a + bytes_b);

    assert_eq!(
        stats_bytes(&docs.snapshot("docA", &session).unwrap()),
        stats_bytes(&fresh_stats(&session, text_a))
    );
    assert_eq!(
        stats_bytes(&docs.snapshot("docB", &session).unwrap()),
        stats_bytes(&fresh_stats(&session, text_b))
    );

    assert!(docs.close("docA"));
    assert!(!docs.close("docA"));
    assert_eq!(docs.doc_count(), 1);
    assert_eq!(docs.bytes(), bytes_b);
    assert_eq!(
        stats_bytes(&docs.snapshot("docB", &session).unwrap()),
        stats_bytes(&fresh_stats(&session, text_b))
    );

    assert!(docs.close("docB"));
    assert_eq!(docs.doc_count(), 0);
    assert_eq!(docs.bytes(), 0);
}

#[test]
fn byte_cap_marks_partial_and_counts_uncounted_without_evicting() {
    let session = session();
    // Tight cap with 30 B headroom so existing repeats succeed while any new word trips Cap.
    let mut probe = Documents::default();
    probe.replace_text("d1", &session, "keli bolu").unwrap();
    let tight_max = probe.bytes() - probe.get("d1").unwrap().recency.bytes() + 30;

    let limits = DocumentStatsLimits {
        max_bytes: tight_max,
        max_docs: 8,
    };
    let mut docs = Documents::new(limits);

    let cov1 = docs.replace_text("d1", &session, "keli bolu").unwrap();
    assert_eq!(cov1.state, CoverageState::Complete);
    assert!(docs.bytes() <= limits.max_bytes);
    assert_eq!(docs.get("d1").unwrap().word_count(), 2);

    // Repeating an already-counted word requires zero extra bytes and succeeds.
    let cov_repeat = docs
        .apply_word_deltas("d1", &session, &[], &["keli"])
        .unwrap();
    assert_eq!(cov_repeat.state, CoverageState::Complete);
    assert_eq!(docs.get("d1").unwrap().occurrences("keli"), 2);

    // Adding new distinct words hits the byte cap; repeated uncounted word adds 1 type and 2 tokens.
    let cov2 = docs
        .apply_word_deltas(
            "d1",
            &session,
            &[],
            &["kelesu", "boluit", "boluitma", "xyz1", "xyz1"],
        )
        .unwrap();
    assert_eq!(cov2.state, CoverageState::Partial);
    assert_eq!(cov2.reason, Some(PartialReason::Cap));
    assert_eq!(cov2.uncounted_types, 4);
    assert_eq!(docs.get("d1").unwrap().uncounted_tokens(), 5);
    assert_eq!(cov2.types, 2 + 4);
    assert_eq!(cov2.tokens, 3 + 5);
    assert!(docs.bytes() <= limits.max_bytes);
    // Previously counted words were never evicted.
    assert_eq!(docs.get("d1").unwrap().occurrences("keli"), 2);
    assert_eq!(docs.get("d1").unwrap().occurrences("bolu"), 1);

    // Replace with counted-only text clears uncounted tally and restores Complete.
    let cov_reset = docs.replace_text("d1", &session, "keli").unwrap();
    assert_eq!(cov_reset.state, CoverageState::Complete);
    assert_eq!(cov_reset.reason, None);
    assert_eq!(cov_reset.uncounted_types, 0);
}

#[test]
fn pending_word_demoted_to_uncounted_when_parsed_record_exceeds_cap() {
    let session = session();
    let cancel = crate::CancelToken::new();
    let bounds = crate::Bounds::unbounded(&cancel);

    // Measure "boluitma" as Pending vs Parsed.
    let mut probe = Documents::default();
    probe
        .replace_text_bounded("d1", &session, "boluitma", 0, &bounds)
        .unwrap();
    let pending_bytes = probe.bytes();
    probe.step("d1", &session, 1, &bounds).unwrap();
    let parsed_bytes = probe.bytes();
    assert!(parsed_bytes > pending_bytes);

    // Allow Pending entry to fit, but disallow the larger Parsed record + shape rows.
    let mut docs = Documents::new(DocumentStatsLimits {
        max_bytes: pending_bytes + 8,
        max_docs: 8,
    });
    let cov1 = docs
        .replace_text_bounded("d1", &session, "boluitma boluitma", 0, &bounds)
        .unwrap();
    assert_eq!(cov1.state, CoverageState::Partial);
    assert_eq!(cov1.reason, Some(PartialReason::Pending));
    assert_eq!(cov1.pending_types, 1);

    let cov2 = docs.step("d1", &session, 1, &bounds).unwrap();
    assert_eq!(cov2.state, CoverageState::Partial);
    assert_eq!(cov2.reason, Some(PartialReason::Cap));
    assert_eq!(cov2.pending_types, 0);
    assert_eq!(cov2.uncounted_types, 1);
    assert_eq!(docs.get("d1").unwrap().uncounted_tokens(), 2);
    assert_eq!(docs.get("d1").unwrap().word_count(), 0);
    assert!(docs.bytes() <= pending_bytes + 8);
}

#[test]
fn max_docs_and_full_bytes_return_documents_full_without_mutating() {
    let session = session();
    let mut docs = Documents::new(DocumentStatsLimits {
        max_bytes: 1024 * 1024,
        max_docs: 2,
    });
    docs.open("d1", &session).unwrap();
    docs.open("d2", &session).unwrap();
    let bytes_before = docs.bytes();

    let err = docs.open("d3", &session).unwrap_err();
    assert!(
        matches!(
            err,
            LiveError::DocumentsFull {
                max_docs: 2,
                open_docs: 2,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(docs.doc_count(), 2);
    assert_eq!(docs.bytes(), bytes_before);

    // A tiny byte limit that cannot fit a single doc's base overhead also returns DocumentsFull.
    let mut tiny = Documents::new(DocumentStatsLimits {
        max_bytes: 64,
        max_docs: 8,
    });
    let err = tiny.open("d1", &session).unwrap_err();
    assert!(matches!(err, LiveError::DocumentsFull { .. }), "{err:?}");
    assert_eq!(tiny.doc_count(), 0);
    assert_eq!(tiny.bytes(), 0);
}

#[test]
fn removing_missing_word_returns_drift_without_mutating_state() {
    let session = session();
    let mut docs = Documents::default();

    // Removing from an unopened doc fails without creating the doc.
    let err = docs
        .apply_word_deltas("d1", &session, &["keli"], &["bolu"])
        .unwrap_err();
    assert_eq!(
        err,
        LiveError::DocumentDrift {
            doc_id: "d1".into(),
            word: "keli".into(),
        }
    );
    assert_eq!(docs.doc_count(), 0);
    assert_eq!(docs.bytes(), 0);

    docs.replace_text("d1", &session, "keli bolu").unwrap();
    let before_snap = stats_bytes(&docs.snapshot("d1", &session).unwrap());
    let before_bytes = docs.bytes();

    // Removing a missing word or too many occurrences in a multi-edit batch leaves state untouched.
    let err = docs
        .apply_text_edits(
            "d1",
            &session,
            &[
                TextEdit {
                    removed: "keli",
                    added: "kelesu",
                },
                TextEdit {
                    removed: "missingword",
                    added: "",
                },
            ],
        )
        .unwrap_err();
    assert_eq!(
        err,
        LiveError::DocumentDrift {
            doc_id: "d1".into(),
            word: "missingword".into(),
        }
    );
    assert_eq!(docs.bytes(), before_bytes);
    assert_eq!(
        stats_bytes(&docs.snapshot("d1", &session).unwrap()),
        before_snap
    );
    assert_eq!(docs.get("d1").unwrap().occurrences("keli"), 1);
    assert_eq!(docs.get("d1").unwrap().occurrences("kelesu"), 0);

    // Removing two occurrences when only one exists also refuses cleanly.
    let err = docs
        .apply_word_deltas("d1", &session, &["keli", "keli"], &[])
        .unwrap_err();
    assert!(matches!(err, LiveError::DocumentDrift { .. }));
    assert_eq!(docs.get("d1").unwrap().occurrences("keli"), 1);
}

#[test]
fn pending_and_stepped_resolution_converge_to_exact_counts() {
    let session = session();
    let mut docs = Documents::default();
    let cancel = crate::CancelToken::new();
    let bounds = crate::Bounds::unbounded(&cancel);

    let text = "bolu boluit boluitma keli kelesu xyz";
    let cov = docs
        .replace_text_bounded("d1", &session, text, 2, &bounds)
        .unwrap();
    assert_eq!(cov.state, CoverageState::Partial);
    assert_eq!(cov.reason, Some(PartialReason::Pending));
    assert_eq!(cov.checked_types, 2);
    assert_eq!(cov.pending_types, 4);
    assert_eq!(cov.types, 6);

    let cov2 = docs.step("d1", &session, 2, &bounds).unwrap();
    assert_eq!(cov2.state, CoverageState::Partial);
    assert_eq!(cov2.checked_types, 4);
    assert_eq!(cov2.pending_types, 2);

    let cov3 = docs.step("d1", &session, 10, &bounds).unwrap();
    assert_eq!(cov3.state, CoverageState::Complete);
    assert_eq!(cov3.reason, None);
    assert_eq!(cov3.checked_types, 6);
    assert_eq!(cov3.pending_types, 0);

    // Stepping with no pending work is a no-op and remains Complete.
    let cov4 = docs.step("d1", &session, 10, &bounds).unwrap();
    assert_eq!(cov4, cov3);

    assert_eq!(
        stats_bytes(&docs.snapshot("d1", &session).unwrap()),
        stats_bytes(&fresh_stats(&session, text))
    );
}

#[test]
fn work_capped_words_count_as_incomplete_not_partial() {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    )
    .load_grammar_xml();
    let session = Session::open_hc_xml(&xml, EngineConfig::cli().with_work_cap(0)).unwrap();
    let mut docs = Documents::default();
    let cov = docs
        .replace_text("d1", &session, "boluitma boluitma xyz")
        .unwrap();
    assert_eq!(cov.state, CoverageState::Complete);
    assert_eq!(cov.reason, None);
    assert_eq!(cov.incomplete_types, 2);
    assert_eq!(cov.tokens, 3);
    assert_eq!(cov.types, 2);
    assert_eq!(
        stats_bytes(&docs.snapshot("d1", &session).unwrap()),
        stats_bytes(&fresh_stats(&session, "boluitma boluitma xyz"))
    );
}

#[test]
fn byte_accounting_sanity_on_thousand_distinct_words() {
    let session = session();
    let mut docs = Documents::default();
    let parsed_base = ["bolu", "boluit", "boluitma", "keli", "kelesu"];
    let mut text = String::new();
    for w in parsed_base {
        text.push_str(w);
        text.push(' ');
    }
    for i in 0..995 {
        text.push_str(&format!("w{i:04} "));
    }

    let cov = docs.replace_text("d1", &session, &text).unwrap();
    assert_eq!(cov.state, CoverageState::Complete);
    assert_eq!(cov.types, 1000);
    let total_bytes = docs.bytes();
    let bytes_per_word = total_bytes as f64 / cov.types as f64;
    // Parsed words carry ~150-250 B with shape tables; unparsed words ~70-80 B.
    assert!(
        (60.0..=300.0).contains(&bytes_per_word),
        "unexpected bytes/word: {bytes_per_word:.2} (total {total_bytes} B for {} types)",
        cov.types
    );
    assert!(total_bytes < DocumentStatsLimits::default().max_bytes);

    // Also measure parsed-only bytes/word on the 5 distinct parsed types.
    let mut parsed_only = Documents::default();
    let p_cov = parsed_only
        .replace_text("p1", &session, "bolu boluit boluitma keli kelesu")
        .unwrap();
    let parsed_bytes_per_word = parsed_only.bytes() as f64 / p_cov.types as f64;
    eprintln!(
        "measured_bytes: mixed_1000_types={} total_bytes={} bytes_per_word={:.2}; parsed_5_types={} total_bytes={} parsed_bytes_per_word={:.2}",
        cov.types,
        total_bytes,
        bytes_per_word,
        p_cov.types,
        parsed_only.bytes(),
        parsed_bytes_per_word
    );
    assert!(
        (100.0..=500.0).contains(&parsed_bytes_per_word),
        "unexpected parsed bytes/word: {parsed_bytes_per_word:.2}"
    );
}

#[test]
fn lexicon_revision_change_triggers_recount_and_steps_back_to_complete() {
    let session = session();
    let mut docs = Documents::default();
    let text = "bolu boluit keli xyz";
    let cov1 = docs.replace_text("d1", &session, text).unwrap();
    assert_eq!(cov1.state, CoverageState::Complete);
    let before_bytes = stats_bytes(&docs.snapshot("d1", &session).unwrap());

    // Bump lexicon revision by adding a stem using characters in this grammar's alphabet.
    let lexicon = session.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "boluk".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();

    let cancel = crate::CancelToken::new();
    let bounds = crate::Bounds::unbounded(&cancel);
    // Step with 1 check: revision change invalidates all 4 words to Pending (Recount), checks 1.
    let cov_recount = docs.step("d1", &session, 1, &bounds).unwrap();
    assert_eq!(cov_recount.state, CoverageState::Partial);
    assert_eq!(cov_recount.reason, Some(PartialReason::Recount));
    assert_eq!(cov_recount.checked_types, 1);
    assert_eq!(cov_recount.pending_types, 3);
    assert_ne!(cov_recount.revision, cov1.revision);

    // Finish stepping: returns to Complete with exact same counts.
    let cov_done = docs.step("d1", &session, 10, &bounds).unwrap();
    assert_eq!(cov_done.state, CoverageState::Complete);
    assert_eq!(cov_done.reason, None);
    assert_eq!(cov_done.pending_types, 0);
    assert_eq!(
        stats_bytes(&docs.snapshot("d1", &session).unwrap()),
        before_bytes
    );
}

#[test]
fn shape_additional_bytes_bounds_actual_growth_for_multi_sequence_burst() {
    let mut shape = ShapeCounts::new();
    let seqs: Vec<Vec<u32>> = (0..10).map(|i| vec![i, i + 1]).collect();
    let predicted = shape.additional_bytes(seqs.iter().map(|s| (0, Some(0), s.as_slice())));
    let before = shape.tracked_bytes();
    for s in &seqs {
        shape.add_single(0, Some(0), s, 1);
    }
    let actual_delta = shape.tracked_bytes() - before;
    assert!(
        predicted >= actual_delta,
        "predicted {predicted} < actual {actual_delta}"
    );
}

#[test]
fn word_counts_snapshot_works_with_zero_parses_and_tracks_word_version() {
    let session = session();
    let cancel = crate::CancelToken::new();
    let bounds = crate::Bounds::unbounded(&cancel);
    let mut docs = Documents::default();

    let cov = docs
        .replace_text_bounded("d1", &session, "bolu bolu keli", 0, &bounds)
        .unwrap();
    assert_eq!(cov.state, CoverageState::Partial);
    assert_eq!(cov.checked_types, 0);
    assert_eq!(cov.pending_types, 2);

    // Asking only for word_shape does not allocate cached_word_counts or build LiveShape when unparsed.
    let s0 = docs.rank_snapshot("d1", &session, true, false).unwrap();
    assert!(s0.live_shape.is_none());
    assert!(s0.word_counts.is_none());
    assert!(!docs.get("d1").unwrap().has_cached_word_counts());
    let v0 = s0.word_version;

    // Asking for word_counts succeeds even with maxChecks: 0 and skips LiveShape when want_word_shape is false.
    let s1 = docs.rank_snapshot("d1", &session, false, true).unwrap();
    assert_eq!(s1.coverage, CoverageState::Partial);
    assert!(s1.live_shape.is_none());
    let wc1 = s1.word_counts.expect("surface word counts returned");
    assert_eq!(wc1.get("bolu"), 2);
    assert_eq!(wc1.get("keli"), 1);
    assert!(docs.get("d1").unwrap().has_cached_word_counts());

    // Repeated snapshot reuses the exact cached Arc.
    let s2 = docs.rank_snapshot("d1", &session, false, true).unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &wc1,
        s2.word_counts.as_ref().unwrap()
    ));

    // Stepping morphological parsing does NOT bump word_version or invalidate cached_word_counts.
    let cov_step = docs.step("d1", &session, 1, &bounds).unwrap();
    assert_eq!(cov_step.checked_types, 1);
    let s3 = docs.rank_snapshot("d1", &session, false, true).unwrap();
    assert_eq!(s3.word_version, v0);
    assert!(std::sync::Arc::ptr_eq(
        &wc1,
        s3.word_counts.as_ref().unwrap()
    ));

    // Adding an occurrence bumps word_version and invalidates cached_word_counts.
    docs.apply_text_edits_bounded(
        "d1",
        &session,
        &[TextEdit {
            removed: "",
            added: "bolu",
        }],
        0,
        &bounds,
    )
    .unwrap();
    assert!(!docs.get("d1").unwrap().has_cached_word_counts());
    assert!(docs.get("d1").unwrap().word_version() > v0);
    let s4 = docs.rank_snapshot("d1", &session, false, true).unwrap();
    assert_eq!(s4.word_counts.unwrap().get("bolu"), 3);

    // Replacing with empty text clears cached_word_counts and returns None.
    docs.replace_text_bounded("d1", &session, "", 0, &bounds)
        .unwrap();
    assert!(!docs.get("d1").unwrap().has_cached_word_counts());
    let s5 = docs.rank_snapshot("d1", &session, true, true).unwrap();
    assert!(s5.word_counts.is_none());
    assert!(s5.live_shape.is_none());
}

#[test]
fn direct_document_methods_apply_session_text_policy() {
    let policy_toml = r#"
format = "pangloss-text-policy/v1"

[segmentation]
joiners = ["+"]
strippable_edge_chars = ["k"]
"#;
    let session = session().with_workspace_text_policy(policy_toml).unwrap();

    let mut docs = Documents::default();
    let cov = docs
        .replace_text("direct", &session, "keli+bolu keli")
        .unwrap();
    assert_eq!(cov.tokens, 2);
    assert_eq!(cov.types, 2);
    let wc = docs
        .rank_snapshot("direct", &session, false, true)
        .unwrap()
        .word_counts
        .unwrap();
    assert_eq!(wc.get("eli+bolu"), 1);
    assert_eq!(wc.get("eli"), 1);

    let cov = docs
        .apply_text_edits(
            "direct",
            &session,
            &[TextEdit {
                removed: "keli",
                added: "keli+bolu",
            }],
        )
        .unwrap();
    assert_eq!(cov.tokens, 2);
    assert_eq!(cov.types, 1);

    let cancel = crate::CancelToken::new();
    let bounds = crate::Bounds::unbounded(&cancel);
    let cov = docs
        .replace_text_bounded("bounded", &session, "keli+bolu keli", 0, &bounds)
        .unwrap();
    assert_eq!(cov.tokens, 2);
    assert_eq!(cov.types, 2);
    let wc = docs
        .rank_snapshot("bounded", &session, false, true)
        .unwrap()
        .word_counts
        .unwrap();
    assert_eq!(wc.get("eli+bolu"), 1);
    assert_eq!(wc.get("eli"), 1);

    let cov = docs
        .apply_text_edits_bounded(
            "bounded",
            &session,
            &[TextEdit {
                removed: "keli",
                added: "keli+bolu",
            }],
            0,
            &bounds,
        )
        .unwrap();
    assert_eq!(cov.tokens, 2);
    assert_eq!(cov.types, 1);
}
