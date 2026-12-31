use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{MprSet, StratumId};
use pg_parse::ParseOptions;
use pg_parse::{AnalysisProvenance, Morpher, RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use pg_rules::stats::{ObjectKind, OverlayPhase};
#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;

fn grammar() -> pg_grammar_model::model::Grammar {
    pg_grammar::load(r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation><Representation>á</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="n"><Gloss>official</Gloss><Allomorphs><Allomorph id="ao"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#).unwrap()
}

fn supplied(id: &str, spelling: &str, gloss: &str, authority: RootAuthority) -> SuppliedRoot {
    SuppliedRoot {
        entry_id: id.into(),
        realization_id: format!("{id}:sig0"),
        lexical_spelling: spelling.into(),
        gloss: gloss.into(),
        syn_fs: FeatureStruct::EMPTY,
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority,
    }
}

#[test]
fn one_entry_with_multiple_signature_realizations_survives_dedup() {
    let g = std::sync::Arc::new(grammar());
    let mut first = supplied("pgl_multi", "b", "multi", RootAuthority::Supplied);
    let mut second = first.clone();
    first.realization_id = "pgl_multi:sig-n".into();
    second.realization_id = "pgl_multi:sig-v".into();
    let overlay = std::sync::Arc::new(SuppliedRootOverlay::build(&g, vec![first, second]).unwrap());
    let parsed = Morpher::new_with_overlay(g.clone(), 10_000, overlay.clone()).parse_word("b");
    assert_eq!(
        parsed
            .structured
            .iter()
            .filter(|a| matches!(a.provenance, AnalysisProvenance::Supplied { .. }))
            .count(),
        2
    );
}

#[test]
fn overlay_trie_shares_prefixes_at_scale() {
    let g = std::sync::Arc::new(grammar());
    let roots = (0..1_000)
        .map(|i| supplied(&format!("pgl_{i}"), "b", "", RootAuthority::Supplied))
        .collect();
    let overlay = std::sync::Arc::new(SuppliedRootOverlay::build(&g, roots).unwrap());
    assert_eq!(overlay.node_count(StratumId(0)), 2);
    assert_eq!(
        Morpher::new_with_overlay(g.clone(), 100_000, overlay.clone())
            .parse_word("b")
            .structured
            .iter()
            .filter(|a| matches!(a.provenance, AnalysisProvenance::Supplied { .. }))
            .count(),
        1_000
    );
}

#[test]
fn overlay_trie_uses_char_def_closure_on_identity_miss() {
    let xml = r#"<HermitCrabInput><Language><Name>F</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem><SymbolicFeature id="voice"><Name>voice</Name><Symbols><Symbol id="plus">+</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="voice" symbolValues="plus" /></SegmentDefinition><SegmentDefinition id="d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="voice" symbolValues="plus" /></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries /></Stratum></Strata></Language></HermitCrabInput>"#;
    let g = std::sync::Arc::new(pg_grammar::load(xml).unwrap());
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![supplied("pgl_closure", "b", "", RootAuthority::Supplied)],
        )
        .unwrap(),
    );
    let parsed = Morpher::new_with_overlay(g.clone(), 10_000, overlay.clone()).parse_word("d");
    assert!(parsed.structured.iter().any(|a| matches!(
        a.provenance,
        AnalysisProvenance::Supplied { ref entry_id } if entry_id == "pgl_closure"
    )));
}

#[test]
fn overlay_and_provenance_have_canonical_tagged_wire_shapes() {
    let root = supplied(
        "pgl_wire",
        "b",
        "wire",
        RootAuthority::SuppliedOverride {
            official_entry_id: "official-b".into(),
        },
    );
    let json = serde_json::to_value(&root).unwrap();
    assert_eq!(json["entryId"], "pgl_wire");
    assert_eq!(json["realizationId"], "pgl_wire:sig0");
    assert_eq!(json["authority"]["kind"], "suppliedOverride");
    assert_eq!(serde_json::from_value::<SuppliedRoot>(json).unwrap(), root);

    let provenance = AnalysisProvenance::SuppliedOverride {
        entry_id: "pgl_wire".into(),
        overridden_grammar_entry_id: "official-b".into(),
    };
    let json = serde_json::to_value(&provenance).unwrap();
    assert_eq!(json["kind"], "suppliedOverride");
    assert_eq!(json["entryId"], "pgl_wire");
    assert_eq!(
        serde_json::from_value::<AnalysisProvenance>(json).unwrap(),
        provenance
    );
}

#[test]
fn supplied_homographs_survive_and_alternate_representations_are_equivalent() {
    let g = std::sync::Arc::new(grammar());
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![
                supplied("pgl_one", "á", "one", RootAuthority::Supplied),
                supplied("pgl_two", "á", "two", RootAuthority::Supplied),
            ],
        )
        .unwrap(),
    );
    let parsed = Morpher::new_with_overlay(g.clone(), 10_000, overlay.clone()).parse_word("a");
    let mut ids: Vec<_> = parsed
        .structured
        .iter()
        .filter_map(|a| match &a.provenance {
            AnalysisProvenance::Supplied { entry_id } => Some(entry_id.as_str()),
            _ => None,
        })
        .collect();
    ids.sort();
    assert_eq!(ids, ["pgl_one", "pgl_two"]);
    let decomposed =
        Morpher::new_with_overlay(g.clone(), 10_000, overlay.clone()).parse_word("a\u{301}");
    assert_eq!(
        decomposed
            .structured
            .iter()
            .filter(|a| matches!(a.provenance, AnalysisProvenance::Supplied { .. }))
            .count(),
        2
    );
}

