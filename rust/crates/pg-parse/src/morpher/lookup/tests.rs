use super::*;
use crate::guess::WildcardGuess;
use crate::{RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use pg_featstruct::FeatureStruct;
use pg_rules::shape_feat::segment_with_features;

fn applicability_grammar() -> Arc<Grammar> {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ApplicabilityProbe</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>T</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>S0</Name>
        <LexicalEntries>
          <LexicalEntry id="grammar-n" partOfSpeech="posN">
            <Gloss>grammar-n</Gloss>
            <Allomorphs><Allomorph id="grammar-n-a"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
          <LexicalEntry id="exemplar-v" partOfSpeech="posV">
            <Gloss>exemplar-v</Gloss>
            <Allomorphs><Allomorph id="exemplar-v-a"><PhoneticShape>c</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t">
        <Name>S1</Name>
        <LexicalEntries />
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    Arc::new(pg_grammar::load(xml).expect("applicability probe grammar loads"))
}

#[test]
fn wildcard_and_supplied_root_of_same_class_are_admitted_for_exact_same_analysis_words() {
    let g = applicability_grammar();
    let noun_entry = g
        .entries
        .iter()
        .find(|e| e.authored_id == "grammar-n")
        .unwrap();
    let verb_entry = g
        .entries
        .iter()
        .find(|e| e.authored_id == "exemplar-v")
        .unwrap();
    let grammar_n_allo = noun_entry.allomorphs[0].id;
    let noun_fs = g.fs_interner.get(noun_entry.syn_fs).clone();
    let verb_fs = g.fs_interner.get(verb_entry.syn_fs).clone();

    let supplied = SuppliedRoot {
        entry_id: "pgl_class".into(),
        realization_id: "pgl_class:n".into(),
        lexical_spelling: "ab".into(),
        gloss: "supplied-n".into(),
        syn_fs: noun_fs.clone(),
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let mut wildcard = supplied.clone();
    wildcard.lexical_spelling.clear();
    let wildcard_data = wildcard.to_data();

    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![supplied]).unwrap());
    let morpher = Morpher::new_with_overlay(g.clone(), 100_000, overlay);

    let table = &g.char_tables[g.strata[0].table.0 as usize];
    let shape = segment_with_features(&g, table, "ab").unwrap();

    let cases = [
        (
            "matching stratum and syn_fs",
            StratumId(0),
            noun_fs.clone(),
            true,
        ),
        (
            "matching stratum and underspecified syn_fs",
            StratumId(0),
            FeatureStruct::EMPTY,
            true,
        ),
        (
            "matching stratum and non-matching syn_fs",
            StratumId(0),
            verb_fs.clone(),
            false,
        ),
        (
            "non-matching stratum and matching syn_fs",
            StratumId(1),
            noun_fs,
            false,
        ),
        (
            "non-matching stratum and non-matching syn_fs",
            StratumId(1),
            verb_fs,
            false,
        ),
    ];

    let search_cache = Mutex::new(crate::root_search_cache::RootSearchCache::new(None));
    let budget = pg_rules::stratum::WordBudget::without_reserve(100_000);
    let _scope = budget.enter();

    for (label, stratum, syn_fs, expected) in cases {
        let mut aw = Word::new(shape.clone(), stratum);
        aw.syn_fs = syn_fs;

        let looked_up = morpher.lexical_lookup_filtered(
            &aw,
            None,
            &NoopSink,
            pg_rules::trace::TraceMode::Off,
            TraceHandle::DUMMY,
            None,
            &search_cache,
            &budget,
        );
        let supplied_admitted = looked_up
            .iter()
            .any(|w| w.root_runtime_id() == Some("pgl_class:n"));
        let grammar_admitted = looked_up
            .iter()
            .any(|w| w.root_allomorph == Some(grammar_n_allo));
        let wildcard_applies = WildcardGuess::applies(&wildcard_data, &aw);
        let guess = WildcardGuess::new(
            &g,
            std::slice::from_ref(&wildcard_data),
            &aw,
            "ab",
            None,
            &NoopSink,
            TraceHandle::DUMMY,
        );
        let wildcard_guess_admitted = guess.lanes() == 1 && guess.lane_remaining(0) == 1;

        assert_eq!(supplied_admitted, expected, "{label}: supplied root");
        assert_eq!(grammar_admitted, expected, "{label}: grammar root");
        assert_eq!(
            wildcard_applies, expected,
            "{label}: WildcardGuess::applies"
        );
        assert_eq!(
            wildcard_guess_admitted, expected,
            "{label}: WildcardGuess::new"
        );
    }
}

