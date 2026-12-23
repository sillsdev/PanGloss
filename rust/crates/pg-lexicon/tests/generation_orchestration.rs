#[path = "support/toy_fixture.rs"]
mod fixture;

use pg_lexicon::{AddRequest, EntryAuthority, SuppliedLexiconRuntime};
use pg_parse::AnalysisProvenance;
use std::sync::Arc;

struct ZeroId;
impl pg_lexicon::IdSource for ZeroId {
    fn next_128(&mut self) -> Result<[u8; 16], pg_lexicon::StructuredError> {
        Ok([0; 16])
    }
}
struct FixedClock;
impl pg_lexicon::Clock for FixedClock {
    fn now(&mut self) -> pg_lexicon::LexicalDate {
        pg_lexicon::LexicalDate::parse("2026-07-22 00:00:00.000").unwrap()
    }
}

fn setup() -> (Arc<pg_grammar::model::Grammar>, SuppliedLexiconRuntime) {
    let grammar = Arc::new(pg_grammar::load(fixture::TOY_XML).unwrap());
    let runtime = SuppliedLexiconRuntime::new(grammar.clone(), fixture::TOY_XML).unwrap();
    (grammar, runtime)
}

/// What one word parses to on the runtime's current revision.
struct Parsed {
    analyses: Vec<(String, String)>,
    structured: Vec<pg_parse::WordAnalysis>,
    capped: bool,
    revision: pg_lexicon::Revision,
}

fn parse(runtime: &SuppliedLexiconRuntime, word: &str) -> Parsed {
    let snapshot = runtime.snapshot();
    let outcome = runtime.morpher(&snapshot).parse_word(word);
    Parsed {
        analyses: outcome.analyses,
        structured: outcome.structured,
        capped: outcome.capped,
        revision: snapshot.revision().clone(),
    }
}