#[test]
fn supplied_root_participates_in_ordinary_inflection() {
    let rule = r#"<MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>s_suffix</Name><MorphemeId>3SG</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="subS"><MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#;
    let g = std::sync::Arc::new(csharp_port_common::build_morph_grammar(rule, "mrS"));
    let exemplar = &g.entries[csharp_port_common::lex_entry_id(&g, "32").0 as usize];
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![SuppliedRoot {
                entry_id: "pgl_inflect".into(),
                realization_id: "pgl_inflect:sig-v".into(),
                lexical_spelling: "pap".into(),
                gloss: "new verb".into(),
                syn_fs: g.fs_interner.get(exemplar.syn_fs).clone(),
                mpr: exemplar.mpr.clone(),
                stratum: StratumId(0),
                authority: RootAuthority::Supplied,
            }],
        )
        .unwrap(),
    );
    let parsed = Morpher::new_with_overlay(g.clone(), 100_000, overlay.clone()).parse_word("paps");
    let analysis = parsed
        .structured
        .iter()
        .find(|analysis| {
            matches!(
                analysis.provenance,
                AnalysisProvenance::Supplied { ref entry_id } if entry_id == "pgl_inflect"
            )
        })
        .expect("supplied inflection analysis");
    assert!(
        Morpher::new_with_overlay(g.clone(), 100_000, overlay.clone())
            .generate_words_from_analysis(analysis)
            .contains(&"paps".to_string())
    );

    let compiled = std::sync::Arc::new(csharp_port_common::build_grammar_custom_lexicon(
        rule,
        "mrS",
        r#"<LexicalEntry id="compiled-pap" partOfSpeech="posV"><MorphemeId>ROOT</MorphemeId><Allomorphs><Allomorph id="compiled-pap-a"><PhoneticShape>pap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    ));
    let compiled_out = Morpher::new(compiled.clone(), 10_000_000).parse_word("paps");
    let compiled_analysis = &compiled_out.structured[0];
    assert_eq!(
        analysis.root_morpheme_index,
        compiled_analysis.root_morpheme_index
    );
    assert_eq!(
        analysis.morpheme_ids.len(),
        compiled_analysis.morpheme_ids.len()
    );
    assert_eq!(analysis.pos_id, compiled_analysis.pos_id);
    assert_eq!(analysis.syn_fs, compiled_analysis.syn_fs);
    assert_eq!(analysis.mpr, compiled_analysis.mpr);
    assert_eq!(parsed.analyses[0].1, compiled_out.analyses[0].1);
    assert!(Morpher::new(compiled.clone(), 10_000_000)
        .generate_words_from_analysis(compiled_analysis)
        .contains(&"paps".to_string()));
}

#[test]
fn supplied_roots_participate_as_compound_heads_and_non_heads() {
    let rule = r#"<CompoundingRule id="mrC"><Name>rule1</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#;
    let g = std::sync::Arc::new(csharp_port_common::build_morph_grammar(rule, "mrC"));
    let head = &g.entries[csharp_port_common::lex_entry_id(&g, "5").0 as usize];
    let non_head = &g.entries[csharp_port_common::lex_entry_id(&g, "8").0 as usize];
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![
                SuppliedRoot {
                    entry_id: "pgl_head".into(),
                    realization_id: "pgl_head:sig-n".into(),
                    lexical_spelling: "pap".into(),
                    gloss: "head".into(),
                    syn_fs: g.fs_interner.get(head.syn_fs).clone(),
                    mpr: head.mpr.clone(),
                    stratum: StratumId(0),
                    authority: RootAuthority::Supplied,
                },
                SuppliedRoot {
                    entry_id: "pgl_nonhead".into(),
                    realization_id: "pgl_nonhead:sig-n".into(),
                    lexical_spelling: "das".into(),
                    gloss: "non-head".into(),
                    syn_fs: g.fs_interner.get(non_head.syn_fs).clone(),
                    mpr: non_head.mpr.clone(),
                    stratum: StratumId(0),
                    authority: RootAuthority::Supplied,
                },
            ],
        )
        .unwrap(),
    );
    let m = Morpher::new_with_overlay(g.clone(), 100_000, overlay.clone());
    // With ordinary lookup disabled, RootIndex rows come from non-head resolution.
    let guess_only = ParseOptions {
        guess_only: true,
        ..Default::default()
    };
    let (_, non_head_rows) = {
        let stats = m.stats_collector();
        let out = m
            .parse_word_run(
                "papdas",
                &guess_only,
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    assert!(
        non_head_rows
            .iter()
            .any(|row| row.kind == ObjectKind::RootIndex
                && row.counters.attempts > 0
                && row.counters.self_time_ns > 0),
        "non-head root lookup must be counted and timed"
    );
    for phase in [OverlayPhase::Gate, OverlayPhase::Materialize] {
        assert!(
            non_head_rows
                .iter()
                .any(|row| row.kind == ObjectKind::Overlay
                    && row.object_index == phase.index()
                    && row.counters.attempts > 0),
            "a supplied non-head must record overlay {phase:?}"
        );
    }
    assert!(m.parse_word("papdat").structured.iter().any(|a| matches!(
        a.provenance,
        AnalysisProvenance::Supplied { ref entry_id } if entry_id == "pgl_head"
    )));
    let official_head = m.parse_word("pʰutdas");
    let compound = official_head.structured.first().expect("compound analysis");
    assert!(compound
        .morpheme_roots
        .iter()
        .flatten()
        .any(|root| root.entry_id == "pgl_nonhead"));
    assert!(m
        .generate_words_from_analysis(compound)
        .contains(&"pʰutdas".to_string()));

    let supplied_both = m.parse_word("papdas");
    let compound = supplied_both
        .structured
        .iter()
        .find(|a| matches!(a.provenance, AnalysisProvenance::Supplied { .. }))
        .expect("supplied-head compound analysis");
    assert_eq!(compound.morpheme_roots.iter().flatten().count(), 2);
    assert!(m
        .generate_words_from_analysis(compound)
        .contains(&"papdas".to_string()));

    let compiled = std::sync::Arc::new(csharp_port_common::build_grammar_custom_lexicon(
        rule,
        "mrC",
        r#"<LexicalEntry id="compiled-pap" partOfSpeech="posN"><MorphemeId>HEAD</MorphemeId><Allomorphs><Allomorph id="compiled-pap-a"><PhoneticShape>pap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry><LexicalEntry id="compiled-das" partOfSpeech="posN"><MorphemeId>NONHEAD</MorphemeId><Allomorphs><Allomorph id="compiled-das-a"><PhoneticShape>das</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    ));
    let compiled_m = Morpher::new(compiled.clone(), 10_000_000);
    let compiled_out = compiled_m.parse_word("papdas");
    let compiled_analysis = &compiled_out.structured[0];
    assert_eq!(
        compound.root_morpheme_index,
        compiled_analysis.root_morpheme_index
    );
    assert_eq!(
        compound.morpheme_ids.len(),
        compiled_analysis.morpheme_ids.len()
    );
    assert_eq!(compound.pos_id, compiled_analysis.pos_id);
    assert_eq!(compound.syn_fs, compiled_analysis.syn_fs);
    assert_eq!(compound.mpr, compiled_analysis.mpr);
    assert_eq!(supplied_both.analyses[0].1, compiled_out.analyses[0].1);
    assert!(compiled_m
        .generate_words_from_analysis(compiled_analysis)
        .contains(&"papdas".to_string()));
}

#[test]
fn nested_compound_with_supplied_and_official_non_heads_round_trips() {
    let rule = r#"<CompoundingRule id="mrC"><Name>rule1</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#;
    let g = std::sync::Arc::new(csharp_port_common::build_morph_grammar(rule, "mrC"));
    let supplied_model = &g.entries[csharp_port_common::lex_entry_id(&g, "8").0 as usize];
    let official_non_head = &g.entries[csharp_port_common::lex_entry_id(&g, "46").0 as usize];
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![SuppliedRoot {
                entry_id: "pgl_nonhead".into(),
                realization_id: "pgl_nonhead:sig-n".into(),
                lexical_spelling: "das".into(),
                gloss: "supplied non-head".into(),
                syn_fs: g.fs_interner.get(supplied_model.syn_fs).clone(),
                mpr: supplied_model.mpr.clone(),
                stratum: StratumId(0),
                authority: RootAuthority::Supplied,
            }],
        )
        .unwrap(),
    );
    let m = Morpher::new_with_overlay(g.clone(), 100_000, overlay.clone());
    let mut analysis = m
        .parse_word("pʰutdas")
        .structured
        .into_iter()
        .find(|analysis| {
            analysis
                .morpheme_roots
                .iter()
                .flatten()
                .any(|root| root.entry_id == "pgl_nonhead")
        })
        .expect("official-head/supplied-nonhead compound analysis");
    analysis.morpheme_ids.push(official_non_head.morpheme.0);
    analysis.morpheme_roots.push(None);

    // Neither 3-stem word parses back under default max_stem_count=2 / max_apps=1, so generation falls back to Earlier.
    assert!(m.parse_word("pʰutdasbupu").structured.is_empty());
    assert!(m.parse_word("pʰutbupudas").structured.is_empty());
    assert_eq!(
        m.generate_words_from_analysis(&analysis),
        vec!["pʰutbupudas".to_string()]
    );
}

#[test]
fn override_suppresses_official_and_removal_restores_it() {
    let g = std::sync::Arc::new(grammar());
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![supplied(
                "pgl_override",
                "a",
                "replacement",
                RootAuthority::SuppliedOverride {
                    official_entry_id: "official-a".into(),
                },
            )],
        )
        .unwrap(),
    );
    let overridden = Morpher::new_with_overlay(g.clone(), 10_000, overlay.clone()).parse_word("a");
    assert!(overridden
        .structured
        .iter()
        .all(|a| matches!(a.provenance, AnalysisProvenance::SuppliedOverride { .. })));

    let restored = Morpher::new_with_overlay(
        g.clone(),
        10_000,
        std::sync::Arc::new(SuppliedRootOverlay::empty(&g)),
    )
    .parse_word("a");
    assert!(restored
        .structured
        .iter()
        .any(|a| a.provenance == AnalysisProvenance::Grammar));
}

