use std::collections::BTreeMap;
use std::sync::Arc;

use pg_cascade::screen::ScreenCaps;
use pg_cascade::QueryCaps;
use pg_foma::cascade_intersect::query::{QueryObject, QuerySpec};
use pg_grammar::model::Grammar;

use super::query_run::set_skip_magg_for_test;
use super::{ScreenSession, Word};

const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");

/// Grammar with roots, affixes, a compounding rule `cr0`, and phonological rule `pr0` (`b -> t`).
const MAGG_GRAMMAR: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MaggTest</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="f0"><Name>f0</Name><Symbols><Symbol id="f0P">+</Symbol><Symbol id="f0M">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="f1"><Name>f1</Name><Symbols><Symbol id="f1P">+</Symbol><Symbol id="f1M">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="f2"><Name>f2</Name><Symbols><Symbol id="f2P">+</Symbol><Symbol id="f2M">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="f3"><Name>f3</Name><Symbols><Symbol id="f3P">+</Symbol><Symbol id="f3M">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="f4"><Name>f4</Name><Symbols><Symbol id="f4P">+</Symbol><Symbol id="f4M">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="f5"><Name>f5</Name><Symbols><Symbol id="f5P">+</Symbol><Symbol id="f5M">-</Symbol></Symbols></SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t1">
      <Name>t1</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f0" symbolValues="f0P" /><FeatureValue feature="f1" symbolValues="f1M" /><FeatureValue feature="f2" symbolValues="f2M" /><FeatureValue feature="f3" symbolValues="f3M" /><FeatureValue feature="f4" symbolValues="f4M" /><FeatureValue feature="f5" symbolValues="f5M" /></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /><FeatureValue feature="f1" symbolValues="f1P" /><FeatureValue feature="f2" symbolValues="f2M" /><FeatureValue feature="f3" symbolValues="f3M" /><FeatureValue feature="f4" symbolValues="f4M" /><FeatureValue feature="f5" symbolValues="f5M" /></SegmentDefinition>
        <SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /><FeatureValue feature="f1" symbolValues="f1M" /><FeatureValue feature="f2" symbolValues="f2P" /><FeatureValue feature="f3" symbolValues="f3M" /><FeatureValue feature="f4" symbolValues="f4M" /><FeatureValue feature="f5" symbolValues="f5M" /></SegmentDefinition>
        <SegmentDefinition id="cs"><Representations><Representation>s</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /><FeatureValue feature="f1" symbolValues="f1M" /><FeatureValue feature="f2" symbolValues="f2M" /><FeatureValue feature="f3" symbolValues="f3P" /><FeatureValue feature="f4" symbolValues="f4M" /><FeatureValue feature="f5" symbolValues="f5M" /></SegmentDefinition>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /><FeatureValue feature="f1" symbolValues="f1M" /><FeatureValue feature="f2" symbolValues="f2M" /><FeatureValue feature="f3" symbolValues="f3M" /><FeatureValue feature="f4" symbolValues="f4P" /><FeatureValue feature="f5" symbolValues="f5M" /></SegmentDefinition>
        <SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /><FeatureValue feature="f1" symbolValues="f1M" /><FeatureValue feature="f2" symbolValues="f2M" /><FeatureValue feature="f3" symbolValues="f3M" /><FeatureValue feature="f4" symbolValues="f4M" /><FeatureValue feature="f5" symbolValues="f5P" /></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="pr0">
        <Name>bToT</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="cb" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><Segment segment="ct" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t1" phonologicalRules="pr0" morphologicalRuleOrder="unordered" morphologicalRules="cr0">
        <Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mr0" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" multipleApplication="1">
            <Name>mr0</Name>
            <MorphologicalSubrules><MorphologicalSubrule id="mr0s0">
              <MorphologicalInput><PhoneticSequence id="mr0in0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="mr0in0" /><InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
            <MorphemeId>Mmr0</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="mr1" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" multipleApplication="1">
            <Name>mr1</Name>
            <MorphologicalSubrules><MorphologicalSubrule id="mr1s0">
              <MorphologicalInput><PhoneticSequence id="mr1in0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="mr1in0" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
            <MorphemeId>Mmr1</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="mr2" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" multipleApplication="1">
            <Name>mr2</Name>
            <MorphologicalSubrules><MorphologicalSubrule id="mr2s0">
              <MorphologicalInput><PhoneticSequence id="mr2in0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="mr2in0" /><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
            <MorphemeId>Mmr2</MorphemeId>
          </MorphologicalRule>
          <CompoundingRule id="cr0" blockable="false" headPartsOfSpeech="posV" nonHeadPartsOfSpeech="posN">
            <Name>cr0</Name>
            <CompoundingSubrules><CompoundingSubrule>
              <HeadMorphologicalInput><PhoneticSequence id="cr0h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
              <NonHeadMorphologicalInput><PhoneticSequence id="cr0nh"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="cr0h" /><CopyFromInput index="cr0nh" /></MorphologicalOutput>
            </CompoundingSubrule></CompoundingSubrules>
          </CompoundingRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate final="true">
            <Name>t0</Name>
            <Slot optional="true" morphologicalRules="mr0"><Name>s0</Name></Slot>
            <Slot optional="true" morphologicalRules="mr1"><Name>s1</Name></Slot>
            <Slot optional="true" morphologicalRules="mr2"><Name>s2</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posV"><Allomorphs><Allomorph id="le1a0"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle1</MorphemeId></LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="posV"><Allomorphs><Allomorph id="le2a0"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle2</MorphemeId></LexicalEntry>
          <LexicalEntry id="le3" partOfSpeech="posV"><Allomorphs><Allomorph id="le3a0"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle3</MorphemeId></LexicalEntry>
          <LexicalEntry id="le4" partOfSpeech="posN"><Allomorphs><Allomorph id="le4a0"><PhoneticShape>ma</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle4</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

