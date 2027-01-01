//! Hand-checked on `convergent-stemname-mpr-homophones`: `bolu` and `boluit` have two readings, `boluitma` four.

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

fn count<S: AsRef<str>>(
    session: &Session,
    texts: &[S],
    threads: usize,
) -> Result<MorphemeStats, CountError> {
    count_texts(
        session,
        texts.iter().map(|t| t.as_ref().as_bytes()),
        threads,
    )
}

const A: &str = "bolu bolu boluit kelesu keli xyz\n";
const B: &str = "boluitma bolu KELI bolu\n";

/// Root rows as `(root key, affix keys, units)`, with the keys the document's own tables give.
fn root_rows(stats: &MorphemeStats) -> Vec<(&str, Vec<&str>, u64)> {
    let mut out = Vec::new();
    for (root, rows) in &stats.root_rows {
        for &(seq, n) in rows {
            let affixes = stats.seqs[seq as usize]
                .iter()
                .map(|&x| stats.affixes[x as usize].as_str())
                .collect();
            out.push((stats.roots[*root as usize].as_str(), affixes, n));
        }
    }
    out.sort();
    out
}

fn class_rows(stats: &MorphemeStats) -> Vec<Vec<(Vec<&str>, u64)>> {
    let mut out: Vec<Vec<(Vec<&str>, u64)>> = stats
        .class_rows
        .iter()
        .map(|(_, rows)| {
            let mut rows: Vec<_> = rows
                .iter()
                .map(|&(seq, n)| {
                    let affixes = stats.seqs[seq as usize]
                        .iter()
                        .map(|&x| stats.affixes[x as usize].as_str())
                        .collect();
                    (affixes, n)
                })
                .collect();
            rows.sort();
            rows
        })
        .collect();
    out.sort();
    out
}

const W: u64 = SPLIT_SCALE;

#[test]
fn an_ambiguous_word_splits_over_its_readings_into_class_and_root_rows() {
    let stats = count(&session(), &[A], 1).unwrap();
    // 6 tokens, 6 types in one text: bolu x2, boluit, kelesu, keli, xyz; xyz has no reading.
    let totals = stats.totals;
    assert_eq!((totals.tokens, totals.types), (6, 5));
    assert_eq!((totals.parsed_types, totals.unparsed_types), (4, 1));
    // bolu and boluit have two readings each (half a type apiece), keli and kelesu one: 4 single-reading types.
    assert_eq!(stats.single_readings, 4 * W);
    assert_eq!(stats.compound_readings, 0);
    let half = W / 2;
    let want: Vec<(&str, Vec<&str>, u64)> = vec![
        ("eBoluA", vec![], half),
        ("eBoluA", vec!["rDer"], half),
        ("eBoluB", vec![], half),
        ("eBoluB", vec!["rDer"], half),
        ("eKele", vec![], W),
        ("eKele", vec!["rSg"], W),
    ];
    assert_eq!(root_rows(&stats), want);
    let totals: Vec<(&str, u64)> = stats
        .root_totals
        .iter()
        .map(|&(r, n)| (stats.roots[r as usize].as_str(), n))
        .collect();
    assert_eq!(totals, [("eBoluA", W), ("eBoluB", W), ("eKele", 2 * W)]);
    // Each root is alone in its stem class, so the class rows are the root rows.
    let by_class = class_rows(&stats);
    assert_eq!(stats.classes.len(), 3);
    assert_eq!(
        by_class,
        vec![
            vec![(vec![], half), (vec!["rDer"], half)],
            vec![(vec![], half), (vec!["rDer"], half)],
            vec![(vec![], W), (vec!["rSg"], W)],
        ]
    );
}

#[test]
fn a_word_in_four_readings_gives_each_a_quarter_and_the_affix_order_is_kept() {
    let stats = count(&session(), &["boluitma"], 1).unwrap();
    let quarter = W / 4;
    let want: Vec<(&str, Vec<&str>, u64)> = vec![
        ("eBoluA", vec!["rDer", "rMaReq"], quarter),
        ("eBoluA", vec!["rDer", "rMbExc"], quarter),
        ("eBoluB", vec!["rDer", "rMaExc"], quarter),
        ("eBoluB", vec!["rDer", "rMbReq"], quarter),
    ];
    assert_eq!(root_rows(&stats), want);
    assert_eq!(stats.single_readings, W);
}