#[test]
fn overlay_root_matches_the_same_root_compiled_into_the_grammar() {
    let base = std::sync::Arc::new(grammar());
    let exemplar = &base.entries[0];
    let overlay = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &base,
            vec![SuppliedRoot {
                entry_id: "pgl_b".into(),
                realization_id: "pgl_b:sig-n".into(),
                lexical_spelling: "b".into(),
                gloss: "compiled-equivalent".into(),
                syn_fs: base.fs_interner.get(exemplar.syn_fs).clone(),
                mpr: exemplar.mpr.clone(),
                stratum: StratumId(0),
                authority: RootAuthority::Supplied,
            }],
        )
        .unwrap(),
    );
    let overlay_out =
        Morpher::new_with_overlay(base.clone(), 10_000, overlay.clone()).parse_word("b");

    let compiled_xml = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-b" partOfSpeech="n"><Gloss>compiled-equivalent</Gloss><Allomorphs><Allomorph id="bo"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    let compiled = std::sync::Arc::new(pg_grammar::load(compiled_xml).unwrap());
    let compiled_out = Morpher::new(compiled.clone(), 1_000_000).parse_word("b");
    assert_eq!(
        overlay_out
            .analyses
            .iter()
            .map(|a| &a.1)
            .collect::<Vec<_>>(),
        compiled_out
            .analyses
            .iter()
            .map(|a| &a.1)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        overlay_out.structured[0].pos_id,
        compiled_out.structured[0].pos_id
    );
}

#[test]
fn has_supplied_roots_is_true_only_for_an_overlay_that_adds_or_hides_a_root() {
    let g = std::sync::Arc::new(grammar());
    assert!(!Morpher::new(g.clone(), 10_000).has_supplied_roots());
    let empty = std::sync::Arc::new(SuppliedRootOverlay::empty(&g));
    assert!(!Morpher::new_with_overlay(g.clone(), 10_000, empty.clone()).has_supplied_roots());
    let added = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![supplied("pgl_a", "b", "added", RootAuthority::Supplied)],
        )
        .unwrap(),
    );
    assert!(Morpher::new_with_overlay(g.clone(), 10_000, added.clone()).has_supplied_roots());
    let hiding = std::sync::Arc::new(
        SuppliedRootOverlay::build(
            &g,
            vec![supplied(
                "pgl_h",
                "b",
                "override",
                RootAuthority::SuppliedOverride {
                    official_entry_id: "official-a".into(),
                },
            )],
        )
        .unwrap(),
    );
    assert!(Morpher::new_with_overlay(g.clone(), 10_000, hiding.clone()).has_supplied_roots());
}

#[test]
fn mpr_wire_is_versioned_canonical_and_accepts_legacy_low_words() {
    use pg_grammar_model::model::MprId;
    let mut root = supplied("pgl_wide", "b", "wide", RootAuthority::Supplied);
    for id in [299, 0, 64, 256, 63] {
        root.mpr.insert(MprId(id));
    }
    let json = serde_json::to_value(&root).unwrap();
    assert_eq!(
        json["mpr"],
        serde_json::json!({"version":1,"ids":[0,63,64,256,299]})
    );
    let decoded: SuppliedRoot = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(decoded, root);
    let mut legacy = json.clone();
    legacy["mpr"] = serde_json::json!(9223372036854775809u64);
    let decoded: SuppliedRoot = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.mpr, MprSet::from_bits(9223372036854775809));
    let mut reordered = json.clone();
    reordered["mpr"] = serde_json::json!({"version":1,"ids":[299,256,64,63,0,299]});
    assert_eq!(
        serde_json::from_value::<SuppliedRoot>(reordered).unwrap(),
        root
    );
    for invalid in [
        serde_json::json!({"version":2,"ids":[299]}),
        serde_json::json!({"version":1,"ids":[4294967296u64]}),
        serde_json::json!({"version":1,"ids":[-1]}),
    ] {
        let mut bad = json.clone();
        bad["mpr"] = invalid;
        assert!(serde_json::from_value::<SuppliedRoot>(bad).is_err());
    }
}

#[test]
fn wide_supplied_root_survives_analysis_wire_and_generation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let exemplar = grammar
        .entries
        .iter()
        .find(|e| e.authored_id == "e299")
        .unwrap();
    let root = SuppliedRoot {
        entry_id: "pgl_wide".into(),
        realization_id: "pgl_wide:299".into(),
        lexical_spelling: "pala".into(),
        gloss: "wide".into(),
        syn_fs: grammar.fs_interner.get(exemplar.syn_fs).clone(),
        mpr: exemplar.mpr.clone(),
        stratum: grammar.morphemes[exemplar.morpheme.0 as usize].stratum,
        authority: RootAuthority::Supplied,
    };
    let overlay = std::sync::Arc::new(SuppliedRootOverlay::build(&grammar, vec![root]).unwrap());
    let morpher = Morpher::new_with_overlay(grammar.clone(), usize::MAX, overlay.clone());
    let parsed = morpher.parse_word("palasaaaaaai");
    assert!(!parsed.capped);
    let analysis = parsed
        .structured
        .iter()
        .find(|a| a.supplied_root.is_some())
        .expect("class299 inflection admitted");
    let json = serde_json::to_value(analysis).unwrap();
    assert_eq!(
        json["suppliedRoot"]["mpr"],
        serde_json::json!({"version":1,"ids":[299]})
    );
    let decoded: pg_parse::WordAnalysis = serde_json::from_value(json).unwrap();
    assert_eq!(
        morpher.generate_words_from_analysis(&decoded),
        vec!["palasaaaaaai"]
    );
    assert!(morpher
        .parse_word("palasi")
        .structured
        .iter()
        .all(|a| a.supplied_root.is_none()));
}