fn grammar(xml: &str) -> Grammar {
    pg_grammar::load(xml).expect("fixture grammar loads")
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

fn obj(kind: &str, id: Option<&str>, may_be_absent: bool) -> QuerySpec {
    QuerySpec {
        name: id.unwrap_or(kind).to_string(),
        objects: vec![QueryObject {
            kind: kind.to_string(),
            id: id.map(str::to_string),
            may_be_absent,
        }],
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

/// Runs each query alone (bypassing `M_agg`) and compares every per-word verdict, row field, and query summary field against the `M_agg` multi-query run.
fn assert_matches_single_query_baseline(
    session: &ScreenSession,
    list: &[Word],
    specs: &[QuerySpec],
    threads: usize,
) -> serde_json::Value {
    let (batch_rows, batch_queries, batch_refused, batch_whole) =
        run_batch(session, list, specs, threads);

    let mut per_row_uses: Vec<Vec<String>> = vec![Vec::new(); list.len()];
    let mut per_row_reasons: Vec<BTreeMap<String, String>> = vec![BTreeMap::new(); list.len()];
    let mut single_refused = 0usize;
    let mut single_whole = false;
    let mut expected_outcomes: Vec<String> = Vec::new();

    for spec in specs {
        let (rows, queries, refused, whole) =
            run_batch(session, list, std::slice::from_ref(spec), 1);
        single_refused += refused;
        single_whole |= whole;
        let q_summary = &queries[&spec.name];
        let mut batch_q = batch_queries[&spec.name].clone();
        let mut single_q = q_summary.clone();
        for q in [&mut batch_q, &mut single_q] {
            let map = q.as_object_mut().unwrap();
            map.remove("screen");
            map.remove("carrierLayers");
            if let Some(exp) = map.get_mut("expands").and_then(|v| v.as_object_mut()) {
                exp.remove("layers");
            }
        }
        assert_eq!(batch_q, single_q, "summary mismatch for {}", spec.name);

        if expected_outcomes.is_empty() {
            for r in &rows {
                expected_outcomes.push(r["outcome"].as_str().unwrap().to_string());
            }
        }

        for (i, r) in rows.iter().enumerate() {
            if let Some(uses) = r.get("uses").and_then(|v| v.as_array()) {
                for u in uses {
                    per_row_uses[i].push(u.as_str().unwrap().to_string());
                }
            }
            if let Some(qr) = r.get("queryReasons").and_then(|v| v.as_object()) {
                if let Some(code) = qr.get(&spec.name).and_then(|v| v.as_str()) {
                    per_row_reasons[i].insert(spec.name.clone(), code.to_string());
                }
            }
        }
    }

    assert_eq!(batch_refused, single_refused);
    assert_eq!(batch_whole, single_whole);

    for (i, batch_row) in batch_rows.iter().enumerate() {
        let batch_uses: Vec<String> = batch_row
            .get("uses")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(batch_uses, per_row_uses[i], "row {i} uses: {batch_row}");

        let batch_qr: BTreeMap<String, String> = batch_row
            .get("queryReasons")
            .and_then(|v| v.as_object())
            .map(|obj| {
                obj.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            batch_qr, per_row_reasons[i],
            "row {i} queryReasons: {batch_row}"
        );

        let expected_affected = if expected_outcomes[i] == "no" {
            "no"
        } else if !per_row_uses[i].is_empty() {
            "maybe"
        } else if !per_row_reasons[i].is_empty() || single_refused > 0 {
            "undecided"
        } else {
            "no"
        };
        assert_eq!(
            batch_row["affected"].as_str(),
            Some(expected_affected),
            "row {i} affected: {batch_row}"
        );
    }

    batch_queries
}

#[test]
fn magg_matches_single_query_baseline_across_mixed_queries_and_words() {
    let session = ScreenSession::build(Arc::new(grammar(MAGG_GRAMMAR)));
    assert!(session.refusal().is_none(), "{:?}", session.refusal());

    let specs = vec![
        obj("root", Some("le1"), false),
        obj("root", Some("le2"), false),
        obj("root", Some("le3"), false),
        obj("root", Some("le4"), false),
        obj("affix", Some("mr0"), false),
        obj("affix", Some("mr1"), false),
        obj("affix", Some("mr2"), false),
        // Skip-track query: must remain outside M_agg and still mark plain-no `ba`.
        obj("phon-rule", Some("pr0"), false),
        // HeadSplit query: `cr0` runs on restricted stack, `le2` joins M_agg on full stack.
        QuerySpec {
            name: "cr0_and_le2".to_string(),
            objects: vec![
                QueryObject {
                    kind: "compound-rule".to_string(),
                    id: Some("cr0".to_string()),
                    may_be_absent: false,
                },
                QueryObject {
                    kind: "root".to_string(),
                    id: Some("le2".to_string()),
                    may_be_absent: false,
                },
            ],
        },
        // Absent query (`Cell::No` for all words).
        obj("root", Some("absent_root"), true),
        // Refused query (`mark.unknown-id`).
        obj("root", Some("missing_root"), false),
    ];

    let list = words(&[
        "ta",   // le1, le3+pr0
        "tak",  // le1+mr0, le3+pr0+mr0
        "tas",  // le1+mr1
        "tam",  // le1+mr2
        "ka",   // le2
        "kak",  // le2+mr0
        "tama", // cr0(le1, le4)
        "ba",   // plain-no, pr0 skip-track maybe
        "zzz",  // plain-no
        "ta!",  // shape.invalid
    ]);

    let summary = assert_matches_single_query_baseline(&session, &list, &specs, 1);
    assert_eq!(
        summary["pr0"]["counts"]["maybe"], 6,
        "ta, tak, tas, tam, tama, ba"
    );
    assert_eq!(summary["cr0_and_le2"]["headRoots"]["status"], "restricted");
    assert!(summary["cr0_and_le2"]["counts"]["maybe"].as_u64().unwrap() >= 3);
}

fn run_batch_no_magg(
    session: &ScreenSession,
    list: &[Word],
    specs: &[QuerySpec],
    threads: usize,
) -> (Vec<serde_json::Value>, serde_json::Value, usize, bool) {
    set_skip_magg_for_test(true);
    let out = run_batch(session, list, specs, threads);
    set_skip_magg_for_test(false);
    out
}

fn strip_screen(mut queries: serde_json::Value) -> serde_json::Value {
    for obj in queries.as_object_mut().unwrap().values_mut() {
        obj.as_object_mut().unwrap().remove("screen");
    }
    queries
}

#[test]
fn magg_skips_phase2_on_no_words_and_skips_builds_on_zero_survivors() {
    let base_xml = STAGE_GRAMMAR.replace(
        "<LexicalEntry id=\"le1\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"le1a0\"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle1</MorphemeId></LexicalEntry>",
        "<LexicalEntry id=\"le1\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"le1a0\"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle1</MorphemeId></LexicalEntry><LexicalEntry id=\"le2\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"le2a0\"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle2</MorphemeId></LexicalEntry>",
    );
    let session = ScreenSession::build(Arc::new(grammar(&base_xml)));
    assert!(session.refusal().is_none());

    let specs = vec![
        obj("root", Some("le1"), false),
        obj("affix", Some("mr0"), false),
        obj("affix", Some("mr1"), false),
        obj("affix", Some("mr2"), false),
        QuerySpec {
            name: "le1_or_mr0".to_string(),
            objects: vec![
                QueryObject {
                    kind: "root".to_string(),
                    id: Some("le1".to_string()),
                    may_be_absent: false,
                },
                QueryObject {
                    kind: "affix".to_string(),
                    id: Some("mr0".to_string()),
                    may_be_absent: false,
                },
            ],
        },
    ];

    // Part A: zero survivors (`ka` is plain-yes, `zzz` is plain-no) skips Phase 2 builds.
    let zero_words = words(&["ka", "ka", "zzz"]);
    let (_, no_magg_q, _, _) = run_batch_no_magg(&session, &zero_words, &specs, 1);
    for spec in &specs {
        let q = &no_magg_q[&spec.name];
        assert!(q["carrierLayers"].as_u64().unwrap() > 0, "{q}");
        assert!(q["screen"]["tableBytes"].as_u64().unwrap() > 0, "{q}");
    }
    assert!(no_magg_q["mr2"]["screen"]["preimages"].as_u64().unwrap() > 0);
    let zero_summary = assert_matches_single_query_baseline(&session, &zero_words, &specs, 1);
    for spec in &specs {
        let q = &zero_summary[&spec.name];
        assert_eq!(
            q["counts"],
            serde_json::json!({"maybe": 0, "no": 3, "undecided": 0})
        );
        assert_eq!(
            q["carrierLayers"], 0,
            "zero survivors must skip Phase 2 build for {}",
            spec.name
        );
        assert_eq!(q["screen"]["preimages"], 0);
        assert_eq!(q["screen"]["tableBytes"], 0);
    }

    // Part B: 1 matching word (`tak`) + 20 non-matching (`ka`); Phase 2 must skip the 20 `ka` words.
    let mut partial = vec!["tak"];
    partial.extend(std::iter::repeat_n("ka", 20));
    let partial_words = words(&partial);
    let (_, no_magg_partial, _, _) = run_batch_no_magg(&session, &partial_words, &specs, 1);
    let no_magg_preimages = no_magg_partial["mr2"]["screen"]["preimages"]
        .as_u64()
        .unwrap();
    let partial_summary = assert_matches_single_query_baseline(&session, &partial_words, &specs, 1);
    let magg_preimages = partial_summary["mr2"]["screen"]["preimages"]
        .as_u64()
        .unwrap();
    assert!(
        magg_preimages > 0 && magg_preimages * 5 < no_magg_preimages,
        "M_agg should skip the 20 non-matching words: no_magg={no_magg_preimages}, magg={magg_preimages}"
    );
}

#[test]
fn magg_build_refusal_falls_back_cleanly_with_identical_verdicts() {
    let g = Arc::new(grammar(STAGE_GRAMMAR));
    let specs = vec![
        obj("root", Some("le1"), false),
        obj("affix", Some("mr0"), false),
        obj("affix", Some("mr1"), false),
        obj("affix", Some("mr2"), false),
    ];
    let union_spec = vec![QuerySpec {
        name: "union".to_string(),
        objects: specs.iter().flat_map(|s| s.objects.clone()).collect(),
    }];
    let probe = words(&["ta", "tak", "tas", "tam", "taksm", "zzz"]);

    // Measure max tableBytes among the 4 individual members inside the shared QuerySet.
    let unbounded = ScreenSession::build(Arc::clone(&g));
    let (_, no_magg_q, _, _) = run_batch_no_magg(&unbounded, &probe, &specs, 1);
    let max_member_bytes = specs
        .iter()
        .map(|s| no_magg_q[&s.name]["screen"]["tableBytes"].as_u64().unwrap())
        .max()
        .unwrap();

    // Cap `total_table_bytes` so each individual query fits while unioned M_agg exceeds it and falls back.
    let tight_caps = QueryCaps {
        total_table_bytes: max_member_bytes,
        ..QueryCaps::default()
    };
    let tight_session = ScreenSession::build_capped(g, ScreenCaps::default(), tight_caps);
    let (_, union_q, _, _) = run_batch(&tight_session, &probe, &union_spec, 1);
    assert!(
        union_q["union"]["undecidedByReason"]["budget.screen-bytes"]
            .as_u64()
            .is_some_and(|n| n > 0),
        "control: unioned M_agg must be refused under tight cap: {union_q}"
    );

    let (magg_rows, magg_q, magg_ref, magg_whole) = run_batch(&tight_session, &probe, &specs, 1);
    let (plain_rows, plain_q, plain_ref, plain_whole) =
        run_batch_no_magg(&tight_session, &probe, &specs, 1);
    assert_eq!(magg_rows, plain_rows);
    assert_eq!(magg_q, plain_q);
    assert_eq!(magg_ref, plain_ref);
    assert_eq!(magg_whole, plain_whole);
    for spec in &specs {
        let q = &magg_q[&spec.name];
        assert_eq!(q["status"], "followed", "{q}");
        assert!(q["carrierLayers"].as_u64().unwrap() > 0, "{q}");
    }
}

#[test]
fn magg_undecided_word_is_attributed_in_phase2_never_no() {
    let g = Arc::new(grammar(MAGG_GRAMMAR));
    let specs = vec![
        obj("root", Some("le1"), false),
        obj("root", Some("le2"), false),
        obj("affix", Some("mr0"), false),
        obj("affix", Some("mr1"), false),
        obj("affix", Some("mr2"), false),
    ];
    let union_spec = vec![QuerySpec {
        name: "union".to_string(),
        objects: specs.iter().flat_map(|s| s.objects.clone()).collect(),
    }];
    let probe = words(&["tak", "ka", "tas", "zzz"]);

    // Step cap `1` forces M_agg to return `Undecided`; Phase 2 must still attribute surviving words.
    let caps = QueryCaps {
        screen: ScreenCaps {
            max_steps: 1,
            ..ScreenCaps::default()
        },
        ..QueryCaps::default()
    };
    let session = ScreenSession::build_capped(Arc::clone(&g), ScreenCaps::default(), caps);
    let (magg_rows, magg_q, _, _) = run_batch(&session, &probe, &specs, 1);
    let (plain_rows, plain_q, _, _) = run_batch_no_magg(&session, &probe, &specs, 1);
    assert_eq!(magg_rows, plain_rows);
    assert_eq!(strip_screen(magg_q.clone()), strip_screen(plain_q));
    assert_eq!(magg_rows[0]["outcome"], "yes", "plain screen is uncapped");
    assert_eq!(magg_rows[0]["affected"], "undecided");
    assert_eq!(magg_q["le1"]["counts"]["no"], 1, "only plain-no zzz is no");
    assert_eq!(magg_q["le1"]["counts"]["undecided"], 3);

    // Sweep step caps: verify M_agg ON matches M_agg OFF and observe M_agg Undecided attributed cleanly.
    let mut saw_magg_undecided_attributed = false;
    for max_steps in (10u64..=200).step_by(5) {
        let mid_caps = QueryCaps {
            screen: ScreenCaps {
                max_steps,
                ..ScreenCaps::default()
            },
            ..QueryCaps::default()
        };
        let mid_session =
            ScreenSession::build_capped(Arc::clone(&g), ScreenCaps::default(), mid_caps);
        let (rows_on, q_on, _, _) = run_batch(&mid_session, &probe, &specs, 1);
        let (rows_off, q_off, _, _) = run_batch_no_magg(&mid_session, &probe, &specs, 1);
        assert_eq!(rows_on, rows_off, "max_steps={max_steps}");
        assert_eq!(
            strip_screen(q_on.clone()),
            strip_screen(q_off),
            "max_steps={max_steps}"
        );
        let (_, union_q, _, _) = run_batch(&mid_session, &probe, &union_spec, 1);
        if union_q["union"]["counts"]["undecided"].as_u64().unwrap() > 0
            && rows_on[0]["affected"] == "maybe"
        {
            saw_magg_undecided_attributed = true;
        }
    }
    assert!(
        saw_magg_undecided_attributed,
        "expected a step cap where unioned M_agg hit Undecided while Phase 2 still attributed Maybe"
    );
}

#[test]
fn magg_multi_thread_and_interrupt_stay_deterministic_and_sound() {
    let session = ScreenSession::build(Arc::new(grammar(MAGG_GRAMMAR)));
    let specs = vec![
        obj("root", Some("le1"), false),
        obj("root", Some("le2"), false),
        obj("affix", Some("mr0"), false),
        obj("affix", Some("mr1"), false),
        obj("affix", Some("mr2"), false),
        obj("phon-rule", Some("pr0"), false),
        obj("root", Some("missing"), false),
    ];
    let pool = ["ta", "tak", "tas", "tam", "ka", "kak", "ba", "zzz", "ta!"];
    let list: Vec<Word> = (0..600)
        .map(|index| Word {
            index,
            wordform: pool[(index * 7 + index / 5) % pool.len()].to_string(),
            count: 1,
        })
        .collect();

    let one = run_batch(&session, &list, &specs, 1);
    for threads in [2, 4, 8] {
        assert_eq!(
            run_batch(&session, &list, &specs, threads),
            one,
            "{threads} threads"
        );
    }

    // Interrupt sweep across M_agg and Phase 2: unfinished queries are refused and never say `no`.
    for asks in 0..40 {
        let counter = std::sync::atomic::AtomicUsize::new(0);
        let interrupt = pg_cascade::Interrupt::from_poll(move || {
            (counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= asks)
                .then_some(pg_cascade::InterruptReason::Cancelled)
        });
        let mut rows = 0usize;
        let run = session
            .run_until(
                &list,
                &specs,
                2,
                None,
                &interrupt,
                |_| false,
                |_| {
                    rows += 1;
                    Ok(())
                },
            )
            .unwrap();
        if run.stopped {
            assert_eq!(rows, 0, "asks={asks}");
            assert!(run.whole_corpus, "asks={asks}");
            let queries = run.queries.unwrap();
            for q in queries.as_object().unwrap().values() {
                if q["code"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("stopped."))
                {
                    assert_eq!(q["status"], "refused");
                    assert_eq!(q["counts"]["no"], 0, "stopped query must never say no");
                    assert_eq!(q["counts"]["maybe"], 0);
                }
            }
        }
    }
}