// Reference: toy.py with K = 3 classes, V = 8 affixes (5 in no slot, 2 in excSlot, 1 in taSlot), D = 27/2, P(one root) = 11/12.
#[test]
fn the_score_of_keli_and_of_the_ambiguous_bolu_is_the_hand_computed_fraction() {
    let session = session();
    let stats = count(&session, &["bolu boluit boluitma keli kelesu\n"], 1).unwrap();
    let training = Training::load(&session, &stats).unwrap();
    let surprise = |word: &str| {
        let verdict = session.check_word(
            word,
            &crate::CallCtx {
                cancel: &crate::CancelToken::new(),
                marks: None,
            },
        );
        training.penalty_surprise(&verdict.structured, &[]).unwrap()
    };
    let close = |got: f64, want: f64| assert!((got - want).abs() < 1e-12, "{got} {want}");
    close(surprise("keli"), -(1133.0f64 / 6912.0).ln());
    close(surprise("bolu"), -(6085.0f64 / 28512.0).ln());
}

#[test]
fn the_same_text_is_the_same_bytes_at_any_thread_count() {
    let session = session();
    let texts = [
        A.repeat(7),
        B.repeat(5),
        "boluitmamata kelesusu keli\n".into(),
    ];
    let bytes = |threads| serde_json::to_vec(&count(&session, &texts, threads).unwrap()).unwrap();
    let one = bytes(1);
    for threads in [2, 3, 8] {
        assert_eq!(one, bytes(threads), "{threads} threads");
    }
}

#[test]
fn the_counts_of_two_texts_add_to_the_counts_of_both() {
    let session = session();
    let both = count(&session, &[A, B], 2).unwrap();
    let mut sum = count(&session, &[A], 1).unwrap();
    sum.add(&count(&session, &[B], 3).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_vec(&both).unwrap(),
        serde_json::to_vec(&sum).unwrap()
    );
    assert_eq!(both.texts, 2);
    // `bolu` is in both texts, so it is two types, as the document says.
    assert_eq!(both.totals.types, 5 + 3);
}

#[test]
fn counts_of_another_inventory_do_not_add() {
    let mut stats = count(&session(), &[A], 1).unwrap();
    let mut other = stats.clone();
    other.inventory_digest = "sha256:other".into();
    assert!(stats
        .add(&other)
        .unwrap_err()
        .contains("different inventories"));
}

fn grammar_xml() -> String {
    pg_conformance_fixtures::require_fixture("edge-cases", "convergent-stemname-mpr-homophones")
        .load_grammar_xml()
}

fn digest_of_xml(xml: &str) -> String {
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    count(&session, &[""], 1).unwrap().inventory_digest
}

#[test]
fn the_digest_ignores_unrelated_edits_and_follows_the_inventory() {
    let xml = grammar_xml();
    let digest = digest_of_xml(&xml);
    let renamed = xml.replace("<Name>HomophonousGates</Name>", "<Name>Other</Name>");
    let glossed = xml.replace("<Gloss>kele</Gloss>", "<Gloss>kele two</Gloss>");
    assert_ne!(xml, renamed);
    assert_ne!(xml, glossed);
    assert_eq!(digest, digest_of_xml(&renamed));
    assert_eq!(digest, digest_of_xml(&glossed));
    let other_key = xml.replace("\"eKele\"", "\"eKeleTwo\"");
    assert_ne!(xml, other_key);
    assert_ne!(digest, digest_of_xml(&other_key));
    let other_class = xml.replace("posN", "posM");
    assert_ne!(xml, other_class);
    assert_ne!(digest, digest_of_xml(&other_class));
}

#[test]
fn shares_add_to_the_whole_token_for_any_number_of_readings() {
    for n in [1usize, 2, 3, 4, 11, 13, 16, 17, 100, 1_000] {
        let shares: Vec<u64> = count::shares(n).collect();
        assert_eq!(shares.len(), n);
        assert_eq!(shares.iter().sum::<u64>(), SPLIT_SCALE, "{n} readings");
        // The remainder goes to the first readings, one unit each.
        let (low, rest) = (SPLIT_SCALE / n as u64, (SPLIT_SCALE % n as u64) as usize);
        assert!(shares[..rest].iter().all(|s| *s == low + 1), "{n}");
        assert!(shares[rest..].iter().all(|s| *s == low), "{n}");
    }
    // 17 does not divide the scale: the first 5 readings get one unit more.
    assert_eq!(SPLIT_SCALE % 17, 5);
}