fn wildcard(id: &str) -> SuppliedRoot {
    let mut root = supplied("pgl_wild", "", "", RootAuthority::Supplied);
    root.realization_id = format!("pgl_wild:{id}");
    root
}

fn wildcard_morpher(
    g: &std::sync::Arc<pg_grammar_model::model::Grammar>,
    classes: usize,
    cap: usize,
) -> Morpher {
    let roots = (0..classes).map(|i| wildcard(&format!("sig{i}"))).collect();
    let overlay = SuppliedRootOverlay::empty(g)
        .with_wildcards(g, roots, cap)
        .unwrap();
    Morpher::new_with_overlay(g.clone(), 100_000, std::sync::Arc::new(overlay))
}

#[test]
fn a_wildcards_only_overlay_is_not_empty_and_counts_as_supplied_roots() {
    let g = std::sync::Arc::new(grammar());
    let none = SuppliedRootOverlay::empty(&g)
        .with_wildcards(&g, Vec::new(), 8)
        .unwrap();
    assert!(none.is_empty() && !none.has_wildcards());
    assert!(
        !Morpher::new_with_overlay(g.clone(), 10_000, std::sync::Arc::new(none))
            .has_supplied_roots()
    );
    let wild = SuppliedRootOverlay::empty(&g)
        .with_wildcards(&g, vec![wildcard("sig0")], 8)
        .unwrap();
    assert!(!wild.is_empty() && wild.has_wildcards());
    assert!(
        Morpher::new_with_overlay(g.clone(), 10_000, std::sync::Arc::new(wild))
            .has_supplied_roots()
    );
}

#[test]
fn wildcards_guess_the_whole_unknown_word_once_per_class_and_only_when_asked() {
    let g = std::sync::Arc::new(grammar());
    let morpher = wildcard_morpher(&g, 2, 100);
    // Guessing off: an unknown word stays unparsed, and a known word parses as without wildcards.
    assert!(morpher.parse_word("bb").structured.is_empty());
    let plain = Morpher::new(g.clone(), 100_000);
    assert_eq!(
        morpher.parse_word("a").signature(),
        plain.parse_word("a").signature()
    );
    let out = morpher.parse_word_opts("bb", &ParseOptions::default().with_guess_root(true));
    assert!(out.guessed);
    assert_eq!(out.structured.len(), 2, "one reading per class");
    for analysis in &out.structured {
        assert_eq!(
            analysis.supplied_root.as_ref().unwrap().lexical_spelling,
            "bb"
        );
    }
    let ids: Vec<_> = out
        .structured
        .iter()
        .map(|a| a.supplied_root.as_ref().unwrap().realization_id.clone())
        .collect();
    assert_eq!(
        ids,
        ["pgl_wild:sig0", "pgl_wild:sig1"],
        "classes in the order given"
    );
    assert_eq!(out.wildcard.tried, 2);
    assert_eq!(out.wildcard.not_tried, 0);
}

#[test]
fn a_known_word_is_not_guessed_even_with_wildcards() {
    let g = std::sync::Arc::new(grammar());
    let morpher = wildcard_morpher(&g, 2, 100);
    let out = morpher.parse_word_opts("a", &ParseOptions::default().with_guess_root(true));
    assert!(!out.guessed && !out.structured.is_empty());
    assert_eq!(out.wildcard.tried, 0);
}

#[test]
fn the_synthesis_cap_counts_the_classes_it_left_untried() {
    let g = std::sync::Arc::new(grammar());
    let morpher = wildcard_morpher(&g, 5, 3);
    let out = morpher.parse_word_opts("bb", &ParseOptions::default().with_guess_root(true));
    assert_eq!(out.structured.len(), 3);
    assert_eq!(out.wildcard.tried, 3);
    assert_eq!(out.wildcard.not_tried, 2);
}

#[test]
fn wildcard_roots_are_not_found_by_spelling_and_never_enter_the_root_search() {
    let g = std::sync::Arc::new(grammar());
    let overlay = SuppliedRootOverlay::empty(&g)
        .with_wildcards(&g, vec![wildcard("sig0")], 8)
        .unwrap();
    assert_eq!(overlay.node_count(StratumId(0)), 1);
    let morpher = Morpher::new_with_overlay(g.clone(), 100_000, std::sync::Arc::new(overlay));
    assert!(morpher.parse_word("").structured.is_empty());
    assert!(morpher.parse_word("b").structured.is_empty());
}

/// Suffixes `-b` and `-bb` in one template slot, so `xbb` has two analysis words with one affix each (`xb` and `x`). A `required` slot leaves the bare word without a reading.
fn two_suffix_grammar(required: bool) -> pg_grammar_model::model::Grammar {
    let rule = |id: &str, tag: &str| {
        format!(
            r#"<MorphologicalRule id="{id}"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{tag}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
        )
    };
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="x"><Representations><Representation>x</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="x" /><Segment segment="b" /></SegmentNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S</Name><MorphologicalRuleDefinitions>{}{}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrB mrBB" optional="{}" /></AffixTemplate></AffixTemplates><LexicalEntries><LexicalEntry id="e" partOfSpeech="n"><Gloss>e</Gloss><Allomorphs><Allomorph id="ae"><PhoneticShape>xx</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        rule("mrB", "b"),
        rule("mrBB", "bb"),
        !required,
    );
    pg_grammar::load(&xml).expect("two-suffix grammar loads")
}

/// A guessing parse of `word` over `classes` wildcard classes that settles at `settle` distinct stems.
fn settled_parse(
    g: &std::sync::Arc<pg_grammar_model::model::Grammar>,
    classes: usize,
    settle: usize,
    word: &str,
) -> pg_parse::ParseOutcome {
    guess_settled(&wildcard_morpher(g, classes, 100), word, settle)
}

/// Ranks by morpheme count, the order the stop was first written for.
struct FewestMorphemes;

impl pg_parse::SettleRank for FewestMorphemes {
    fn score(&self, _stem: &str, _realization_id: &str, morphemes: usize) -> f64 {
        morphemes as f64
    }
    fn order(&self, _stem: &str, _realization_id: &str, floor: usize) -> f64 {
        floor as f64
    }
    fn order_bound(&self, floor: usize) -> f64 {
        floor as f64
    }
    fn lower_bound(&self, floor: usize) -> f64 {
        floor as f64
    }
}

fn guess_settled(morpher: &Morpher, word: &str, settle: usize) -> pg_parse::ParseOutcome {
    morpher
        .parse_word_run(
            word,
            &ParseOptions::default().with_guess_root(true),
            &pg_parse::ParseRun::default().settle(settle, &FewestMorphemes),
        )
        .0
}

