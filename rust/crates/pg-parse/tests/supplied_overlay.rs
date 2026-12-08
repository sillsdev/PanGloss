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
    let mut guess_only = ParseOptions::default();
    guess_only.guess_only = true;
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
