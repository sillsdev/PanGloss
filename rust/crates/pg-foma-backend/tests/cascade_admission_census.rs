//! Real-grammar census: refusals by construct and template shape, read from `CASCADE_ADMISSION_GRAMMARS`.

use std::collections::BTreeMap;

use pg_foma::cascade_intersect::check_all;
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};

/// What a grammar's templates look like, as counts.
#[derive(Default, Debug)]
struct TemplateCensus {
    templates: usize,
    slots: usize,
    optional_slots: usize,
    required_slots: usize,
    multi_rule_slots: usize,
    final_templates: usize,
    realizational_in_slots: usize,
    /// Rules that are in a template slot and in no stratum rule list.
    slot_only_rules: usize,
    /// Of those, rules with at least one interior allomorph (the `interior in slot only` of KC-0a).
    slot_only_interior_rules: usize,
}

fn census(g: &Grammar) -> TemplateCensus {
    let mut c = TemplateCensus::default();
    let listed: std::collections::BTreeSet<MRuleId> = g
        .strata
        .iter()
        .flat_map(|s| s.mrules.iter().copied())
        .collect();
    let mut slot_rules = std::collections::BTreeSet::new();
    for stratum in &g.strata {
        for &tid in &stratum.templates {
            let t = &g.templates[tid.0 as usize];
            c.templates += 1;
            c.final_templates += usize::from(t.is_final);
            for slot in &t.slots {
                c.slots += 1;
                c.optional_slots += usize::from(slot.optional);
                c.required_slots += usize::from(!slot.optional);
                c.multi_rule_slots += usize::from(slot.rules.len() > 1);
                for &r in &slot.rules {
                    slot_rules.insert(r);
                    c.realizational_in_slots += usize::from(matches!(
                        g.mrules[r.0 as usize],
                        MorphRuleDef::Realizational(_)
                    ));
                }
            }
        }
    }
    for r in slot_rules.difference(&listed) {
        c.slot_only_rules += 1;
        let rule = &g.mrules[r.0 as usize];
        let interior = rule.affix_allomorphs().is_some_and(|a| {
            a.iter().any(|x| {
                matches!(
                    pg_foma::cascade_intersect::zone::classify(x),
                    pg_foma::cascade_intersect::zone::AlloShape::Interior(_)
                )
            })
        });
        c.slot_only_interior_rules += usize::from(interior);
    }
    c
}

#[test]
fn real_grammar_admission_census() {
    let Ok(paths) = std::env::var("CASCADE_ADMISSION_GRAMMARS") else {
        return;
    };
    let mut report = String::new();
    for path in paths.split(':').filter(|p| !p.is_empty()) {
        let xml = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let g = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{path}: {e}"));
        let refusals = check_all(&g, false);
        let mut by_construct: BTreeMap<&str, usize> = BTreeMap::new();
        for r in &refusals {
            *by_construct.entry(r.construct).or_default() += 1;
        }
        report.push_str(&format!(
            "CENSUS {path}\n  refusals {}: {by_construct:?}\n  always_enforce_final_templates {}\n  {:?}\n",
            refusals.len(),
            g.always_enforce_final_templates,
            census(&g)
        ));
        for r in &refusals {
            report.push_str(&format!("    {}\n", r.text()));
        }
    }
    match std::env::var("CASCADE_ADMISSION_REPORT") {
        Ok(out) => std::fs::write(out, report).expect("report written"),
        Err(_) => println!("{report}"),
    }
}