fn stem_classes(out: &pg_parse::ParseOutcome) -> Vec<(String, String)> {
    let mut found: Vec<_> = out
        .structured
        .iter()
        .filter_map(|a| a.supplied_root.as_ref())
        .map(|r| (r.lexical_spelling.clone(), r.realization_id.clone()))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Tries the classes of every analysis word in the order given, before the second class of any: the order of a rank that prefers the first class.
struct ClassMajor;

impl pg_parse::SettleRank for ClassMajor {
    fn score(&self, _stem: &str, _realization_id: &str, morphemes: usize) -> f64 {
        morphemes as f64
    }
    fn order(&self, _stem: &str, realization_id: &str, floor: usize) -> f64 {
        let class: usize = realization_id
            .rsplit("sig")
            .next()
            .unwrap()
            .parse()
            .unwrap();
        floor as f64 * 100.0 + class as f64
    }
    fn order_bound(&self, floor: usize) -> f64 {
        floor as f64 * 100.0
    }
    fn lower_bound(&self, floor: usize) -> f64 {
        floor as f64
    }
}

fn capped_parse(rank: &dyn pg_parse::SettleRank, cap: usize) -> pg_parse::ParseOutcome {
    let g = std::sync::Arc::new(two_suffix_grammar(true));
    wildcard_morpher(&g, 5, cap)
        .parse_word_run(
            "xbb",
            &ParseOptions::default().with_guess_root(true),
            &pg_parse::ParseRun::default().settle(0, rank),
        )
        .0
}

/// A cap leaves the likeliest pairs tried, not the classes of one analysis word: with the order of the rank, the first class meets both analysis words (`xb` + `-b`, `x` + `-bb`) before the second class meets either; with equal order, the first word's classes come first.
#[test]
fn a_cap_spends_its_tries_in_the_order_of_the_rank_across_analysis_words() {
    let by_class = capped_parse(&ClassMajor, 7);
    assert_eq!(by_class.wildcard.tried, 7);
    assert_eq!(
        stem_classes(&by_class),
        [
            ("x".to_string(), "pgl_wild:sig0".to_string()),
            ("xb".to_string(), "pgl_wild:sig0".to_string())
        ],
        "{:?}",
        by_class.wildcard
    );
    // The bare word (no reading: its slot is required) takes five tries; of fifteen pairs, eight are left.
    assert_eq!(by_class.wildcard.not_tried, 8);
    let by_word = capped_parse(&FewestMorphemes, 7);
    let classes: Vec<_> = stem_classes(&by_word)
        .into_iter()
        .map(|(_, class)| class)
        .collect();
    assert_eq!(classes.len(), 2, "{:?}", by_word.wildcard);
    assert_ne!(classes[0], classes[1], "one word, two classes: {classes:?}");
    // The order is the same on every run.
    assert_eq!(
        stem_classes(&capped_parse(&ClassMajor, 8)),
        stem_classes(&capped_parse(&ClassMajor, 8))
    );
}

/// Two strata: `-b` in the upper one, `-z` in the lower, and an authored pattern `[Any]*` only in the lower one.
fn patterned_two_strata() -> pg_grammar_model::model::Grammar {
    let rule = |id: &str, tag: &str| {
        format!(
            r#"<MorphologicalRule id="{id}"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{tag}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
        )
    };
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="x"><Representations><Representation>x</Representation></Representations></SegmentDefinition><SegmentDefinition id="z"><Representations><Representation>z</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="x" /><Segment segment="z" /><Segment segment="b" /></SegmentNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t" morphologicalRules="mrZ"><Name>Lower</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id="eP" partOfSpeech="n"><Gloss>p</Gloss><Allomorphs><Allomorph id="aP"><PhoneticShape>[Any]*</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum><Stratum characterDefinitionTable="t" morphologicalRules="mrB"><Name>Upper</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id="eL" partOfSpeech="n"><Gloss>l</Gloss><Allomorphs><Allomorph id="aL"><PhoneticShape>xx</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        rule("mrZ", "z"),
        rule("mrB", "b"),
    );
    pg_grammar::load(&xml).expect("patterned two-strata grammar loads")
}

/// An analysis word no wildcard class applies to (the classes are of the upper stratum, the pattern is in the lower one) has no pair to try, and still gets the guesses of the authored pattern.
#[test]
fn an_analysis_word_with_no_class_still_gets_its_authored_guesses() {
    let g = std::sync::Arc::new(patterned_two_strata());
    let roots = (0..2)
        .map(|i| {
            let mut root = wildcard(&format!("sig{i}"));
            root.stratum = StratumId(1);
            root
        })
        .collect();
    let overlay = SuppliedRootOverlay::empty(&g)
        .with_wildcards(&g, roots, 100)
        .unwrap();
    let morpher = Morpher::new_with_overlay(g.clone(), 100_000, std::sync::Arc::new(overlay));
    let out = morpher.parse_word_opts("bzb", &ParseOptions::default().with_guess_root(true));
    let authored = |out: &pg_parse::ParseOutcome| {
        out.structured
            .iter()
            .filter(|a| a.guessed_pattern.is_some())
            .count()
    };
    // The pattern's guesses are what the same parse gives with no wildcards at all.
    let plain = Morpher::new(g.clone(), 100_000)
        .parse_word_opts("bzb", &ParseOptions::default().with_guess_root(true));
    assert!(authored(&plain) > 0);
    assert_eq!(authored(&out), authored(&plain), "{:?}", out.wildcard);
}

struct CutCount(std::cell::Cell<usize>);

impl pg_rules::observations::Recorder for CutCount {
    fn record(&self, decision: pg_rules::observations::Decision<'_>) {
        if matches!(decision, pg_rules::observations::Decision::Cut { .. }) {
            self.0.set(self.0.get() + 1);
        }
    }
}

/// How many paths a guessing parse of `bzb` records as cut when the work cap is `cap`.
fn cuts_at(g: &std::sync::Arc<pg_grammar_model::model::Grammar>, cap: usize) -> usize {
    let morpher = Morpher::new(g.clone(), cap);
    let cuts = CutCount(Default::default());
    let budget = morpher.word_budget();
    morpher.parse_word_run(
        "bzb",
        &ParseOptions::default().with_guess_root(true),
        &pg_parse::ParseRun::default()
            .observer(&cuts)
            .budget(&budget),
    );
    cuts.0.get()
}

/// A synthesis the work cap stops gives up that analysis word, and the search goes on to the next, which records its own cut: the guess path without wildcards keeps the cuts it had.
#[test]
fn a_synthesis_the_work_cap_stops_gives_up_one_analysis_word_not_the_search() {
    let g = std::sync::Arc::new(patterned_two_strata());
    // Caps where the first synthesis is the one stopped: the next analysis word's own cut is recorded too.
    for cap in 76..=78 {
        assert_eq!(cuts_at(&g, cap), 2, "cap {cap}");
    }
    assert_eq!((1..400).map(|cap| cuts_at(&g, cap)).sum::<usize>(), 958);
}