fn homophone_grammar() -> Arc<Grammar> {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>EquivRootProbe</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>T</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="k"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="m"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="nc_all">
        <Name>all</Name>
        <Segment segment="a" />
        <Segment segment="b" />
        <Segment segment="k" />
        <Segment segment="m" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mr_pre mr_cmp">
        <Name>S0</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mr_pre" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>ka-</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="mr_pre_1">
                <MorphologicalInput>
                  <PhoneticSequence id="p1">
                    <OptionalSegmentSequence min="1" max="-1">
                      <SimpleContext naturalClass="nc_all" />
                    </OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments>
                  <CopyFromInput index="p1" />
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>ka-</MorphemeId>
          </MorphologicalRule>
          <CompoundingRule id="mr_cmp" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>cmp</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput>
                  <PhoneticSequence id="h1">
                    <OptionalSegmentSequence min="1" max="-1">
                      <SimpleContext naturalClass="nc_all" />
                    </OptionalSegmentSequence>
                  </PhoneticSequence>
                </HeadMorphologicalInput>
                <NonHeadMorphologicalInput>
                  <PhoneticSequence id="n1">
                    <OptionalSegmentSequence min="1" max="-1">
                      <SimpleContext naturalClass="nc_all" />
                    </OptionalSegmentSequence>
                  </PhoneticSequence>
                </NonHeadMorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="h1" />
                  <CopyFromInput index="n1" />
                </MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="hom1" partOfSpeech="posN">
            <Allomorphs><Allomorph id="hom1-a"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>hom1</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="hom2" partOfSpeech="posN">
            <Allomorphs><Allomorph id="hom2-a"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>hom2</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="hom3" partOfSpeech="posN">
            <Allomorphs><Allomorph id="hom3-a"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>hom3</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="hom_v" partOfSpeech="posV">
            <Allomorphs><Allomorph id="hom_v-a"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>hom_v</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t">
        <Name>S1</Name>
        <LexicalEntries />
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    Arc::new(pg_grammar::load(xml).expect("homophone grammar loads"))
}

type ReadingRow = (String, String, Vec<u32>, i32, Option<u32>);