#[test]
fn a_word_stopped_by_the_work_cap_is_incomplete_and_adds_nothing() {
    let xml = grammar_xml();
    let session = Session::open_hc_xml(&xml, EngineConfig::cli().with_work_cap(0)).unwrap();
    let stats = count(&session, &["boluitma boluitma xyz\n"], 1).unwrap();
    let totals = stats.totals;
    assert_eq!((totals.tokens, totals.types), (3, 2));
    assert_eq!(totals.incomplete_types, 2);
    assert_eq!((totals.parsed_types, totals.unparsed_types), (0, 0));
    assert_eq!(stats.single_readings, 0);
    assert!(stats.class_rows.is_empty() && stats.root_rows.is_empty());
}

#[test]
fn a_text_with_too_many_distinct_words_is_refused_not_cut() {
    let session = session();
    let at_limit = count_texts_limited(
        &session,
        ["bolu keli bolu".as_bytes()],
        1,
        2,
        Weighting::Uniform,
    )
    .unwrap()
    .0;
    assert_eq!(at_limit.totals.types, 2);
    let error = count_texts_limited(
        &session,
        ["bolu keli xyz".as_bytes()],
        1,
        2,
        Weighting::Uniform,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        CountError::TooManyTypes { text: 0, limit: 2 }
    ));
    assert!(error.to_string().contains("more than 2 distinct words"));
}

#[test]
fn a_verdicts_morpheme_ids_are_the_inventorys_ordinals_for_roots_and_affixes() {
    let session = session();
    let inventory = super::inventory::Inventory::of(session.grammar()).unwrap();
    let verdict = session.check_word(
        "boluitma",
        &crate::CallCtx {
            cancel: &crate::CancelToken::new(),
            marks: None,
        },
    );
    assert_eq!(verdict.structured.len(), 4, "four readings");
    let mut keys = std::collections::BTreeSet::new();
    for reading in &verdict.structured {
        assert!(reading.morpheme_ids.len() >= 3, "root and affixes");
        for &id in &reading.morpheme_ids {
            let def = &inventory.morphemes[id as usize];
            assert_eq!(def.key, session.grammar().morphemes[id as usize].xml_key);
            keys.insert(def.key.as_str());
        }
    }
    for want in ["eBoluA", "eBoluB", "rDer"] {
        assert!(keys.contains(want), "{want} in {keys:?}");
    }
    assert!(verdict.structured.iter().all(|r| r
        .morpheme_ids
        .iter()
        .any(|&id| inventory.morphemes[id as usize].key == "rDer")));
}

#[test]
fn roots_no_stem_class_describes_share_one_class_with_an_ordinary_row() {
    let xml = include_str!("../../tests/data/suggest-diacritic.xml");
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    let stats = count(&session, &["fom fom vem\n"], 1).unwrap();
    let none = stats
        .classes
        .iter()
        .position(|c| c == inventory::NO_CLASS_KEY)
        .expect("the grammar has roots no stem class describes") as u32;
    assert_eq!(stats.single_readings, 2 * W);
    let totals: Vec<(&str, u64)> = stats
        .root_totals
        .iter()
        .map(|&(root, n)| (stats.roots[root as usize].as_str(), n))
        .collect();
    assert_eq!(totals, [("eFom", W), ("eVem", W)]);
    let held: u64 = stats
        .class_rows
        .iter()
        .filter(|(class, _)| *class == none)
        .flat_map(|(_, rows)| rows.iter().map(|&(_, n)| n))
        .sum();
    assert_eq!(held, W, "fom has no stem class and vem has one");
}