/// A deletion rule drops `a` between `t` and a vowel, so `tip` may hide a root `taip`.
const DELETION: &str = r####"<HermitCrabInput><Language><Name>StemsDeletion</Name>
<PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
<SymbolicFeature id="fC"><Name>cons</Name><Symbols><Symbol id="consP">+</Symbol><Symbol id="consM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="fP"><Name>place</Name><Symbols><Symbol id="plT">t</Symbol><Symbol id="plA">a</Symbol><Symbol id="plI">i</Symbol><Symbol id="plP">p</Symbol></Symbols></SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions><SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fC" symbolValues="consP" /><FeatureValue feature="fP" symbolValues="plT" /></SegmentDefinition><SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fC" symbolValues="consM" /><FeatureValue feature="fP" symbolValues="plA" /></SegmentDefinition><SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations><FeatureValue feature="fC" symbolValues="consM" /><FeatureValue feature="fP" symbolValues="plI" /></SegmentDefinition><SegmentDefinition id="cp"><Representations><Representation>p</Representation><Representation>b</Representation></Representations><FeatureValue feature="fC" symbolValues="consP" /><FeatureValue feature="fP" symbolValues="plP" /></SegmentDefinition></SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bnd"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<FeatureNaturalClass id="ncV"><Name>V</Name><FeatureValue feature="fC" symbolValues="consM" /></FeatureNaturalClass>
<SegmentNaturalClass id="nc_t"><Name>t</Name><Segment segment="ct" /></SegmentNaturalClass>
<SegmentNaturalClass id="nc_i"><Name>i</Name><Segment segment="ci" /></SegmentNaturalClass>
</NaturalClasses>
<PhonologicalRuleDefinitions><PhonologicalRule id="r0" multipleApplicationOrder="leftToRightIterative"><Name>r0</Name><PhoneticInput><PhoneticSequence><Segment segment="ca" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput /><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="nc_t" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="r0"><Name>S0</Name><LexicalEntries><LexicalEntry id="e0" partOfSpeech="n"><Allomorphs><Allomorph id="a0"><PhoneticShape>taai</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RTAAI</MorphemeId></LexicalEntry><LexicalEntry id="e1" partOfSpeech="n"><Allomorphs><Allomorph id="a1"><PhoneticShape>ti</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RTI</MorphemeId></LexicalEntry><LexicalEntry id="e2" partOfSpeech="n"><Allomorphs><Allomorph id="a2"><PhoneticShape>tpi</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RTPI</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata>
</Language></HermitCrabInput>"####;

/// Tries the longest stems first, then the classes in the order given: the stem that keeps a hidden segment before the visible one.
struct LongestFirst;

impl pg_parse::SettleRank for LongestFirst {
    fn score(&self, _stem: &str, _realization_id: &str, morphemes: usize) -> f64 {
        morphemes as f64
    }
    fn order(&self, stem: &str, realization_id: &str, floor: usize) -> f64 {
        let class: usize = realization_id
            .rsplit("sig")
            .next()
            .unwrap()
            .parse()
            .unwrap();
        floor as f64 * 1000.0 + class as f64 - 10.0 * stem.chars().count() as f64
    }
    fn order_bound(&self, floor: usize) -> f64 {
        floor as f64 * 1000.0 - 1000.0
    }
    fn lower_bound(&self, floor: usize) -> f64 {
        floor as f64
    }
}

/// The wildcard stems of a guessing parse of `tip` over `classes` classes at `cap`, with stems that keep a hidden segment tried.
fn hidden_parse(
    rank: &dyn pg_parse::SettleRank,
    classes: usize,
    cap: usize,
) -> pg_parse::ParseOutcome {
    let g = std::sync::Arc::new(pg_grammar::load(DELETION).expect("deletion grammar loads"));
    let roots = (0..classes).map(|i| wildcard(&format!("sig{i}"))).collect();
    let overlay = SuppliedRootOverlay::empty(&g)
        .with_wildcards(&g, roots, cap)
        .unwrap()
        .keeping_hidden_when(|_| true);
    Morpher::new_with_overlay(g, 100_000, std::sync::Arc::new(overlay))
        .parse_word_run(
            "tip",
            &ParseOptions::default().with_guess_root(true),
            &pg_parse::ParseRun::default().settle(0, rank),
        )
        .0
}

/// Stems that keep a hidden segment have a budget of their own (#1405): with the cap at two, two of them are tried and two visible ones, however the order interleaves them.
#[test]
fn the_hidden_stem_budget_is_its_own_under_the_new_order() {
    let out = hidden_parse(&LongestFirst, 3, 2);
    let stems = stem_classes(&out);
    let of = |stem: &str| stems.iter().filter(|(s, _)| s == stem).count();
    assert_eq!(of("taip"), 2, "{stems:?}");
    assert_eq!(of("tip"), 2, "{stems:?}");
    // Visible tries are the ones counted; each stem has one class left.
    assert_eq!(out.wildcard.tried, 2);
    assert_eq!(out.wildcard.not_tried, 2);
}

/// Settles at once (its bound is ten times the floor, its score the morphemes), so the classes of the stem just found are the only ones still tried.
struct SettlesAtOnce;

impl pg_parse::SettleRank for SettlesAtOnce {
    fn score(&self, _stem: &str, _realization_id: &str, morphemes: usize) -> f64 {
        morphemes as f64
    }
    fn order(&self, _stem: &str, realization_id: &str, floor: usize) -> f64 {
        ClassMajor.order(_stem, realization_id, floor)
    }
    fn order_bound(&self, floor: usize) -> f64 {
        floor as f64 * 100.0
    }
    fn lower_bound(&self, floor: usize) -> f64 {
        floor as f64 * 10.0
    }
}

/// Once enough stems are settled, only the other classes of those stems are still tried, and the cap counts them like any try: at the cap the pairs left are counted (the stem's own classes and every lane not yet tried), and below it the stem is offered in all its classes.
#[test]
fn the_cap_counts_the_classes_still_tried_for_a_settled_stem() {
    let g = std::sync::Arc::new(two_suffix_grammar(false));
    let settled = |cap: usize| {
        wildcard_morpher(&g, 5, cap)
            .parse_word_run(
                "xbb",
                &ParseOptions::default().with_guess_root(true),
                &pg_parse::ParseRun::default().settle(1, &SettlesAtOnce),
            )
            .0
    };
    let capped = settled(3);
    assert!(capped.wildcard.settled_early);
    assert_eq!(capped.wildcard.tried, 3);
    // Fifteen pairs (the bare word, `xb` and `x`, five classes each) less the three tried.
    assert_eq!(capped.wildcard.not_tried, 12);
    let whole = settled(5);
    assert!(whole.wildcard.settled_early);
    assert_eq!(whole.wildcard.tried, 5);
    assert_eq!(whole.wildcard.not_tried, 0);
    let classes: Vec<_> = stem_classes(&whole);
    assert_eq!(classes.len(), 5, "{classes:?}");
    assert!(classes.iter().all(|(stem, _)| stem == "xbb"), "{classes:?}");
    // The cap with lanes of later analysis words not yet built counts their pairs too.
    let ahead = capped_parse(&ClassMajor, 3);
    assert_eq!((ahead.wildcard.tried, ahead.wildcard.not_tried), (3, 12));
}

#[test]
fn settling_stops_once_enough_choices_cannot_be_outranked() {
    let g = std::sync::Arc::new(two_suffix_grammar(false));
    // The bare word fills five classes but is one stem, so one settled stem ends the search before any word with an affix is tried.
    let out = settled_parse(&g, 5, 1, "xbb");
    assert!(out.wildcard.settled_early, "{:?}", out.wildcard);
    assert_eq!(out.wildcard.tried, 5);
    assert_eq!(out.wildcard.not_tried, 0);
    assert!(stem_classes(&out).iter().all(|(stem, _)| stem == "xbb"));
    // With no settle count every analysis word is tried.
    let all = settled_parse(&g, 5, 0, "xbb");
    assert!(!all.wildcard.settled_early);
    assert!(all.wildcard.tried > 5, "{:?}", all.wildcard);
}