#[test]
fn rich_generation_rejects_forged_supplied_payload() {
    let (_grammar, runtime) = setup();
    let signature = runtime.catalog().signatures()[0].id.clone();
    runtime
        .add(AddRequest {
            stem: "milu".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let outcome = parse(&runtime, "milu");
    let mut supplied = outcome
        .structured
        .into_iter()
        .find(|a| a.supplied_root.is_some())
        .expect("supplied analysis");
    supplied.supplied_root.as_mut().unwrap().lexical_spelling = "panu".into();
    let root_index = supplied.root_morpheme_index as usize;
    supplied.morpheme_roots[root_index] = supplied.supplied_root.clone();
    let error = runtime
        .generate_analysis(pg_lexicon::GenerationRequest {
            revision: outcome.revision,
            analysis: supplied,
        })
        .unwrap_err();
    assert_eq!(error.code, "invalid_supplied_root");
}

fn supplied_generation_request(runtime: &SuppliedLexiconRuntime) -> pg_lexicon::GenerationRequest {
    let signature = runtime.catalog().signatures()[0].id.clone();
    runtime
        .add(AddRequest {
            stem: "milu".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let outcome = parse(runtime, "milu");
    pg_lexicon::GenerationRequest {
        revision: outcome.revision,
        analysis: outcome
            .structured
            .into_iter()
            .find(|a| a.supplied_root.is_some())
            .unwrap(),
    }
}

#[test]
fn rich_generation_preserves_homograph_identities_and_affix_payloads() {
    let (_grammar, runtime) = setup();
    let signature = runtime.catalog().signatures()[0].id.clone();
    for _ in 0..2 {
        runtime
            .add(AddRequest {
                stem: "milu".into(),
                gloss: String::new(),
                signatures: vec![signature.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    let mut regenerated = Vec::new();
    for word in ["milusi", "miluta"] {
        let outcome = parse(&runtime, word);
        for analysis in outcome
            .structured
            .into_iter()
            .filter(|a| a.supplied_root.is_some())
        {
            assert_eq!(analysis.morpheme_ids.len(), 2, "root plus plural affix");
            let request = pg_lexicon::GenerationRequest {
                revision: outcome.revision.clone(),
                analysis: analysis.clone(),
            };
            let json = serde_json::to_value(&request).unwrap();
            for field in [
                "synFs",
                "mpr",
                "morphOccurrences",
                "guessedString",
                "morphemeRoots",
            ] {
                assert!(
                    json["analysis"].get(field).is_some(),
                    "missing full analysis field {field}"
                );
            }
            let roundtrip: pg_lexicon::GenerationRequest = serde_json::from_value(json).unwrap();
            assert_eq!(roundtrip.analysis, analysis);
            let generated = runtime.generate_analysis(roundtrip).unwrap();
            assert_eq!(generated.words, vec![word.to_string()]);
            assert_eq!(generated.analysis, analysis);
            assert_eq!(generated.revision, outcome.revision);
            assert_eq!(
                generated.completion,
                pg_lexicon::GenerationCompletion::NotAssessed
            );
            regenerated.push(generated.analysis.supplied_root.unwrap().realization_id);
        }
    }
    assert_eq!(
        regenerated.len(),
        2,
        "two distinct supplied homographs must regenerate"
    );
    assert_ne!(regenerated[0], regenerated[1]);
}

#[test]
fn rich_generation_rejects_all_changed_canonical_root_fields_before_engine_entry() {
    let (_grammar, runtime) = setup();
    let request = supplied_generation_request(&runtime);
    for field in 0..8 {
        let mut changed = request.clone();
        let root = changed.analysis.supplied_root.as_mut().unwrap();
        match field {
            0 => root.entry_id.push('x'),
            1 => root.realization_id.push('x'),
            2 => root.lexical_spelling = "panu".into(),
            3 => root.gloss = "forged".into(),
            4 => {
                let bit = pg_grammar::model::MprSet::from_bits(1);
                root.mpr = if root.mpr.contains(pg_grammar::model::MprId(0)) {
                    root.mpr.difference(&bit)
                } else {
                    root.mpr.union(&bit)
                };
            }
            5 => root.stratum.0 = u8::MAX,
            6 => {
                root.authority = pg_parse::RootAuthority::SuppliedOverride {
                    official_entry_id: "forged".into(),
                }
            }
            7 => root.syn_fs = Default::default(),
            _ => unreachable!(),
        }
        assert_ne!(
            changed.analysis.supplied_root,
            request.analysis.supplied_root
        );
        let index = changed.analysis.root_morpheme_index as usize;
        changed.analysis.morpheme_roots[index] = changed.analysis.supplied_root.clone();
        let error = runtime.generate_analysis(changed).unwrap_err();
        assert_eq!(error.code, "invalid_supplied_root", "changed field {field}");
    }
}

#[test]
fn rich_generation_rejects_stale_and_removed_roots() {
    let (_grammar, runtime) = setup();
    let mut request = supplied_generation_request(&runtime);
    let entry_id =
        pg_lexicon::EntryId::parse(&request.analysis.supplied_root.as_ref().unwrap().entry_id)
            .unwrap();
    let mut without = runtime.export_document();
    without.entries.retain(|entry| entry.id != entry_id);
    let removed = runtime.import_document(without).unwrap();
    assert_eq!(
        runtime.generate_analysis(request.clone()).unwrap_err().code,
        "revision_conflict"
    );
    request.revision = removed.revision;
    assert_eq!(
        runtime.generate_analysis(request).unwrap_err().code,
        "invalid_supplied_root"
    );
}

#[test]
fn rich_generation_rejects_inconsistent_slots_head_and_provenance() {
    let (_grammar, runtime) = setup();
    let request = supplied_generation_request(&runtime);
    for case in 0..5 {
        let mut changed = request.clone();
        match case {
            0 => changed.analysis.root_morpheme_index = -1,
            1 => {
                changed.analysis.morpheme_roots.clear();
            }
            2 => changed.analysis.supplied_root = None,
            3 => changed.analysis.morpheme_ids[0] = 0,
            4 => changed.analysis.provenance = AnalysisProvenance::Grammar,
            _ => unreachable!(),
        }
        assert_eq!(
            runtime.generate_analysis(changed).unwrap_err().code,
            "invalid_analysis",
            "case {case}"
        );
    }
    let mut missing = request.clone();
    missing.analysis.supplied_root = None;
    missing.analysis.morpheme_roots[0] = None;
    assert_eq!(
        runtime.generate_analysis(missing).unwrap_err().code,
        "invalid_analysis"
    );
    let mut guessed = request;
    guessed.analysis.guessed = true;
    guessed.analysis.provenance = AnalysisProvenance::Guessed;
    assert_eq!(
        runtime.generate_analysis(guessed).unwrap_err().code,
        "unsupported_guessed_generation"
    );
}

#[test]
fn rich_generation_authored_root_control_keeps_existing_generation_semantics() {
    let (grammar, runtime) = setup();
    let outcome = parse(&runtime, "milusi");
    assert!(!outcome.structured.is_empty());
    for analysis in outcome.structured {
        assert_eq!(analysis.provenance, AnalysisProvenance::Grammar);
        let expected = pg_parse::Morpher::new(grammar.clone(), usize::MAX)
            .generate_words_from_analysis(&analysis);
        assert!(!expected.is_empty());
        let generated = runtime
            .generate_analysis(pg_lexicon::GenerationRequest {
                revision: outcome.revision.clone(),
                analysis: analysis.clone(),
            })
            .unwrap();
        assert_eq!(generated.words, expected);
        assert_eq!(generated.analysis, analysis);
    }
}

#[test]
fn rich_generation_rejects_inactive_and_superseded_roots_and_accepts_override() {
    let (_grammar, runtime) = setup();
    let mut request = supplied_generation_request(&runtime);
    let mut document = runtime.export_document();
    document.entries[0].stem = "q".into();
    let reconciled = runtime.import_document(document).unwrap();
    assert_eq!(reconciled.inactive_entries.len(), 1);
    request.revision = reconciled.revision;
    assert_eq!(
        runtime.generate_analysis(request).unwrap_err().code,
        "invalid_supplied_root"
    );

    let base = Arc::new(pg_grammar::load(fixture::TOY_XML).unwrap());
    let unpromoted =
        SuppliedLexiconRuntime::with_sources(base, fixture::TOY_XML, ZeroId, FixedClock).unwrap();
    let mut before_promotion = supplied_generation_request(&unpromoted);
    let official_id = "00000000-0000-0000-0000-000000000000";
    let xml = fixture::TOY_XML.replace("id=\"eHouse\"", &format!("id=\"{official_id}\""));
    let promoted_grammar = Arc::new(pg_grammar::load(&xml).unwrap());
    let promoted =
        SuppliedLexiconRuntime::with_sources(promoted_grammar, &xml, ZeroId, FixedClock).unwrap();
    let added = promoted
        .add(AddRequest {
            stem: "milu".into(),
            gloss: String::new(),
            signatures: vec![promoted.catalog().signatures()[0].id.clone()],
            expected_revision: None,
        })
        .unwrap();
    assert!(matches!(
        added.value.state,
        pg_lexicon::ValidationState::Superseded { .. }
    ));
    before_promotion.revision = added.revision;
    assert_eq!(
        promoted
            .generate_analysis(before_promotion.clone())
            .unwrap_err()
            .code,
        "invalid_supplied_root"
    );
    let mut overridden = promoted.export_document();
    for entry in &mut overridden.entries {
        if entry.id == added.value.id {
            entry.authority = EntryAuthority::SuppliedOverride {
                official_entry_id: official_id.into(),
                note: None,
            };
        }
    }
    let changed = promoted.import_document(overridden).unwrap();
    before_promotion.revision = changed.revision;
    assert_eq!(
        promoted
            .generate_analysis(before_promotion)
            .unwrap_err()
            .code,
        "invalid_supplied_root"
    );
    let fresh = parse(&promoted, "milu");
    let analysis = fresh
        .structured
        .into_iter()
        .find(|a| a.supplied_root.is_some())
        .unwrap();
    assert!(matches!(
        analysis.provenance,
        AnalysisProvenance::SuppliedOverride { .. }
    ));
    let generated = promoted
        .generate_analysis(pg_lexicon::GenerationRequest {
            revision: fresh.revision,
            analysis: analysis.clone(),
        })
        .unwrap();
    assert_eq!(generated.analysis, analysis);
    assert_eq!(generated.words, vec!["milu".to_string()]);
}

#[test]
fn rich_generation_preserves_supplied_compound_non_heads_with_grammar_head() {
    let rule = r#"<CompoundingRule id="mrC"><Name>compound</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#;
    let xml = fixture::TOY_XML
        .replace(
            "morphologicalRules=\"mrPl\"",
            "morphologicalRules=\"mrPl mrC\"",
        )
        .replace(
            "<MorphologicalRuleDefinitions>",
            &format!("<MorphologicalRuleDefinitions>{rule}"),
        );
    let grammar = Arc::new(pg_grammar::load(&xml).unwrap());
    let runtime = SuppliedLexiconRuntime::new(grammar, &xml).unwrap();
    runtime
        .add(AddRequest {
            stem: "panu".into(),
            gloss: String::new(),
            signatures: vec![runtime.catalog().signatures()[0].id.clone()],
            expected_revision: None,
        })
        .unwrap();
    let outcome = parse(&runtime, "milupanu");
    let analysis = outcome
        .structured
        .into_iter()
        .find(|a| {
            a.provenance == AnalysisProvenance::Grammar
                && a.morpheme_roots.iter().any(Option::is_some)
        })
        .expect("grammar-head/supplied-nonhead compound");
    assert_eq!(analysis.supplied_root, None);
    let generated = runtime
        .generate_analysis(pg_lexicon::GenerationRequest {
            revision: outcome.revision,
            analysis: analysis.clone(),
        })
        .unwrap();
    assert_eq!(generated.analysis, analysis);
    assert!(generated.words.contains(&"milupanu".to_string()));
}

fn runtime_with(policy: pg_parse::EngineConfig) -> SuppliedLexiconRuntime {
    let grammar = Arc::new(pg_grammar::load(fixture::TOY_XML).unwrap());
    SuppliedLexiconRuntime::with_policy(grammar, fixture::TOY_XML, policy).unwrap()
}

#[test]
fn without_limits_gives_the_default_analyses_where_the_default_does_not_cap() {
    let default = runtime_with(pg_parse::EngineConfig::browser());
    let unlimited = runtime_with(pg_parse::EngineConfig::without_limits());
    for word in ["milu", "milusi", "kolota", "zzz"] {
        let expected = parse(&default, word);
        let actual = parse(&unlimited, word);
        assert!(!expected.capped, "{word}");
        assert!(!actual.capped, "{word}");
        assert_eq!(actual.analyses, expected.analyses, "{word}");
    }
    assert!(!parse(&unlimited, "milusi").analyses.is_empty());
}

#[test]
fn without_limits_does_not_cap_where_a_small_work_cap_does() {
    let small = runtime_with(pg_parse::EngineConfig {
        work_cap: 1,
        generation_cap: 1,
        ..pg_parse::EngineConfig::browser()
    });
    let unlimited = runtime_with(pg_parse::EngineConfig::without_limits());
    let capped = parse(&small, "milusi");
    assert!(capped.capped);
    let outcome = parse(&unlimited, "milusi");
    assert!(!outcome.capped);
    assert!(!outcome.analyses.is_empty());
}