fn synthetic_analysis(
    morpheme_ids: Vec<u32>,
    guessed: bool,
    realization_id: Option<&str>,
) -> pg_parse::WordAnalysis {
    let supplied = realization_id.map(|rid| pg_parse::SuppliedRoot {
        entry_id: "pgl_test".into(),
        realization_id: rid.into(),
        lexical_spelling: "x".into(),
        gloss: String::new(),
        syn_fs: pg_featstruct::FeatureStruct::default(),
        mpr: pg_grammar::model::MprSet::default(),
        stratum: pg_grammar::model::StratumId(0),
        authority: pg_parse::RootAuthority::Supplied,
    });
    let morpheme_roots = morpheme_ids
        .iter()
        .map(|&id| (id == u32::MAX).then(|| supplied.clone()).flatten())
        .collect();
    pg_parse::WordAnalysis {
        morpheme_ids,
        morph_occurrences: Vec::new(),
        root_morpheme_index: 0,
        pos_id: Some(0),
        syn_fs: pg_featstruct::FeatureStruct::default(),
        mpr: pg_grammar::model::MprSet::default(),
        guessed,
        guessed_string: None,
        guessed_pattern: None,
        provenance: if guessed {
            pg_parse::AnalysisProvenance::Guessed
        } else if let Some(ref root) = supplied {
            pg_parse::AnalysisProvenance::Supplied {
                entry_id: root.entry_id.clone(),
            }
        } else {
            pg_parse::AnalysisProvenance::Grammar
        },
        supplied_root: supplied,
        morpheme_roots,
        compound_plan: None,
    }
}

#[test]
fn guessed_and_unmappable_supplied_readings_are_skipped_while_distinct_classes_split() {
    let session = session();
    let inventory = super::inventory::Inventory::of(session.grammar()).unwrap();
    let sig0 = inventory.shape.classes[0].clone();
    let sig1 = inventory.shape.classes[1].clone();

    let analyses = vec![
        // Guessed reading must never count.
        synthetic_analysis(vec![u32::MAX], true, None),
        // Unmappable supplied root (no realization_id, missing ':', unknown signature) must skip cleanly.
        synthetic_analysis(vec![u32::MAX], false, None),
        synthetic_analysis(vec![u32::MAX], false, Some("no_colon")),
        synthetic_analysis(vec![u32::MAX], false, Some("pgl_1:sig_missing")),
        // Two valid supplied readings with different class signatures stay distinct.
        synthetic_analysis(vec![u32::MAX], false, Some(&format!("pgl_a:{sig0}"))),
        synthetic_analysis(vec![u32::MAX], false, Some(&format!("pgl_b:{sig1}"))),
        // Duplicate derivation of pgl_a:sig0 deduplicates.
        synthetic_analysis(vec![u32::MAX], false, Some(&format!("pgl_a:{sig0}"))),
    ];

    let extracted = count::extract_readings(&inventory, &analyses);
    assert_eq!(extracted.len(), 2, "two distinct supplied-class readings");
    let mut classes: Vec<u32> = extracted
        .iter()
        .map(|s| match s {
            count::ReadingShape::Single { class, root, .. } => {
                assert_eq!(*root, None);
                *class
            }
            _ => panic!("expected Single reading"),
        })
        .collect();
    classes.sort_unstable();
    assert_eq!(classes, vec![0, 1]);
}

fn weighted(session: &Session, text: &str, weighting: Weighting, threads: usize) -> MorphemeStats {
    count_texts_weighted(session, [text.as_bytes()], threads, weighting)
        .unwrap()
        .0
}

#[test]
fn uniform_weighting_is_the_plain_count() {
    let session = session();
    assert_eq!(
        weighted(&session, A, Weighting::Uniform, 2),
        count(&session, &[A], 2).unwrap()
    );
}

#[test]
fn em_weighting_keeps_unambiguous_words_and_every_types_whole_unit() {
    let session = session();
    let uniform = weighted(&session, "keli kelesu", Weighting::Uniform, 1);
    let em = weighted(&session, "keli kelesu", Weighting::Em { max_rounds: 10 }, 1);
    assert_eq!(em, uniform);
    let stats = weighted(&session, A, Weighting::Em { max_rounds: 10 }, 1);
    let mass: u64 = stats.root_totals.iter().map(|&(_, n)| n).sum();
    assert_eq!(mass, 4 * W);
    assert_eq!(stats.single_readings, 4 * W);
}

#[test]
fn em_weighting_is_the_same_document_at_any_thread_count() {
    let session = session();
    let em = Weighting::Em { max_rounds: 10 };
    let one = weighted(&session, A, em, 1);
    for threads in [2, 7] {
        assert_eq!(weighted(&session, A, em, threads), one, "{threads} threads");
    }
}

#[test]
fn em_weighting_of_nothing_countable_is_the_empty_document() {
    let session = session();
    let em = Weighting::Em { max_rounds: 10 };
    for text in ["", "xyz qqq\n"] {
        let stats = weighted(&session, text, em, 1);
        assert!(stats.root_totals.is_empty(), "{text:?}");
        assert_eq!(stats, weighted(&session, text, Weighting::Uniform, 1));
    }
}