/// The count is of stems, not (stem, class) pairs (#1256): the bare word in five classes is one choice, so a settle count of two goes on to the stems with an affix.
#[test]
fn settling_counts_a_stem_once_however_many_classes_parse_it() {
    let g = std::sync::Arc::new(two_suffix_grammar(false));
    let out = settled_parse(&g, 5, 2, "xbb");
    let stems: std::collections::BTreeSet<_> = stem_classes(&out)
        .into_iter()
        .map(|(stem, _)| stem)
        .collect();
    assert!(stems.len() >= 2, "{stems:?} {:?}", out.wildcard);
    assert!(stems.contains("xbb"), "{stems:?}");
}

/// Two analysis words share one affix level (`xb` + `-b`, `x` + `-bb`). The best class of the second word must be tried even though the first word alone gives more readings than the settle count: the search stops only between levels.
#[test]
fn settling_tries_every_word_of_an_affix_level() {
    let g = std::sync::Arc::new(two_suffix_grammar(true));
    let out = settled_parse(&g, 5, 3, "xbb");
    let found = stem_classes(&out);
    for stem in ["x", "xb"] {
        assert!(
            found.contains(&(stem.to_string(), "pgl_wild:sig0".to_string())),
            "{stem} in the best class: {found:?}"
        );
    }
    assert!(!out.wildcard.settled_early, "{:?}", out.wildcard);
}

/// In a stems guess parse an authored `[Any]*` pattern spells its stem as typed, as the wildcards do; an ordinary guess parse keeps the first spelling, C#'s rule.
#[test]
fn an_authored_pattern_guess_is_spelled_as_typed_only_in_a_stems_parse() {
    let xml = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation><Representation>á</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="pattern" partOfSpeech="n"><Gloss>guess</Gloss><Allomorphs><Allomorph id="ap"><PhoneticShape>[Any]*</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    let g = std::sync::Arc::new(pg_grammar::load(xml).unwrap());
    let word = "ba\u{e1}".to_string();
    let guess = ParseOptions::default().with_guess_root(true);
    let authored = |out: &pg_parse::ParseOutcome| -> Vec<String> {
        out.structured
            .iter()
            .filter_map(|a| a.guessed_string.clone())
            .collect()
    };
    let plain = Morpher::new(g.clone(), 100_000).parse_word_opts(&word, &guess);
    assert_eq!(authored(&plain), ["baa"], "first spelling");
    let stems = wildcard_morpher(&g, 1, 100).parse_word_opts(&word, &guess);
    assert_eq!(authored(&stems), std::slice::from_ref(&word), "as typed");
    for (stem, _) in stem_classes(&stems) {
        assert_eq!(stem, word, "the wildcard agrees");
    }
}

/// A guessed stem is what the word shows, never the segments a deletion rule may have hidden.
#[test]
fn a_wildcard_stem_leaves_out_segments_a_deletion_rule_may_have_hidden() {
    let g = std::sync::Arc::new(
        pg_grammar::load(include_str!("data/deletion-unapplication/ti-one-rule.xml")).unwrap(),
    );
    let morpher = wildcard_morpher(&g, 1, 100);
    let out = morpher.parse_word_opts("tit", &ParseOptions::default().with_guess_root(true));
    assert!(!out.structured.is_empty(), "the wildcard matches the word");
    for analysis in &out.structured {
        assert_eq!(
            analysis.supplied_root.as_ref().unwrap().lexical_spelling,
            "tit"
        );
    }
}

