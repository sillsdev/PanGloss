use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pg_foma::cascade_intersect::query::{QueryObject, QuerySpec};
use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar::model::Grammar;
use pg_parse::Morpher;
use pg_snapshot::feature::FeatureSystems;
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    MorphType, Morphology, PartOfSpeech,
};
use pg_snapshot::phonology::{
    BoundaryMarker, Environment, PhonContext, Phoneme, PhonologicalRule, Phonology, RewriteRhs,
    RewriteRule, RuleDirection,
};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};

use super::{ScreenSession, Word};

const POS_NOUN: &str = "pos-noun";
const POS_VERB: &str = "pos-verb";
const SLOT_1: &str = "slot-1";
const SLOT_2: &str = "slot-2";

const STEM_KUMA: &str = "entry-kuma";
const MSA_KUMA: &str = "msa-kuma";
const STEM_SATA: &str = "entry-sata";
const MSA_SATA: &str = "msa-sata";
const STEM_BATA: &str = "entry-bata";
const MSA_BATA: &str = "msa-bata";

const SUF_TA: &str = "entry-ta";
const MSA_TA: &str = "msa-ta";
const SUF_M: &str = "entry-m";
const MSA_M: &str = "msa-m";
const SUF_KK: &str = "entry-kk";
const MSA_KK: &str = "msa-kk";
const SUF_WIDE: &str = "entry-mi";
const MSA_WIDE: &str = "msa-mi";

const ENV_U: &str = "env-u";
const ENV_Q: &str = "env-q";
const ENV_WIDE: &str = "env-wide";
const COMPOUND_NV: &str = "compound-nv";
const PHON_B_TO_T: &str = "pr-b-to-t";

fn ws(form: &str) -> WsForm {
    WsForm {
        ws: "sen".to_string(),
        form: form.to_string(),
    }
}

fn phoneme(rep: &str) -> Phoneme {
    Phoneme {
        guid: format!("ph-{rep}"),
        name: rep.to_string(),
        representations: vec![ws(rep)],
        features: None,
        basic_ipa_symbol: None,
    }
}