fn reading_multiset(outcome: &crate::ParseOutcome) -> Vec<ReadingRow> {
    let mut rows: Vec<_> = outcome
        .analyses
        .iter()
        .zip(&outcome.structured)
        .map(|((m, s), st)| {
            (
                m.clone(),
                s.clone(),
                st.morpheme_ids.clone(),
                st.root_morpheme_index,
                st.pos_id,
            )
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn equiv_roots_preserve_multiset_and_cut_synthesis_candidates() {
    let g = homophone_grammar();
    let morpher = Morpher::new(g.clone(), 100_000);
    let stats = morpher.stats_collector();

    let hom_ids: Vec<AllomorphId> = ["hom1", "hom2", "hom3"]
        .iter()
        .map(|id| {
            g.entries
                .iter()
                .find(|e| e.authored_id == *id)
                .unwrap()
                .allomorphs[0]
                .id
        })
        .collect();
    let hom_v = g
        .entries
        .iter()
        .find(|e| e.authored_id == "hom_v")
        .unwrap()
        .allomorphs[0]
        .id;
    let facts = morpher.cache.facts();
    assert_eq!(facts.equiv_root_canonical(hom_ids[0]), None);
    assert_eq!(facts.equiv_root_canonical(hom_ids[1]), Some(hom_ids[0]));
    assert_eq!(facts.equiv_root_canonical(hom_ids[2]), Some(hom_ids[0]));
    assert_eq!(facts.equiv_root_canonical(hom_v), None);
    assert_eq!(facts.equiv_root_members(hom_ids[0]), &hom_ids[1..]);

    let opts = crate::morpher::options::ParseOptions {
        morph_spans: true,
        rules_fired: true,
        ..Default::default()
    };
    for word in ["ab", "kab", "abab"] {
        let (merged, merged_reports) =
            morpher.parse_word_run(word, &opts, &crate::morpher::options::ParseRun::default());
        let (unmerged, unmerged_reports) = morpher.parse_word_run(
            word,
            &opts,
            &crate::morpher::options::ParseRun {
                stats: Some(&stats),
                ..Default::default()
            },
        );
        assert_eq!(
            reading_multiset(&merged),
            reading_multiset(&unmerged),
            "multiset parity on {word:?}"
        );
        assert_eq!(merged_reports.spans.len(), merged.structured.len());
        assert_eq!(
            merged_reports.rules_fired.len(),
            unmerged_reports.rules_fired.len()
        );
        assert!(
            merged.candidates_generated < unmerged.candidates_generated,
            "expected fewer candidates on {word:?}: merged={} unmerged={}",
            merged.candidates_generated,
            unmerged.candidates_generated
        );
    }

    // Compounding parity: non-head morphs using the canonical root keep their own morpheme identity.
    let (cmp_merged, _) =
        morpher.parse_word_run("abab", &opts, &crate::morpher::options::ParseRun::default());
    let (cmp_unmerged, _) = morpher.parse_word_run(
        "abab",
        &opts,
        &crate::morpher::options::ParseRun {
            stats: Some(&stats),
            ..Default::default()
        },
    );
    let canon_morpheme = g
        .entries
        .iter()
        .find(|e| e.authored_id == "hom1")
        .unwrap()
        .morpheme
        .0;
    let eq2_morpheme = g
        .entries
        .iter()
        .find(|e| e.authored_id == "hom2")
        .unwrap()
        .morpheme
        .0;
    let cmp_morpheme_sets = |o: &crate::ParseOutcome| {
        let mut v: Vec<Vec<u32>> = o
            .structured
            .iter()
            .filter(|st| st.morpheme_ids.len() == 2)
            .map(|st| st.morpheme_ids.clone())
            .collect();
        v.sort();
        v
    };
    let merged_sets = cmp_morpheme_sets(&cmp_merged);
    assert_eq!(merged_sets, cmp_morpheme_sets(&cmp_unmerged));
    assert!(
        merged_sets
            .iter()
            .any(|ids| ids.contains(&eq2_morpheme) && ids.contains(&canon_morpheme)),
        "expected mixed compound reading with head=hom2 and non-head=hom1: {merged_sets:?}"
    );
}

struct CountingRecorder {
    lookups: std::cell::Cell<usize>,
}

impl pg_rules::observations::Recorder for CountingRecorder {
    fn wants_every_split(&self) -> bool {
        true
    }

    fn record(&self, _decision: pg_rules::observations::Decision<'_>) {}

    fn record_at(&self, _word: &Word, decision: pg_rules::observations::Decision<'_>) {
        if let pg_rules::observations::Decision::LookupCompleted { materialized, .. } = decision {
            self.lookups.set(self.lookups.get() + materialized);
        }
    }

    fn record_terminal(&self, _word: &Word, _decision: pg_rules::observations::Decision<'_>) {}

    fn advance(&self, _parent: Option<TraceHandle>) -> Option<TraceHandle> {
        None
    }

    fn merged(&self, _word: &Word, _canonical: Option<TraceHandle>, _analysis: bool) {}

    fn accepted(&self, _word: &Word, _output: usize, _surface: &str) {}

    fn unobserved_terminal(&self, _word: &Word) {}
}

#[test]
fn equiv_roots_bypass_on_stats_trace_observer_filter_overlay_and_partials() {
    let g = homophone_grammar();
    let morpher = Morpher::new(g.clone(), 100_000);
    let hom_entries: Vec<LexEntryId> = ["hom1", "hom2", "hom3"]
        .iter()
        .map(|id| LexEntryId(g.entries.iter().position(|e| e.authored_id == *id).unwrap() as u32))
        .collect();

    // 1. Stats attributes attempts to all three homophones.
    let stats = morpher.stats_collector();
    let _ = morpher.parse_word_run(
        "ab",
        &crate::morpher::options::ParseOptions::default(),
        &crate::morpher::options::ParseRun {
            stats: Some(&stats),
            ..Default::default()
        },
    );
    let rows = stats.rows();
    for le in &hom_entries {
        assert!(
            rows.iter().any(|r| {
                r.kind == pg_rules::stats::ObjectKind::LexEntry
                    && r.object_index == le.0
                    && r.counters.attempts > 0
            }),
            "stats must record attempts for {le:?}"
        );
    }

    // 2. Tree trace sees all four entries (hom1, hom2, hom3, hom_v) materialized.
    let trace = TreeTraceSink::with_failure_context();
    let (traced, _) = morpher.parse_word_run(
        "ab",
        &crate::morpher::options::ParseOptions::default(),
        &crate::morpher::options::ParseRun {
            sink: Some(crate::morpher::options::RunSink::Trace(&trace)),
            ..Default::default()
        },
    );
    assert_eq!(traced.analyses.len(), 4);
    assert_eq!(traced.candidates_generated, 4);
    let mut trace_nodes = Vec::new();
    super::trace::collect_trace_nodes(&trace, trace.root().unwrap(), &mut trace_nodes);
    assert_eq!(
        trace_nodes
            .iter()
            .filter(|n| n.type_ == TraceType::LexicalLookup)
            .count(),
        2
    );
    assert_eq!(
        trace_nodes
            .iter()
            .filter(|n| n.type_ == TraceType::LexicalLookup)
            .filter_map(|n| n.lookup_result.as_ref().map(|r| r.match_count))
            .sum::<usize>(),
        4
    );

    // 3. Observer sees all four materialized lookups and keeps plain work steps.
    let ordinary = morpher.parse_word("ab");
    let recorder = CountingRecorder {
        lookups: std::cell::Cell::new(0),
    };
    let (observed, _) = morpher.parse_word_run(
        "ab",
        &crate::morpher::options::ParseOptions::default(),
        &crate::morpher::options::ParseRun {
            sink: Some(crate::morpher::options::RunSink::Observer(&recorder)),
            ..Default::default()
        },
    );
    assert_eq!(observed.analyses.len(), 4);
    assert_eq!(recorder.lookups.get(), 4);
    assert_eq!(observed.work_steps, ordinary.work_steps);

    // At a work cap equal to the merged parse's cost, plain and observed both finish identically.
    let tight = Morpher::new(g.clone(), ordinary.work_steps);
    let plain_tight = tight.parse_word("ab");
    let tight_recorder = CountingRecorder {
        lookups: std::cell::Cell::new(0),
    };
    let (observed_tight, _) = tight.parse_word_run(
        "ab",
        &crate::morpher::options::ParseOptions::default(),
        &crate::morpher::options::ParseRun {
            sink: Some(crate::morpher::options::RunSink::Observer(&tight_recorder)),
            ..Default::default()
        },
    );
    assert_eq!(plain_tight.capped, observed_tight.capped);
    assert_eq!(
        reading_multiset(&observed_tight),
        reading_multiset(&plain_tight)
    );
    assert_eq!(observed_tight.work_steps, plain_tight.work_steps);
    assert_eq!(tight_recorder.lookups.get(), 4);

    // 4. lex_entry_filter selecting only a non-canonical homophone returns that reading.
    let only_hom2 = hom_entries[1];
    let filter = |le: LexEntryId| le == only_hom2;
    let (filtered, _) = morpher.parse_word_run(
        "ab",
        &crate::morpher::options::ParseOptions::default(),
        &crate::morpher::options::ParseRun {
            lex_entry_filter: Some(&filter),
            ..Default::default()
        },
    );
    assert_eq!(filtered.structured.len(), 1);
    assert_eq!(
        filtered.structured[0].morpheme_ids,
        vec![g.entries[only_hom2.0 as usize].morpheme.0]
    );

    // 5. Overlay overriding only the canonical homophone still returns hom2, hom3, and the override.
    let noun_fs = g
        .fs_interner
        .get(g.entries[hom_entries[0].0 as usize].syn_fs)
        .clone();
    let override_root = SuppliedRoot {
        entry_id: "hom1_override".into(),
        realization_id: "hom1_override:n".into(),
        lexical_spelling: "ab".into(),
        gloss: "override".into(),
        syn_fs: noun_fs,
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority: RootAuthority::SuppliedOverride {
            official_entry_id: "hom1".into(),
        },
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![override_root]).unwrap());
    let overlay_morpher = Morpher::new_with_overlay(g.clone(), 100_000, overlay);
    let suppressed = overlay_morpher.parse_word("ab");
    let morpheme_ids: Vec<u32> = suppressed
        .structured
        .iter()
        .map(|s| s.morpheme_ids[0])
        .collect();
    assert_eq!(morpheme_ids.len(), 4);
    assert!(morpheme_ids.contains(&g.entries[hom_entries[1].0 as usize].morpheme.0));
    assert!(morpheme_ids.contains(&g.entries[hom_entries[2].0 as usize].morpheme.0));
    assert!(!morpheme_ids.contains(&g.entries[hom_entries[0].0 as usize].morpheme.0));
    assert!(suppressed.structured.iter().any(|s| s
        .supplied_root
        .as_ref()
        .is_some_and(|r| r.entry_id == "hom1_override")));

    // 6. Partials keep merging so work steps and candidate counts match ordinary parses.
    let partial_opts = crate::morpher::options::ParseOptions {
        partials: 3,
        ..Default::default()
    };
    let (partial_out, _) = morpher.parse_word_run(
        "ab",
        &partial_opts,
        &crate::morpher::options::ParseRun::default(),
    );
    assert_eq!(
        reading_multiset(&partial_out),
        reading_multiset(&ordinary),
        "partials multiset parity"
    );
    assert_eq!(partial_out.work_steps, ordinary.work_steps);
    assert_eq!(
        partial_out.candidates_generated,
        ordinary.candidates_generated
    );
}
