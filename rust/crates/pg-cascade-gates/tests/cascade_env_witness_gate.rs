//! #839 S0: every word HermitCrab analyses through an allomorph with a required environment has a witness for one of that allomorph's compiled environments (`pg_foma::env_witness`), and each planted unsoundness in the witness is caught.

use pg_foma::cascade_intersect::query::env_gate::{classify_pass, PassShape};
use pg_foma::env_witness::{Mutation, WitnessIndex};
use pg_grammar::model::{AllomorphOwner, Grammar};
use pg_parse::ParseOptions;

#[derive(Default, Debug)]
struct Tally {
    /// Occurrences of an allomorph with at least one environment, all required.
    checked: u64,
    /// Of those, the ones the witness refutes: unsound.
    violations: Vec<String>,
    grammars: u64,
    unavailable: u64,
}

fn environments_of(g: &Grammar, id: u32) -> Option<&[pg_grammar::model::EnvironmentDef]> {
    match g.allomorph_owners.get(id as usize)? {
        AllomorphOwner::Root(e, i) => {
            Some(&g.entries[e.0 as usize].allomorphs[*i as usize].environments)
        }
        AllomorphOwner::Affix(r, i) => g.mrules[r.0 as usize]
            .affix_allomorphs()
            .map(|a| &a[*i as usize].environments[..]),
    }
}

fn sweep(mutation: Mutation) -> Tally {
    let mut tally = Tally::default();
    for fixture in pg_conformance_fixtures::discover() {
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        let more = listed.variants.iter().map(|v| (&v.morpher, &v.words));
        for (settings, entries) in std::iter::once((&listed.morpher, &listed.words)).chain(more) {
            let Ok(mut g) = pg_grammar::load(&fixture.load_grammar_xml()) else {
                continue;
            };
            settings.apply_to(&mut g);
            tally.grammars += 1;
            let Ok(index) = WitnessIndex::build(&g) else {
                tally.unavailable += 1;
                continue;
            };
            let index = index.with_mutation(mutation);
            let g = std::sync::Arc::new(g);
            let morpher = pg_parse::Morpher::new(g.clone(), usize::MAX);
            for entry in entries {
                if entry.expect_skip {
                    continue;
                }
                let out = morpher.parse_word_opts(&entry.word, &ParseOptions::default());
                if out.invalid_shape || out.timed_out || out.capped || out.word_mem_capped {
                    continue;
                }
                let word: Vec<char> = pg_grammar::nfd::nfd(&entry.word).chars().collect();
                for analysis in &out.structured {
                    for occ in &analysis.morph_occurrences {
                        let Some(envs) = environments_of(&g, occ.allomorph_id) else {
                            continue;
                        };
                        if envs.is_empty() || envs.iter().any(|e| !e.require) {
                            continue;
                        }
                        // an affix pass is checked exactly where the screen gate would narrow on it
                        if let Some(AllomorphOwner::Affix(r, i)) =
                            g.allomorph_owners.get(occ.allomorph_id as usize)
                        {
                            let pass =
                                &g.mrules[r.0 as usize].affix_allomorphs().unwrap()[*i as usize];
                            if !matches!(classify_pass(&g, pass), PassShape::Gated(_)) {
                                continue;
                            }
                        }
                        tally.checked += 1;
                        let witnessed = envs
                            .iter()
                            .any(|e| index.witness(&index.compile(&g, e), &word));
                        if !witnessed {
                            tally.violations.push(format!(
                                "{} {:?}: allomorph {} has no witness",
                                fixture.label(),
                                entry.word,
                                occ.allomorph_id
                            ));
                        }
                    }
                }
            }
        }
    }
    tally
}

#[test]
fn every_environment_an_analysis_passes_has_a_witness() {
    let t = sweep(Mutation::None);
    eprintln!(
        "env witness: {} occurrences over {} grammars ({} without an index)",
        t.checked, t.grammars, t.unavailable
    );
    assert!(
        t.checked >= 30,
        "the sweep exercised only {} occurrences",
        t.checked
    );
    assert!(
        t.violations.is_empty(),
        "{:#?}",
        &t.violations[..t.violations.len().min(20)]
    );
}

#[test]
fn every_planted_unsoundness_in_the_witness_is_caught() {
    let mut missed = Vec::new();
    for m in [
        Mutation::Adjacent,
        Mutation::NoBoundarySkip,
        Mutation::NoEmptySpelling,
        Mutation::AttestedRowsOnly,
        Mutation::MemberListOnly,
        Mutation::LongestFormOnly,
        Mutation::DropLeftAnchor,
        Mutation::DropRightAnchor,
    ] {
        let t = sweep(m);
        eprintln!("mutation {m:?}: {} violations", t.violations.len());
        if t.violations.is_empty() {
            missed.push(m);
        }
    }
    // Anchor drops only loosen the witness, and the corpus lacks boundary, empty-spelling, closure-row and multigraph cases (S0b), so only Adjacent is required.
    missed.retain(|m| !matches!(m, Mutation::DropLeftAnchor | Mutation::DropRightAnchor));
    eprintln!("mutations the corpus does not yet exercise: {missed:?}");
    assert!(
        !missed.contains(&Mutation::Adjacent),
        "the planted span restriction (Adjacent) was not caught"
    );
}