fn allomorph(guid: &str, morph_type: MorphType, form: &str, envs: &[&str]) -> Allomorph {
    Allomorph {
        guid: guid.to_string(),
        morph_type,
        is_abstract: false,
        forms: vec![ws(form)],
        environments: envs.iter().map(|e| (*e).to_string()).collect(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

fn stem_entry(guid: &str, msa_guid: &str, form: &str, pos: &str) -> LexEntry {
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![allomorph(
            &format!("allo-{guid}"),
            MorphType::Stem,
            form,
            &[],
        )],
        msas: vec![Msa::Stem {
            guid: msa_guid.to_string(),
            part_of_speech: Some(pos.to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: form.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa_guid.to_string()),
        }],
        entry_refs: Vec::new(),
    }
}

fn suffix_entry(guid: &str, msa_guid: &str, form: &str, envs: &[&str], slot: &str) -> LexEntry {
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws(form)],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![allomorph(
            &format!("allo-{guid}"),
            MorphType::Suffix,
            form,
            envs,
        )],
        msas: vec![Msa::Inflectional {
            guid: msa_guid.to_string(),
            part_of_speech: Some(POS_NOUN.to_string()),
            slots: vec![slot.to_string()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![WsForm {
                ws: "en".to_string(),
                form: form.to_string(),
            }],
            definition: Vec::new(),
            msa: Some(msa_guid.to_string()),
        }],
        entry_refs: Vec::new(),
    }
}

fn build_snapshot(edit: impl FnOnce(&mut Snapshot)) -> Snapshot {
    let noun = PartOfSpeech {
        guid: POS_NOUN.to_string(),
        name: "Noun".to_string(),
        abbreviation: "n".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![
            AffixSlot {
                guid: SLOT_1.to_string(),
                name: "S1".to_string(),
                optional: true,
            },
            AffixSlot {
                guid: SLOT_2.to_string(),
                name: "S2".to_string(),
                optional: true,
            },
        ],
        catalog_source_id: None,
        affix_templates: vec![AffixTemplate {
            guid: "tmpl-noun".to_string(),
            name: "T".to_string(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![SLOT_1.to_string(), SLOT_2.to_string()],
            is_final: true,
        }],
    };
    let verb = PartOfSpeech {
        guid: POS_VERB.to_string(),
        name: "Verb".to_string(),
        abbreviation: "v".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    let morphology = Morphology {
        parts_of_speech: vec![noun, verb],
        compound_rules: vec![CompoundRule::Endocentric {
            guid: COMPOUND_NV.to_string(),
            name: "NV".to_string(),
            disabled: false,
            head_last: true,
            left: CompoundConstituentRequirement {
                part_of_speech: Some(POS_NOUN.to_string()),
                ..CompoundConstituentRequirement::default()
            },
            right: CompoundConstituentRequirement {
                part_of_speech: Some(POS_VERB.to_string()),
                ..CompoundConstituentRequirement::default()
            },
            overriding: CompoundOutcome::default(),
        }],
        ..Morphology::default()
    };
    let mut snapshot = Snapshot::new(
        Project {
            name: "EnvSplitServiceTest".to_string(),
            vernacular_writing_systems: vec!["sen".to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: Vec::new(),
            writing_systems: Vec::new(),
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: ["k", "t", "m", "s", "a", "i", "u", "b", "p"]
                .iter()
                .map(|p| phoneme(p))
                .collect(),
            boundary_markers: vec![BoundaryMarker {
                guid: "bd-plus".to_string(),
                name: "+".to_string(),
                representations: vec![ws("+")],
            }],
            environments: vec![
                Environment {
                    guid: ENV_U.to_string(),
                    name: "u".to_string(),
                    representation: "/_m".to_string(),
                },
                Environment {
                    guid: ENV_Q.to_string(),
                    name: "q".to_string(),
                    representation: "/_kk".to_string(),
                },
                Environment {
                    guid: ENV_WIDE.to_string(),
                    name: "w".to_string(),
                    representation: "/k_".to_string(),
                },
            ],
            rules: vec![PhonologicalRule::Rewrite(RewriteRule {
                guid: PHON_B_TO_T.to_string(),
                name: "bToT".to_string(),
                direction: RuleDirection::LeftToRight,
                structural_description: vec![PhonContext::Segment {
                    phoneme: "ph-b".to_string(),
                }],
                feature_constraint_variables: Vec::new(),
                right_hand_sides: vec![RewriteRhs {
                    structural_change: vec![PhonContext::Segment {
                        phoneme: "ph-t".to_string(),
                    }],
                    ..RewriteRhs::default()
                }],
            })],
            ..Phonology::default()
        },
        morphology,
        Lexicon {
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries: vec![
                stem_entry(STEM_KUMA, MSA_KUMA, "kuma", POS_NOUN),
                stem_entry(STEM_SATA, MSA_SATA, "sata", POS_NOUN),
                stem_entry(STEM_BATA, MSA_BATA, "bata", POS_VERB),
                suffix_entry(SUF_TA, MSA_TA, "ta", &[ENV_U, ENV_Q], SLOT_1),
                suffix_entry(SUF_M, MSA_M, "m", &[], SLOT_2),
                suffix_entry(SUF_KK, MSA_KK, "kk", &[], SLOT_2),
                suffix_entry(SUF_WIDE, MSA_WIDE, "mi", &[ENV_U, ENV_WIDE], SLOT_1),
            ],
        },
    );
    edit(&mut snapshot);
    snapshot
}

fn compile(snapshot: &Snapshot) -> Arc<Grammar> {
    Arc::new(compile_grammar(snapshot).expect("snapshot compiles").0)
}

fn words(list: &[&str]) -> Vec<Word> {
    list.iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect()
}

fn spec(name: &str, objects: &[(&str, &str, bool)]) -> QuerySpec {
    QuerySpec {
        name: name.to_string(),
        objects: objects
            .iter()
            .map(|(k, id, may_be_absent)| QueryObject {
                kind: (*k).to_string(),
                id: Some((*id).to_string()),
                may_be_absent: *may_be_absent,
            })
            .collect(),
    }
}

fn run_batch(
    session: &ScreenSession,
    list: &[Word],
    specs: &[QuerySpec],
    threads: usize,
) -> (Vec<serde_json::Value>, serde_json::Value, usize, bool) {
    let mut rows = Vec::new();
    let run = session
        .run(
            list,
            specs,
            threads,
            None,
            |_| false,
            |row| {
                rows.push(serde_json::to_value(&row).unwrap());
                Ok(())
            },
        )
        .unwrap();
    let mut queries = run.queries.unwrap();
    for obj in queries.as_object_mut().unwrap().values_mut() {
        let map = obj.as_object_mut().unwrap();
        map.remove("buildSeconds");
        map.remove("runSeconds");
    }
    (rows, queries, run.queries_refused, run.whole_corpus)
}

fn query_answer_for_row(row: &serde_json::Value, name: &str) -> &'static str {
    if row["uses"]
        .as_array()
        .is_some_and(|u| u.iter().any(|v| v == name))
    {
        "maybe"
    } else if row["queryReasons"]
        .as_object()
        .is_some_and(|r| r.contains_key(name))
    {
        "undecided"
    } else {
        "no"
    }
}

fn hc_parses(grammar: &Arc<Grammar>, list: &[&str]) -> Vec<BTreeSet<String>> {
    let morpher = Morpher::new(Arc::clone(grammar), usize::MAX);
    list.iter()
        .map(|w| {
            morpher
                .parse_word(w)
                .analyses
                .into_iter()
                .map(|p| format!("{p:?}"))
                .collect()
        })
        .collect()
}

#[test]
fn mixed_env_split_narrows_maybe_words_and_matches_union_and_hc_oracle() {
    let before_snap = build_snapshot(|_| {});
    let before_g = compile(&before_snap);
    let after_snap = build_snapshot(|s| {
        // Edit ENV_Q (`/_kk` -> `/_p`) and STEM_SATA (`sata` -> `pata`) together.
        for e in &mut s.phonology.environments {
            if e.guid == ENV_Q {
                e.representation = "/_p".to_string();
            }
        }
        for e in &mut s.lexicon.entries {
            if e.guid == STEM_SATA {
                e.allomorphs[0].forms = vec![ws("pata")];
            }
        }
    });
    let after_g = compile(&after_snap);

    let probe = [
        "kumatam",  // kuma + ta(ENV_U) + m: uses SUF_TA rule, NO `kk` witness -> narrowed to `no`!
        "kumatakk", // kuma + ta(ENV_Q) + kk: uses SUF_TA with `kk` witness -> `maybe`
        "sata",     // STEM_SATA -> `maybe` before, `no` after
        "pata",     // edited STEM_SATA -> `no` before, `maybe` after
        "kuma",     // plain root -> `no`
        "zzz",      // plain-no -> `no`
    ];
    let list = words(&probe);
    let mixed = spec(
        "mixed",
        &[("environment", ENV_Q, true), ("root", STEM_SATA, true)],
    );
    let only_e = spec("e", &[("environment", ENV_Q, true)]);
    let only_o = spec("o", &[("root", STEM_SATA, true)]);

    let session_before = ScreenSession::build(Arc::clone(&before_g));
    let session_after = ScreenSession::build(Arc::clone(&after_g));
    assert!(session_before.refusal().is_none());
    assert!(session_after.refusal().is_none());

    let (rows_before, summary_before, _, _) =
        run_batch(&session_before, &list, std::slice::from_ref(&mixed), 1);
    let (rows_after, _, _, _) = run_batch(&session_after, &list, &[mixed], 1);

    // 1. Fewer `maybe` words than unsplit: `kumatam` is `no` (would be `maybe` without EnvSplit!).
    assert_eq!(
        query_answer_for_row(&rows_before[0], "mixed"),
        "no",
        "kumatam"
    );
    assert_eq!(
        query_answer_for_row(&rows_before[1], "mixed"),
        "maybe",
        "kumatakk"
    );
    assert_eq!(
        query_answer_for_row(&rows_before[2], "mixed"),
        "maybe",
        "sata"
    );
    assert_eq!(
        summary_before["mixed"]["envGate"]["status"], "applied",
        "{summary_before}"
    );
    assert!(
        summary_before["mixed"]["envGate"]["answeredNo"]
            .as_u64()
            .unwrap()
            >= 1
    );

    // 2. Identical to `Q(E) ∪ Q(O)`.
    let (rows_e, _, _, _) = run_batch(&session_before, &list, &[only_e], 1);
    let (rows_o, _, _, _) = run_batch(&session_before, &list, &[only_o], 1);
    for i in 0..probe.len() {
        let e_ans = query_answer_for_row(&rows_e[i], "e");
        let o_ans = query_answer_for_row(&rows_o[i], "o");
        let expected = if e_ans == "maybe" || o_ans == "maybe" {
            "maybe"
        } else if e_ans == "undecided" || o_ans == "undecided" {
            "undecided"
        } else {
            "no"
        };
        assert_eq!(
            query_answer_for_row(&rows_before[i], "mixed"),
            expected,
            "word {}",
            probe[i]
        );
    }

    // 3. Zero false `no`s against HC across the joint edit of ENV_Q and STEM_SATA.
    let hc_before = hc_parses(&before_g, &probe);
    let hc_after = hc_parses(&after_g, &probe);
    for i in 0..probe.len() {
        if hc_before[i] != hc_after[i] {
            let a = query_answer_for_row(&rows_before[i], "mixed");
            let b = query_answer_for_row(&rows_after[i], "mixed");
            assert!(
                a != "no" || b != "no",
                "HC parse changed for {} yet both runs said no",
                probe[i]
            );
        }
    }
}

#[test]
fn mixed_subset_and_wide_env_queries_fall_back_cleanly() {
    let g = compile(&build_snapshot(|_| {}));
    let session = ScreenSession::build(Arc::clone(&g));
    let probe = ["kumatam", "kumatakk", "kumamim", "sata", "zzz"];
    let list = words(&probe);

    // E.mark ⊆ O.mark: `[ENV_Q, MSA_TA]` does not emit envGate or duplicate Env pass.
    let subset = spec(
        "subset",
        &[("environment", ENV_Q, false), ("affix", MSA_TA, false)],
    );
    let only_affix = spec("affix", &[("affix", MSA_TA, false)]);
    let (rows_sub, sum_sub, _, _) = run_batch(&session, &list, &[subset], 1);
    let (rows_aff, sum_aff, _, _) = run_batch(&session, &list, &[only_affix], 1);
    assert!(sum_sub["subset"]["envGate"].is_null(), "{sum_sub}");
    assert_eq!(
        sum_sub["subset"]["carrierLayers"],
        sum_aff["affix"]["carrierLayers"]
    );
    assert_eq!(sum_sub["subset"]["counts"], sum_aff["affix"]["counts"]);
    for i in 0..probe.len() {
        assert_eq!(
            query_answer_for_row(&rows_sub[i], "subset"),
            query_answer_for_row(&rows_aff[i], "affix")
        );
    }

    // Wide env (`ENV_WIDE` = `/k_`): falls back cleanly with identical verdicts to `Q(E) ∪ Q(O)`.
    let wide = spec(
        "wide",
        &[("environment", ENV_WIDE, false), ("root", STEM_SATA, false)],
    );
    let only_wide = spec("ew", &[("environment", ENV_WIDE, false)]);
    let only_sata = spec("os", &[("root", STEM_SATA, false)]);
    let (rows_wide, sum_wide, _, _) = run_batch(&session, &list, &[wide], 1);
    let (rows_ew, _, _, _) = run_batch(&session, &list, &[only_wide], 1);
    let (rows_os, _, _, _) = run_batch(&session, &list, &[only_sata], 1);
    assert!(sum_wide["wide"]["envGate"].is_null(), "{sum_wide}");
    for i in 0..probe.len() {
        let expected = if query_answer_for_row(&rows_ew[i], "ew") == "maybe"
            || query_answer_for_row(&rows_os[i], "os") == "maybe"
        {
            "maybe"
        } else {
            "no"
        };
        assert_eq!(query_answer_for_row(&rows_wide[i], "wide"), expected);
    }
}

#[test]
fn mixed_env_split_with_magg_head_split_skip_track_multithread_and_interrupt() {
    let g = compile(&build_snapshot(|_| {}));
    let session = ScreenSession::build(Arc::clone(&g));
    assert!(session.refusal().is_none());

    let specs = vec![
        // EnvSplit + root
        spec(
            "env_and_sata",
            &[("environment", ENV_Q, false), ("root", STEM_SATA, false)],
        ),
        // EnvSplit + HeadSplit (other == None)
        spec(
            "env_and_compound",
            &[
                ("environment", ENV_Q, false),
                ("compound-rule", COMPOUND_NV, false),
            ],
        ),
        // EnvSplit + HeadSplit (other == Some(STEM_SATA))
        spec(
            "env_and_compound_and_sata",
            &[
                ("environment", ENV_Q, false),
                ("compound-rule", COMPOUND_NV, false),
                ("root", STEM_SATA, false),
            ],
        ),
        // EnvSplit + skip-track (phon-rule)
        spec(
            "env_and_phon",
            &[
                ("environment", ENV_Q, false),
                ("phon-rule", PHON_B_TO_T, false),
            ],
        ),
        // Extra eligible queries so M_agg (>= 4 eligible passes) activates
        spec("root_kuma", &[("root", STEM_KUMA, false)]),
        spec("affix_m", &[("affix", MSA_M, false)]),
        spec("affix_kk", &[("affix", MSA_KK, false)]),
        spec("pure_env", &[("environment", ENV_Q, false)]),
    ];

    let probe = [
        "kumatam",  // ENV_U on SUF_TA (EnvSplit -> no for ENV_Q)
        "kumatakk", // ENV_Q on SUF_TA (maybe)
        "sata",     // STEM_SATA (maybe)
        "kumabata", // compound(kuma, bata) -> `kumapata` no, `kumatata` via pr0
        "kumatata", // compound(kuma, bata) after pr0 b->t (HeadSplit maybe, pr0 maybe)
        "bata",     // plain-no (obligatory pr0 turns bata->tata), pr0 skip-track maybe!
        "zzz",      // plain-no
        "ta!",      // shape.invalid
    ];
    let list = words(&probe);

    // Compare 1-thread batch (with M_agg) and 4-thread batch against single-query baseline.
    let mut single_summaries = BTreeMap::new();
    let mut expected_uses: Vec<Vec<String>> = vec![Vec::new(); probe.len()];
    for s in &specs {
        let (rows, sum, refused, whole) = run_batch(&session, &list, std::slice::from_ref(s), 1);
        assert_eq!(refused, 0);
        assert!(!whole);
        single_summaries.insert(s.name.clone(), sum[&s.name].clone());
        for (i, r) in rows.iter().enumerate() {
            if query_answer_for_row(r, &s.name) == "maybe" {
                expected_uses[i].push(s.name.clone());
            }
        }
    }

    for threads in [1usize, 4] {
        let (batch_rows, batch_sum, refused, whole) = run_batch(&session, &list, &specs, threads);
        assert_eq!(refused, 0);
        assert!(!whole);
        for (i, r) in batch_rows.iter().enumerate() {
            let uses: Vec<String> = r["uses"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
                .unwrap_or_default();
            assert_eq!(
                uses, expected_uses[i],
                "threads={threads}, word={}",
                probe[i]
            );
        }
        for s in &specs {
            let mut b = batch_sum[&s.name].clone();
            let mut single = single_summaries[&s.name].clone();
            for v in [&mut b, &mut single] {
                let m = v.as_object_mut().unwrap();
                m.remove("screen");
                m.remove("carrierLayers");
                if let Some(exp) = m.get_mut("expands").and_then(|e| e.as_object_mut()) {
                    exp.remove("layers");
                }
            }
            assert_eq!(b, single, "threads={threads}, query={}", s.name);
        }
    }

    // Verify HeadSplit JSON on `env_and_compound` has `other: null` (Env pass not confused with HeadSplit.other).
    assert_eq!(
        single_summaries["env_and_compound"]["headRoots"]["status"],
        "restricted"
    );
    assert!(
        single_summaries["env_and_compound"]["headRoots"]["other"].is_null(),
        "{}",
        single_summaries["env_and_compound"]
    );
    assert!(
        single_summaries["env_and_compound_and_sata"]["headRoots"]["other"].is_object(),
        "{}",
        single_summaries["env_and_compound_and_sata"]
    );
    // Verify skip-track on plain-no `ba`: `env_and_phon` marks `ba` as `maybe`!
    assert!(
        expected_uses[5].contains(&"env_and_phon".to_string()),
        "bata uses env_and_phon via skip-track: {:?}",
        expected_uses[5]
    );

    let counted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let probe_interrupt = {
        let counted = Arc::clone(&counted);
        pg_cascade::Interrupt::from_poll(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        })
    };
    session
        .run_until(
            &list,
            &specs,
            1,
            None,
            &probe_interrupt,
            |_| false,
            |_| Ok(()),
        )
        .unwrap();
    let total_asks = counted.load(std::sync::atomic::Ordering::SeqCst);
    let mut saw_stopped = false;
    for asks in 0..total_asks.min(30) {
        let asks_cnt = std::sync::atomic::AtomicUsize::new(0);
        let intr = pg_cascade::Interrupt::from_poll(move || {
            (asks_cnt.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= asks)
                .then_some(pg_cascade::InterruptReason::Cancelled)
        });
        let run = session
            .run_until(&list, &specs, 1, None, &intr, |_| false, |_| Ok(()))
            .unwrap();
        if run.stopped {
            saw_stopped = true;
            for q in run.queries.unwrap().as_object().unwrap().values() {
                if q["code"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("stopped."))
                {
                    assert_eq!(q["status"], "refused");
                    assert_eq!(q["counts"]["no"], 0);
                    assert_eq!(q["counts"]["maybe"], 0);
                }
            }
        }
    }
    assert!(saw_stopped, "expected at least one stopped run");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prepared_query_cache_handles_env_split_some_to_none_and_none_to_some() {
    use std::sync::Mutex;

    use super::query_run::{
        run_queries_cached, Cell, PreparedQueryKey, Reasons, MAX_CELL_BYTES, PREPARED_BUILDS,
        PREPARED_HITS,
    };
    use pg_foma::cascade_intersect::query::resolve_with_supplied;

    let snap = build_snapshot(|_| {});
    let grammar = compile(&snap);
    let session = ScreenSession::build(Arc::clone(&grammar));
    let phonology = session
        .analyzer
        .get()
        .map_or(&[][..], |a| a.phonology.as_slice());
    let mixed = spec(
        "mixed",
        &[("environment", ENV_Q, true), ("root", STEM_SATA, true)],
    );
    let key = PreparedQueryKey {
        lexicon_revision: pg_lexicon::Revision::initial(),
        added_stems: false,
        universe: session.universe(),
        specs: vec![mixed],
    };
    let run_one = |cache: &Mutex<super::PreparedQuerySlot>, word: &str| {
        let mut reasons = Reasons::default();
        let list = words(&[word]);
        let (runs, stopped) = run_queries_cached(
            &session,
            &key,
            cache,
            |s| resolve_with_supplied(&session.grammar, phonology, s, &[]),
            None,
            &list,
            &[false],
            &mut reasons,
            MAX_CELL_BYTES,
            &pg_cascade::Interrupt::never(),
        );
        assert!(stopped.is_none());
        runs[0].cell_code(0, &reasons, false).0
    };

    // Transition 1: env_needs = Some -> None (must hit cache and mask Pass::Env without panicking).
    let cache = Mutex::new(super::PreparedQuerySlot::default());
    PREPARED_BUILDS.with(|c| c.set(0));
    PREPARED_HITS.with(|c| c.set(0));
    super::ENV_GATE_COMPILES.with(|c| c.set(0));
    assert_eq!(run_one(&cache, "kumatakk"), Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 1);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 0);
    assert_eq!(super::ENV_GATE_COMPILES.with(|c| c.get()), 1);
    assert_eq!(run_one(&cache, "kumatam"), Cell::No);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 1);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 1);
    assert_eq!(
        super::ENV_GATE_COMPILES.with(|c| c.get()),
        1,
        "cache hit must reuse precompiled env_gate environments"
    );

    // Transition 2: env_needs = None -> Some (must rebuild to add Pass::Env, then hit).
    let cache2 = Mutex::new(super::PreparedQuerySlot::default());
    PREPARED_BUILDS.with(|c| c.set(0));
    PREPARED_HITS.with(|c| c.set(0));
    super::ENV_GATE_COMPILES.with(|c| c.set(0));
    assert_eq!(run_one(&cache2, "kumatam"), Cell::No);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 1);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 0);
    assert_eq!(super::ENV_GATE_COMPILES.with(|c| c.get()), 1);
    assert_eq!(run_one(&cache2, "kumatakk"), Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 2);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 0);
    assert_eq!(super::ENV_GATE_COMPILES.with(|c| c.get()), 2);
    assert_eq!(run_one(&cache2, "kumatakk"), Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 2);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 1);
    assert_eq!(
        super::ENV_GATE_COMPILES.with(|c| c.get()),
        2,
        "cache hit after rebuild must reuse precompiled env_gate environments"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prepared_query_slot_generation_blocks_stale_store_after_clear() {
    use std::sync::Mutex;

    use super::query_run::{
        run_queries_cached, Cell, PreparedQueryKey, Reasons, MAX_CELL_BYTES, PREPARED_BUILDS,
        PREPARED_HITS,
    };
    use pg_foma::cascade_intersect::query::resolve_with_supplied;

    let snap = build_snapshot(|_| {});
    let grammar = compile(&snap);
    let session = ScreenSession::build(Arc::clone(&grammar));
    let phonology = session
        .analyzer
        .get()
        .map_or(&[][..], |a| a.phonology.as_slice());
    let mixed = spec(
        "mixed",
        &[("environment", ENV_Q, true), ("root", STEM_SATA, true)],
    );
    let key = PreparedQueryKey {
        lexicon_revision: pg_lexicon::Revision::initial(),
        added_stems: false,
        universe: session.universe(),
        specs: vec![mixed],
    };
    let cache = Mutex::new(super::PreparedQuerySlot::default());
    PREPARED_BUILDS.with(|c| c.set(0));
    PREPARED_HITS.with(|c| c.set(0));

    // Simulate set_cache_profile clearing the slot while PreparedQuery::build is in flight.
    let mut reasons = Reasons::default();
    let list = words(&["kumatakk"]);
    let (runs, stopped) = run_queries_cached(
        &session,
        &key,
        &cache,
        |s| {
            cache.lock().unwrap().clear();
            resolve_with_supplied(&session.grammar, phonology, s, &[])
        },
        None,
        &list,
        &[false],
        &mut reasons,
        MAX_CELL_BYTES,
        &pg_cascade::Interrupt::never(),
    );
    assert!(stopped.is_none());
    assert_eq!(runs[0].cell_code(0, &reasons, false).0, Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 1);
    assert_eq!(cache.lock().unwrap().generation(), 1);
    assert!(
        cache.lock().unwrap().is_empty(),
        "in-flight build must not resurrect cache entry cleared during build"
    );

    // Next call builds cleanly at the new generation and populates the slot.
    let mut reasons = Reasons::default();
    let (runs, stopped) = run_queries_cached(
        &session,
        &key,
        &cache,
        |s| resolve_with_supplied(&session.grammar, phonology, s, &[]),
        None,
        &list,
        &[false],
        &mut reasons,
        MAX_CELL_BYTES,
        &pg_cascade::Interrupt::never(),
    );
    assert!(stopped.is_none());
    assert_eq!(runs[0].cell_code(0, &reasons, false).0, Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 2);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 0);
    assert_eq!(cache.lock().unwrap().generation(), 1);
    assert!(!cache.lock().unwrap().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prepared_query_slot_excludes_shared_session_tables_from_retention_budget() {
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;

    use super::query_run::{
        run_queries_cached, Cell, PreparedQueryKey, Reasons, MAX_CELL_BYTES, PREPARED_BUILDS,
        PREPARED_HITS, PREPARED_SKIPPED_CAP,
    };
    use pg_foma::cascade_intersect::query::resolve_with_supplied;

    let snap = build_snapshot(|_| {});
    let grammar = compile(&snap);
    let session = ScreenSession::build(Arc::clone(&grammar));
    let shared = session.shared_tables().expect("session screen has tables");
    let phonology = session
        .analyzer
        .get()
        .map_or(&[][..], |a| a.phonology.as_slice());
    let q = spec("root_only", &[("root", STEM_SATA, true)]);
    let resolved = resolve_with_supplied(&session.grammar, phonology, &q, &[]);
    let analyzer = session.analyzer.get().expect("analyzer present");
    let base = pg_cascade::QueryBase::new_with_shared(
        &analyzer.layers,
        None,
        Some(Arc::clone(&shared)),
        session.query_caps,
        &pg_cascade::Interrupt::never(),
    )
    .expect("base builds");
    let member = base
        .build_query(&resolved.mark, &pg_cascade::Interrupt::never())
        .expect("query builds");
    let set = base.build_set(vec![member]);
    let total = set.table_bytes();
    let unique = set.unique_table_bytes(Some(&shared));
    assert!(
        unique < total,
        "premise needs session-shared tables: unique={unique}, total={total}"
    );

    // A budget between unique and total retains the entry only because shared session tables are excluded.
    session
        .query_table_bytes
        .store(unique as usize, Ordering::Relaxed);
    let key = PreparedQueryKey {
        lexicon_revision: pg_lexicon::Revision::initial(),
        added_stems: false,
        universe: session.universe(),
        specs: vec![q],
    };
    let cache = Mutex::new(super::PreparedQuerySlot::default());
    PREPARED_BUILDS.with(|c| c.set(0));
    PREPARED_HITS.with(|c| c.set(0));
    PREPARED_SKIPPED_CAP.with(|c| c.set(0));

    let list = words(&["sata"]);
    let mut reasons = Reasons::default();
    let (runs, stopped) = run_queries_cached(
        &session,
        &key,
        &cache,
        |s| resolve_with_supplied(&session.grammar, phonology, s, &[]),
        None,
        &list,
        &[false],
        &mut reasons,
        MAX_CELL_BYTES,
        &pg_cascade::Interrupt::never(),
    );
    assert!(stopped.is_none());
    assert_eq!(runs[0].cell_code(0, &reasons, false).0, Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 1);
    assert_eq!(PREPARED_SKIPPED_CAP.with(|c| c.get()), 0);
    assert!(!cache.lock().unwrap().is_empty());

    // Second chunk hits the retained entry without rebuilding.
    let mut reasons = Reasons::default();
    let (runs, stopped) = run_queries_cached(
        &session,
        &key,
        &cache,
        |s| resolve_with_supplied(&session.grammar, phonology, s, &[]),
        None,
        &list,
        &[false],
        &mut reasons,
        MAX_CELL_BYTES,
        &pg_cascade::Interrupt::never(),
    );
    assert!(stopped.is_none());
    assert_eq!(runs[0].cell_code(0, &reasons, false).0, Cell::Maybe);
    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 1);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 1);

    // Tightening below unique bytes still skips retention via PREPARED_SKIPPED_CAP.
    if unique > 0 {
        session
            .query_table_bytes
            .store((unique - 1) as usize, Ordering::Relaxed);
        let mut reasons = Reasons::default();
        let (_, stopped) = run_queries_cached(
            &session,
            &key,
            &cache,
            |s| resolve_with_supplied(&session.grammar, phonology, s, &[]),
            None,
            &list,
            &[false],
            &mut reasons,
            MAX_CELL_BYTES,
            &pg_cascade::Interrupt::never(),
        );
        assert!(stopped.is_none());
        assert_eq!(PREPARED_SKIPPED_CAP.with(|c| c.get()), 1);
        assert!(cache.lock().unwrap().is_empty());
    }
}