/// One stratum, unordered, five kinds of rule: `-b` in a required final-template slot, `-c` that applies up to three times, a realizational `-s`, a compounding rule that joins the root `n` after the head, and the entry `xx`. No bare word parses, and no word of the tests below does.
fn level_grammar() -> pg_grammar_model::model::Grammar {
    let affix = |id: &str, tag: &str, extra: &str| {
        format!(
            r#"<MorphologicalRule id="{id}"{extra}><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{tag}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{id}</MorphemeId></MorphologicalRule>"#
        )
    };
    let realizational = r#"<RealizationalRule id="rrS"><Name>s</Name><MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>S</MorphemeId></RealizationalRule>"#;
    let compound = r#"<CompoundingRule id="cr"><Name>cr</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="h" /><CopyFromInput index="n" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#;
    let segments: String = ["x", "b", "c", "s", "n"]
        .iter()
        .map(|c| {
            format!(
                r#"<SegmentDefinition id="{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#
            )
        })
        .collect();
    let class: String = ["x", "b", "c", "s", "n"]
        .iter()
        .map(|c| format!(r#"<Segment segment="{c}" />"#))
        .collect();
    let entry = |id: &str, shape: &str| {
        format!(
            r#"<LexicalEntry id="{id}" partOfSpeech="n"><Gloss>{id}</Gloss><Allomorphs><Allomorph id="a{id}"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#
        )
    };
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name>{class}</SegmentNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrC rrS cr"><Name>S</Name><MorphologicalRuleDefinitions>{}{}{realizational}{compound}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrB" optional="false" /></AffixTemplate></AffixTemplates><LexicalEntries>{}{}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        affix("mrB", "b", ""),
        affix("mrC", "c", r#" multipleApplication="3""#),
        entry("e", "xx"),
        entry("en", "n"),
    );
    pg_grammar::load(&xml).expect("level grammar loads")
}

/// What `stems` would offer from a wildcard parse: the fewest morphemes per (stem, class), then the class order given, then the stem.
fn ranked(out: &pg_parse::ParseOutcome) -> Vec<(usize, String, String)> {
    let mut best: std::collections::BTreeMap<(String, String), usize> = Default::default();
    for a in &out.structured {
        let root = a.supplied_root.as_ref().unwrap();
        let key = (root.lexical_spelling.clone(), root.realization_id.clone());
        let fewest = best.entry(key).or_insert(usize::MAX);
        *fewest = (*fewest).min(a.morpheme_ids.len());
    }
    let mut all: Vec<_> = best
        .into_iter()
        .map(|((stem, class), morphemes)| (morphemes, class, stem))
        .collect();
    all.sort();
    all
}

/// `morpheme_floor` counts distinct rules where a reading counts distinct allomorphs; that is one unit only while no two rules share an allomorph or a morpheme. Pin it on the level grammar: each allomorph has one owning rule, and each affix or realizational rule has its own morpheme.
#[test]
fn no_two_rules_share_an_allomorph_or_a_morpheme() {
    use pg_grammar_model::model::{AllomorphOwner, MRuleId, MorphRuleDef};
    let g = level_grammar();
    let mut morphemes = std::collections::HashSet::new();
    let mut allomorphs = std::collections::HashSet::new();
    for (index, rule) in g.mrules.iter().enumerate() {
        let (morpheme, own) = match rule {
            MorphRuleDef::AffixProcess(r) => {
                (r.morpheme, r.allomorphs.iter().map(|a| a.id).collect())
            }
            MorphRuleDef::Realizational(r) => {
                (r.morpheme, r.allomorphs.iter().map(|a| a.id).collect())
            }
            MorphRuleDef::Compounding(_) => continue,
        };
        assert!(morphemes.insert(morpheme), "rule {index} shares a morpheme");
        let own: Vec<_> = own;
        for id in own {
            assert!(allomorphs.insert(id), "rule {index} shares an allomorph");
            assert!(matches!(
                g.allomorph_owners[id.0 as usize],
                AllomorphOwner::Affix(MRuleId(owner), _) if owner as usize == index
            ));
        }
    }
    assert!(
        morphemes.len() >= 3,
        "the grammar has affix and realizational rules"
    );
}

/// `xcccb` is `x` + `-c` three times + `-b`. The readings `xcc`, `xc` and `x` have three, four and five rule applications and three morphemes each (a reading lists `-c` once), so they tie with the stem as the last word of the ranking: `x` ranks second after `xccc`. Keying on the applications stopped before `xc` and `x` and offered `xcc`.
#[test]
fn settling_counts_morphemes_not_rule_applications() {
    let g = std::sync::Arc::new(level_grammar());
    let all = settled_parse(&g, 1, 0, "xcccb");
    let wanted: Vec<_> = ranked(&all).into_iter().take(2).collect();
    assert_eq!(
        wanted
            .iter()
            .map(|(m, _, s)| (*m, s.as_str()))
            .collect::<Vec<_>>(),
        [(2, "xccc"), (3, "x")]
    );
    let out = settled_parse(&g, 1, 2, "xcccb");
    let got: Vec<_> = ranked(&out).into_iter().take(2).collect();
    assert_eq!(got, wanted, "{:?}", out.wildcard);
}

/// The stop never changes what the first `settle` choices are: over words with repeated, realizational and compounding rules and every choice count, the settled parse ranks the same top choices as the unbounded one.
#[test]
fn settling_offers_the_choices_an_unbounded_parse_ranks_first() {
    let g = std::sync::Arc::new(level_grammar());
    for word in [
        "xcccb", "xccb", "xsb", "xscb", "xcsb", "xcscb", "xnb", "xnsb", "xncb", "xnnb", "xnnsb",
    ] {
        for classes in [1, 3] {
            let all = ranked(&settled_parse(&g, classes, 0, word));
            for settle in 1..=5 {
                let out = settled_parse(&g, classes, settle, word);
                let got = ranked(&out);
                let take = |v: &[(usize, String, String)]| {
                    v.iter().take(settle).cloned().collect::<Vec<_>>()
                };
                assert_eq!(
                    take(&got),
                    take(&all),
                    "{word} classes={classes} settle={settle} {:?}",
                    out.wildcard
                );
            }
        }
    }
}

/// A stem the caller refuses does not count toward the stop: with `xccc` refused, which would settle the one choice wanted at once, the stop waits for a choice that will be offered.
#[test]
fn settling_ignores_stems_the_caller_does_not_offer() {
    let g = std::sync::Arc::new(level_grammar());
    let morpher = |offers: bool| {
        let overlay = SuppliedRootOverlay::empty(&g)
            .with_wildcards(&g, vec![wildcard("sig0")], 100)
            .unwrap();
        let overlay = if offers {
            overlay.offering(|stem| stem != "xccc")
        } else {
            overlay
        };
        Morpher::new_with_overlay(g.clone(), 100_000, std::sync::Arc::new(overlay))
    };
    let counted = guess_settled(&morpher(false), "xcccb", 1);
    assert!(counted.wildcard.settled_early, "{:?}", counted.wildcard);
    let filtered = guess_settled(&morpher(true), "xcccb", 1);
    assert!(
        filtered.wildcard.tried > counted.wildcard.tried,
        "{:?} then {:?}",
        counted.wildcard,
        filtered.wildcard
    );
    let offered: Vec<_> = ranked(&filtered)
        .into_iter()
        .filter(|(_, _, stem)| stem != "xccc")
        .take(1)
        .collect();
    let all: Vec<_> = ranked(&settled_parse(&g, 1, 0, "xcccb"))
        .into_iter()
        .filter(|(_, _, stem)| stem != "xccc")
        .take(1)
        .collect();
    assert_eq!(offered, all);
}

#[test]
fn build_with_overlay_sharing_reuses_rule_cache_with_identical_parses() {
    let g = std::sync::Arc::new(grammar());
    let config = pg_parse::EngineConfig::cli();
    let base = config.build(g.clone());
    let empty = std::sync::Arc::new(SuppliedRootOverlay::empty(&g));
    let shared_empty = config.build_with_overlay_sharing(&base, empty.clone());
    let unshared_empty = config.build_with_overlay(g.clone(), empty);
    assert!(shared_empty.shares_rule_cache_with(&base));
    let outcome_key = |o: pg_parse::ParseOutcome| {
        (
            o.analyses,
            o.structured,
            o.capped,
            o.capture_capped,
            o.word_mem_capped,
            o.invalid_shape,
            o.invalid_shape_position,
            o.work_steps,
            o.timed_out,
            o.guessed,
            o.candidates_generated,
            o.wildcard,
        )
    };
    let semantic_key = |o: pg_parse::ParseOutcome| {
        (
            o.analyses,
            o.structured,
            o.capped,
            o.capture_capped,
            o.word_mem_capped,
            o.invalid_shape,
            o.invalid_shape_position,
            o.timed_out,
            o.guessed,
            o.candidates_generated,
            o.wildcard,
        )
    };
    for word in ["a", "b"] {
        assert_eq!(
            outcome_key(shared_empty.parse_word(word)),
            outcome_key(unshared_empty.parse_word(word))
        );
        assert_eq!(
            semantic_key(shared_empty.parse_word(word)),
            semantic_key(base.parse_word(word))
        );
    }

    let roots = vec![
        supplied("pgl_b", "b", "added", RootAuthority::Supplied),
        supplied(
            "pgl_a_override",
            "a",
            "override",
            RootAuthority::SuppliedOverride {
                official_entry_id: "official-a".into(),
            },
        ),
    ];
    let overlay = std::sync::Arc::new(SuppliedRootOverlay::build(&g, roots).unwrap());
    let shared = config.build_with_overlay_sharing(&base, overlay.clone());
    let unshared = config.build_with_overlay(g.clone(), overlay);
    assert!(shared.shares_rule_cache_with(&base));
    assert!(!unshared.shares_rule_cache_with(&base));
    for word in ["a", "b", "ab"] {
        assert_eq!(
            outcome_key(shared.parse_word(word)),
            outcome_key(unshared.parse_word(word))
        );
    }

    // Mismatched cache switches rebuild instead of silently sharing base's rule cache.
    let alt_cfg =
        pg_parse::EngineConfig::cli().with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_prefilter: false,
                ..pg_parse::engine_config::CacheSwitches::production()
            },
            ..pg_parse::engine_config::EngineSwitches::production()
        });
    let alt_overlay = std::sync::Arc::new(SuppliedRootOverlay::empty(&g));
    let rebuilt = alt_cfg.build_with_overlay_sharing(&base, alt_overlay);
    assert!(!rebuilt.shares_rule_cache_with(&base));
    assert!(rebuilt.matches_rule_cache_switches(&alt_cfg.switches));
    assert_eq!(
        semantic_key(rebuilt.parse_word("a")),
        semantic_key(base.parse_word("a"))
    );
}
