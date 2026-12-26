//! Readings of words built on a supplied root.

use std::sync::Arc;

use super::*;
use crate::{Morpher, ParseOptions, ParseRun, RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use pg_grammar_model::model::{AllomorphOwner, MorphRuleDef, MorphemeOwner};

const PREFIX: &str = "a0000000-0000-4000-8000-000000000001";
const SUFFIX: &str = "a0000000-0000-4000-8000-000000000002";
const AROUND: &str = "a0000000-0000-4000-8000-000000000003";
const INFIX: &str = "a0000000-0000-4000-8000-000000000004";
const OFFICIAL: &str = "b0000000-0000-4000-8000-000000000001";
const OFFICIAL_FORM: &str = "c0000000-0000-4000-8000-000000000001";

fn stem(id: &str) -> String {
    format!(
        r#"<PhoneticSequence id="{id}"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence>"#
    )
}

fn insert(shape: &str) -> String {
    format!(r#"<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>"#)
}

fn affix(id: &str, input: &str, output: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="pos" outputPartOfSpeech="pos"><MorphemeId>{id}</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="{id}-sub"><MorphologicalInput>{input}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
    )
}

fn rule(id: &str) -> String {
    let copy = r#"<CopyFromInput index="stem" />"#;
    match id {
        PREFIX => affix(id, &stem("stem"), &format!("{}{copy}", insert("c+"))),
        SUFFIX => affix(id, &stem("stem"), &format!("{copy}{}", insert("+b"))),
        AROUND => affix(
            id,
            &stem("stem"),
            &format!("{}{copy}{}", insert("d+"), insert("+d")),
        ),
        INFIX => affix(
            id,
            &format!(
                r#"<PhoneticSequence id="head"><SimpleContext naturalClass="any" /></PhoneticSequence>{}"#,
                stem("tail")
            ),
            &format!(
                r#"<CopyFromInput index="head" />{}<CopyFromInput index="tail" />"#,
                insert("b")
            ),
        ),
        compound => format!(
            r#"<CompoundingRule id="{compound}"><Name>compound</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="head" /><CopyFromInput index="nonHead" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
            stem("head"),
            stem("nonHead")
        ),
    }
}

fn form_guid(rule: &str, slot: usize) -> String {
    format!("d{slot}{}", &rule[2..])
}

/// One official root `aa` and the named rules, each carrying the source ids a FieldWorks compile gives.
fn affixed(rules: &[&str]) -> Grammar {
    let segments: String = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|c| format!(r#"<SegmentDefinition id="{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#))
        .collect();
    let class: String = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|c| format!(r#"<Segment segment="{c}" />"#))
        .collect();
    let definitions: String = rules.iter().map(|id| rule(id)).collect();
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>SuppliedProjection</Name><PartsOfSpeech><PartOfSpeech id="pos"><Name>POS</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="table"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="plus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="any"><Name>Any</Name>{class}</SegmentNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="table" morphologicalRuleOrder="unordered" morphologicalRules="{ids}"><Name>S</Name><MorphologicalRuleDefinitions>{definitions}</MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id="{OFFICIAL}" partOfSpeech="pos"><MorphemeId>{OFFICIAL}</MorphemeId><Allomorphs><Allomorph id="root-a"><PhoneticShape>aa</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        ids = rules.join(" ")
    );
    let mut grammar = pg_grammar::load(&xml).expect("supplied projection grammar loads");
    for morpheme in &mut grammar.morphemes {
        morpheme.source_msa_guid = Some(morpheme.xml_key.clone());
    }
    for (allomorph, owner) in grammar.allomorph_owners.iter().copied().enumerate() {
        let source = &mut grammar.allomorph_sources[allomorph];
        source.form_guids = match owner {
            AllomorphOwner::Root(_, _) => vec![Some(OFFICIAL_FORM.to_string())],
            AllomorphOwner::Affix(id, _) => {
                let MorphRuleDef::AffixProcess(def) = &grammar.mrules[id.0 as usize] else {
                    panic!("fixture affix allomorphs belong to affix rules")
                };
                let key = &grammar.morphemes[def.morpheme.0 as usize].xml_key;
                if key == INFIX {
                    source.placement = SourceMorphPlacement::InsertBeforeLast;
                }
                let slots = if key == AROUND { 2 } else { 1 };
                (0..slots).map(|slot| Some(form_guid(key, slot))).collect()
            }
        };
    }
    grammar
}

fn supplied(grammar: &Grammar, id: &str, spelling: &str) -> SuppliedRoot {
    let model = &grammar.entries[0];
    SuppliedRoot {
        entry_id: id.into(),
        realization_id: format!("{id}:sig0"),
        lexical_spelling: spelling.into(),
        gloss: String::new(),
        syn_fs: grammar.fs_interner.get(model.syn_fs).clone(),
        mpr: model.mpr.clone(),
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    }
}

fn parse(grammar: &Arc<Grammar>, roots: Vec<SuppliedRoot>, word: &str) -> Vec<WordAnalysis> {
    let overlay = SuppliedRootOverlay::build(grammar, roots).expect("supplied roots index");
    Morpher::new_with_overlay(grammar.clone(), usize::MAX, Arc::new(overlay))
        .parse_word(word)
        .structured
}

/// One morph as `(form, supplied entry)`.
type Slot = (Option<String>, Option<String>);

fn slots(grammar: &Grammar, analysis: &WordAnalysis) -> Vec<Slot> {
    project_parse_analysis(analysis, grammar)
        .expect("the reading projects")
        .morphs
        .into_iter()
        .map(|morph| {
            assert_eq!(morph.msa.is_none(), morph.supplied_entry.is_some());
            (morph.form, morph.supplied_entry)
        })
        .collect()
}

fn form(rule: &str, slot: usize) -> Slot {
    (Some(form_guid(rule, slot)), None)
}

fn root(id: &str) -> Slot {
    (None, Some(id.to_string()))
}

#[test]
fn affixes_on_a_supplied_root_keep_their_ids_and_order() {
    let cases: [(&[&str], &str, Vec<Slot>); 6] = [
        (&[PREFIX], "cee", vec![form(PREFIX, 0), root("pgl_e")]),
        (&[SUFFIX], "eeb", vec![root("pgl_e"), form(SUFFIX, 0)]),
        (
            &[AROUND],
            "deed",
            vec![form(AROUND, 0), root("pgl_e"), form(AROUND, 1)],
        ),
        // The infix splits the root's records; it is placed before the one root morph.
        (&[INFIX], "ebe", vec![form(INFIX, 0), root("pgl_e")]),
        (
            &[PREFIX, INFIX],
            "cebe",
            vec![form(PREFIX, 0), form(INFIX, 0), root("pgl_e")],
        ),
        (
            &[PREFIX, SUFFIX],
            "ceeb",
            vec![form(PREFIX, 0), root("pgl_e"), form(SUFFIX, 0)],
        ),
    ];
    for (rules, word, expected) in cases {
        let grammar = Arc::new(affixed(rules));
        let analyses = parse(&grammar, vec![supplied(&grammar, "pgl_e", "ee")], word);
        assert!(!analyses.is_empty(), "{word} parses");
        for analysis in &analyses {
            assert_eq!(slots(&grammar, analysis), expected, "{word}");
        }
        // The same word on the official root has the same order.
        let official: String = word.replacen('e', "a", 2);
        let expected_official: Vec<Slot> = expected
            .into_iter()
            .map(|slot| match slot.1 {
                Some(_) => (Some(OFFICIAL_FORM.to_string()), None),
                None => slot,
            })
            .collect();
        let analyses = parse(&grammar, Vec::new(), &official);
        assert!(!analyses.is_empty(), "{official} parses");
        for analysis in &analyses {
            assert_eq!(slots(&grammar, analysis), expected_official, "{official}");
        }
    }
}

#[test]
fn affixes_on_a_supplied_root_span_their_own_letters() {
    let cases: [SpanCase; 6] = [
        (&[PREFIX], "cee", &[&["c"], &["ee"]]),
        (&[SUFFIX], "eeb", &[&["ee"], &["b"]]),
        (&[AROUND], "deed", &[&["d"], &["ee"], &["d"]]),
        (&[INFIX], "ebe", &[&["b"], &["e", "e"]]),
        (&[PREFIX, INFIX], "cebe", &[&["c"], &["b"], &["e", "e"]]),
        (&[PREFIX, SUFFIX], "ceeb", &[&["c"], &["ee"], &["b"]]),
    ];
    for (rules, word, expected) in cases {
        let grammar = Arc::new(affixed(rules));
        let readings = span_texts(&grammar, vec![supplied(&grammar, "pgl_e", "ee")], word);
        assert!(!readings.is_empty(), "{word} parses");
        for reading in readings {
            assert_eq!(reading, expected, "{word}");
        }
    }
}

#[test]
fn one_spelling_gives_the_grammar_reading_and_the_supplied_reading() {
    let grammar = Arc::new(affixed(&[SUFFIX]));
    let mut readings: Vec<Vec<Slot>> =
        parse(&grammar, vec![supplied(&grammar, "pgl_a", "aa")], "aab")
            .iter()
            .map(|analysis| slots(&grammar, analysis))
            .collect();
    readings.sort();
    assert_eq!(
        readings,
        vec![
            vec![root("pgl_a"), form(SUFFIX, 0)],
            vec![(Some(OFFICIAL_FORM.to_string()), None), form(SUFFIX, 0)],
        ]
    );
}

#[test]
fn two_signatures_of_one_entry_each_name_the_entry() {
    let grammar = Arc::new(affixed(&[SUFFIX]));
    let first = supplied(&grammar, "pgl_e", "ee");
    let mut second = first.clone();
    second.realization_id = "pgl_e:sig1".into();
    second.syn_fs = FeatureStruct::EMPTY;
    let analyses = parse(&grammar, vec![first, second], "ee");
    assert_eq!(analyses.len(), 2);
    for analysis in &analyses {
        assert_eq!(slots(&grammar, analysis), vec![root("pgl_e")]);
    }
}

#[test]
fn an_override_names_the_official_entry_only_when_the_grammar_owns_its_identity() {
    let overriding = |grammar: &Grammar| {
        let mut root = supplied(grammar, "pgl_e", "ee");
        root.authority = RootAuthority::SuppliedOverride {
            official_entry_id: OFFICIAL.into(),
        };
        root
    };
    let project = |grammar: Grammar| {
        let grammar = Arc::new(grammar);
        let analyses = parse(&grammar, vec![overriding(&grammar)], "eeb");
        let morphs = project_parse_analysis(&analyses[0], &grammar)
            .expect("the override reading projects")
            .morphs;
        (
            morphs[0].supplied_entry.clone(),
            morphs[0].overrides_entry.clone(),
        )
    };
    assert_eq!(project(affixed(&[SUFFIX])), (Some("pgl_e".into()), None));
    let mut grammar = affixed(&[SUFFIX]);
    let morpheme = grammar.entries[0].morpheme.0 as usize;
    grammar.morphemes[morpheme].owner = Some(MorphemeOwner {
        entry_guid: OFFICIAL.into(),
        keys_by_infl_type: false,
    });
    assert_eq!(
        project(grammar),
        (Some("pgl_e".into()), Some(OFFICIAL.into()))
    );
}

#[test]
fn a_compound_names_each_root_by_its_own_identity() {
    const COMPOUND: &str = "compound";
    let grammar = Arc::new(affixed(&[COMPOUND]));
    let official: Slot = (Some(OFFICIAL_FORM.to_string()), None);
    for (roots, word, expected) in [
        (
            vec![("pgl_e", "ee")],
            "eeaa",
            vec![root("pgl_e"), official.clone()],
        ),
        (
            vec![("pgl_e", "ee")],
            "aaee",
            vec![official.clone(), root("pgl_e")],
        ),
        (
            vec![("pgl_e", "ee"), ("pgl_c", "cc")],
            "eecc",
            vec![root("pgl_e"), root("pgl_c")],
        ),
        // One root used twice is one morph.
        (vec![("pgl_e", "ee")], "eeee", vec![root("pgl_e")]),
    ] {
        let roots = roots
            .into_iter()
            .map(|(id, spelling)| supplied(&grammar, id, spelling))
            .collect();
        let analyses = parse(&grammar, roots, word);
        assert!(!analyses.is_empty(), "{word} parses");
        for analysis in &analyses {
            assert_eq!(slots(&grammar, analysis), expected, "{word}");
        }
    }
    // A grammar root used twice is one morph too.
    let analyses = parse(&grammar, Vec::new(), "aaaa");
    assert!(!analyses.is_empty(), "aaaa parses");
    for analysis in &analyses {
        assert_eq!(slots(&grammar, analysis), vec![official.clone()]);
    }
}

/// One reading's span texts, one list per morph.
type MorphTexts = Vec<Vec<String>>;

/// Rules, word and each morph's span texts.
type SpanCase = (
    &'static [&'static str],
    &'static str,
    &'static [&'static [&'static str]],
);

fn span_texts(grammar: &Arc<Grammar>, roots: Vec<SuppliedRoot>, word: &str) -> Vec<MorphTexts> {
    let overlay = SuppliedRootOverlay::build(grammar, roots).expect("supplied roots index");
    let options = ParseOptions::default().with_morph_spans(true);
    let (_, reports) = Morpher::new_with_overlay(grammar.clone(), usize::MAX, Arc::new(overlay))
        .parse_word_run(word, &options, &ParseRun::default());
    reports
        .spans
        .into_iter()
        .map(|reading| {
            let reading = reading.expect("the reading has spans");
            reading
                .spans
                .morphemes
                .iter()
                .map(|morph| {
                    morph
                        .spans
                        .as_ref()
                        .expect("the morph has a span")
                        .iter()
                        .map(|run| {
                            let (start, end) = run.offsets.expect("the run has offsets");
                            reading.surface[start..end].to_string()
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

#[test]
fn several_supplied_roots_with_a_split_record_stay_unavailable() {
    let grammar = affixed(&[SUFFIX]);
    let record = |order| MorphOccurrence {
        allomorph_id: u32::MAX,
        morpheme_id: u32::MAX,
        order,
        application: None,
        subsumed: None,
    };
    let mut two = analysis(vec![record(0), record(1), record(2)], None);
    two.morpheme_ids = vec![u32::MAX, u32::MAX];
    two.morpheme_roots = vec![
        Some(supplied(&grammar, "pgl_e", "ee")),
        Some(supplied(&grammar, "pgl_c", "cc")),
    ];
    assert_eq!(
        project_parse_analysis(&two, &grammar),
        Err(ParseProjectionError::AmbiguousSuppliedRoot)
    );
    // A runtime record with neither a supplied payload nor a guessed pattern keeps its old answer.
    two.morpheme_roots = vec![None, None];
    assert_eq!(
        project_parse_analysis(&two, &grammar),
        Err(ParseProjectionError::UnsupportedRuntimeRoot)
    );
}
