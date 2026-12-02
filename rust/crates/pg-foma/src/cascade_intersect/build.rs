//! Compiles a grammar to layers and checks the accounting (plan 3.1, 7 row W5).
//!
//! Layer list: `Lex | zone of stratum 0 | … | zone of the last stratum | Repr`. `Spell` is the
//! identity here (see [`super::spell`]). The build ends with the **accounting check**: every
//! root allomorph, every allomorph of every placed affix or realizational rule, every template
//! slot and every stratum is mapped to a layer, or the rule is named unreached; a part with no
//! layer fails the build (mutations C23, C46).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pg_foma_runtime::cascade::analyzer::CascadeLayers;
use pg_foma_runtime::cascade::BuildMeter;
use pg_foma_runtime::cascade::{Layer, LayerScratch, NfaLayer, TagKind};
use pg_grammar::chardef::CharDefKind;
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef, MorphRuleOrder};

use super::compound::classify_subrule;
use super::lex::{build_lex, non_head_lexicon};
use super::phon;
use super::refusal::{check, BuildError, MAX_LAYERS};
use super::repr::build_repr;
use super::spell::{spell_table, Spelling};
use super::zone::{build_zone, classify, AlloShape, Alt, NhBlock, Position, ZoneKind};

/// What was mapped to a layer, for the accounting check and the report.
#[derive(Clone, Debug, Default)]
pub struct Accounting {
    pub root_allomorphs: BTreeSet<(u32, usize)>,
    pub placed_allomorphs: BTreeSet<(MRuleId, usize)>,
    pub unreached_rules: BTreeSet<MRuleId>,
    pub slots: BTreeSet<(usize, usize)>,
    /// Rules whose tag appears on some arc of a built zone layer.
    pub emitted_rules: BTreeSet<MRuleId>,
    pub zones: BTreeSet<usize>,
    /// Grammar indices of the rewrite rules that have a layer.
    pub placed_prules: BTreeSet<usize>,
    pub placed_subrules: usize,
    /// Phonology layers that needed the identity widening.
    pub wrapped_phonology: usize,
    pub layers: usize,
    /// Tokens whose only spelling is epsilon.
    pub epsilon_only_tokens: usize,
}

fn rule_alts(g: &Grammar, id: MRuleId, units: &Arc<[u32]>) -> Result<(Vec<Alt>, u32), BuildError> {
    let rule = &g.mrules[id.0 as usize];
    let (allomorphs, max_apps) = match rule {
        MorphRuleDef::AffixProcess(r) => (&r.allomorphs, u32::from(r.max_apps)),
        // A realizational rule applies at most once per derivation, wherever it is listed.
        MorphRuleDef::Realizational(r) => (&r.allomorphs, 1),
        MorphRuleDef::Compounding(c) => {
            let mut alts = Vec::new();
            for (k, sub) in c.subrules.iter().enumerate() {
                let shape = classify_subrule(sub).map_err(|why| {
                    BuildError::Accounting(format!(
                        "compounding rule {} subrule {k} reached the zone builder: {why}",
                        id.0
                    ))
                })?;
                let nh = |prefix: bool, before, after| NhBlock {
                    prefix,
                    before,
                    after,
                };
                alts.push(if shape.non_head_first {
                    Alt {
                        redup: None,
                        rule: id,
                        allomorph: k,
                        pre: Vec::new(),
                        suf: shape.trail,
                        nonhead: Some(nh(true, shape.lead, shape.mid)),
                    }
                } else {
                    Alt {
                        redup: None,
                        rule: id,
                        allomorph: k,
                        pre: shape.lead,
                        suf: Vec::new(),
                        nonhead: Some(nh(false, shape.mid, shape.trail)),
                    }
                });
            }
            return Ok((alts, u32::from(c.max_apps)));
        }
    };
    let mut alts = Vec::new();
    for (k, a) in allomorphs.iter().enumerate() {
        let (pre, suf, redup) = match classify(a) {
            AlloShape::Edge { pre, suf } => (pre, suf, None),
            AlloShape::Redup(r) => (Vec::new(), Vec::new(), Some((r, units.clone()))),
            AlloShape::Interior(_) => {
                return Err(BuildError::Accounting(format!(
                    "interior allomorph {k} of rule {} reached the zone builder",
                    id.0
                )))
            }
        };
        alts.push(Alt {
            redup,
            rule: id,
            allomorph: k,
            pre,
            suf,
            nonhead: None,
        });
    }
    Ok((alts, max_apps))
}

/// Compiles `g`. `supplied_roots` is the reference morpher's `has_supplied_roots()`.
pub fn build_cascade(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    build_cascade_within(g, supplied_roots, meter, u64::MAX)
}

/// [`build_cascade`] with the foma work of the phonology nets limited to `foma_units`.
#[doc(hidden)]
pub fn build_cascade_within(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    check(g, supplied_roots)?;
    let table = &g.char_tables[0];
    let nets = phon::compile_nets(g, foma_units)?;
    let mut spelling = spell_table(table, meter)?;
    let private = nets.as_ref().map_or(&[][..], |n| &n.private[..]);
    for (k, row) in private.iter().enumerate() {
        if row.id.0 as usize != table.len() + k {
            return Err(BuildError::Accounting(
                "closure rows are not numbered after the table".into(),
            ));
        }
        let mut forms: BTreeSet<Vec<char>> = BTreeSet::new();
        for cd in &row.spellings {
            forms.extend(
                table
                    .get(*cd)
                    .representations_nfd()
                    .iter()
                    .map(|r| r.chars().collect()),
            );
        }
        if forms.is_empty() || row.any_value {
            forms.insert(Vec::new());
        }
        spelling.forms.push(forms.into_iter().collect());
    }
    let token_count = (table.len() + private.len()) as u32;
    let char_ids: BTreeMap<char, u32> = Spelling::alphabet(table)
        .into_iter()
        .enumerate()
        .map(|(i, c)| (c, i as u32))
        .collect();
    // One alphabet for every layer: the tokens and the NFD characters share the id space.
    let universe = (token_count as usize).max(char_ids.len()) as u32;
    let boundaries: Vec<u32> = table
        .iter()
        .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
        .map(|(id, _)| id.0)
        .collect();

    let mut acct = Accounting {
        epsilon_only_tokens: spelling.epsilon_only,
        ..Accounting::default()
    };
    // The unit tokens a free copy may write: table rows, plus private rows once an earlier stratum's phonology can write them.
    let table_units: Arc<[u32]> = (0..table.len() as u32).collect();
    let all_units: Arc<[u32]> = (0..token_count).collect();
    let mut earlier_phonology = false;
    let lex = build_lex(g, universe, meter)?;
    acct.root_allomorphs = lex.allomorphs;
    let mut layers = vec![lex.layer];
    let mut names = vec!["Lex".to_string()];

    let lexicon = if g
        .mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::Compounding(_)))
    {
        non_head_lexicon(g)
    } else {
        Vec::new()
    };
    let mut phon_layers: Option<Vec<phon::PhonLayer>> = None;
    let mut zone_placements: Vec<BTreeSet<(MRuleId, usize)>> = Vec::new();
    for (si, stratum) in g.strata.iter().enumerate() {
        let units = if earlier_phonology {
            &all_units
        } else {
            &table_units
        };
        earlier_phonology |= stratum.prules.iter().any(|id| {
            matches!(
                g.prules[id.0 as usize],
                pg_grammar::model::PhonRuleDef::Rewrite(_)
            )
        });
        let mut positions = Vec::new();
        for &id in &stratum.mrules {
            let (alts, max_apps) = rule_alts(g, id, units)?;
            positions.push(Position::new(max_apps, alts));
        }
        for &tid in &stratum.templates {
            for (k, slot) in g.templates[tid.0 as usize].slots.iter().enumerate() {
                let mut alts = Vec::new();
                for &id in &slot.rules {
                    alts.extend(rule_alts(g, id, units)?.0);
                }
                acct.slots.insert((tid.0 as usize, k));
                positions.push(Position::new(1, alts));
            }
        }
        let kind = match stratum.mrule_order {
            MorphRuleOrder::Linear => ZoneKind::Ordered,
            MorphRuleOrder::Unordered => ZoneKind::Pool,
        };
        let name = format!("Zone {si}");
        let zone = build_zone(
            &name,
            universe,
            &boundaries,
            kind,
            &positions,
            &lexicon,
            meter,
        )?;
        if !zone.layer.identity_test(meter)? {
            return Err(BuildError::Accounting(format!(
                "{name} does not contain the identity from its start state"
            )));
        }
        acct.emitted_rules.extend(rule_tags(&zone.layer));
        zone_placements.push(zone.placed);
        acct.zones.insert(si);
        layers.push(zone.layer);
        names.push(name);
        if let Some(nets) = &nets {
            if phon_layers.is_none() {
                phon_layers = Some(phon::layers(g, nets, token_count, universe, meter)?);
            }
            for p in phon_layers.iter().flatten().filter(|p| p.stratum == si) {
                acct.placed_prules.insert(p.prule);
                acct.placed_subrules += p.subrules;
                acct.wrapped_phonology += usize::from(p.identity_wrapped);
                layers.push(p.layer.clone());
                names.push(format!("Phon {} (stratum {si})", p.rule));
            }
        }
    }
    for placed in &zone_placements {
        acct.placed_allomorphs.extend(placed.iter().copied());
    }
    layers.push(build_repr(&spelling, &char_ids, universe, meter)?);
    names.push("Repr".to_string());
    if layers.len() > MAX_LAYERS {
        return Err(BuildError::Accounting(format!(
            "{} layers above the limit {MAX_LAYERS}",
            layers.len()
        )));
    }
    acct.layers = layers.len();

    let (reachable, _) = reachable_parts(g);
    for (i, rule) in g.mrules.iter().enumerate() {
        let id = MRuleId(i as u32);
        if !reachable.contains(&id) && part_count(rule).is_some() {
            acct.unreached_rules.insert(id);
        }
    }
    verify(g, &acct)?;
    Ok((
        CascadeLayers {
            layers,
            names,
            char_ids,
            supplied_roots,
        },
        acct,
    ))
}

/// How many allomorphs (affix, realizational) or subrules (compounding) a rule has.
fn part_count(rule: &MorphRuleDef) -> Option<usize> {
    match rule {
        MorphRuleDef::Compounding(c) => Some(c.subrules.len()),
        other => other.affix_allomorphs().map(<[_]>::len),
    }
}

/// The rules and template slots a grammar's strata can reach, read from the grammar alone.
fn reachable_parts(g: &Grammar) -> (BTreeSet<MRuleId>, BTreeSet<(usize, usize)>) {
    let (mut rules, mut slots) = (BTreeSet::new(), BTreeSet::new());
    for stratum in &g.strata {
        rules.extend(stratum.mrules.iter().copied());
        for &tid in &stratum.templates {
            for (k, slot) in g.templates[tid.0 as usize].slots.iter().enumerate() {
                slots.insert((tid.0 as usize, k));
                rules.extend(slot.rules.iter().copied());
            }
        }
    }
    (rules, slots)
}

/// The rule ids tagged on any arc of `layer`, read back from the built arcs.
fn rule_tags(layer: &NfaLayer) -> BTreeSet<MRuleId> {
    let mut scratch = LayerScratch::default();
    let mut out = BTreeSet::new();
    for s in 0..layer.state_count() as u32 {
        layer.arcs_free(&mut scratch, s, &mut |a| {
            for t in a.tags {
                if let Ok(TagKind::Rule(id)) = t.kind() {
                    out.insert(MRuleId(id));
                }
            }
        });
    }
    out
}

/// The accounting check: the grammar's parts, read from the grammar, against what was built.
fn verify(g: &Grammar, acct: &Accounting) -> Result<(), BuildError> {
    let (reachable, expected_slots) = reachable_parts(g);
    let mut missing = Vec::new();
    for (ei, entry) in g.entries.iter().enumerate() {
        for ai in 0..entry.allomorphs.len() {
            if !acct.root_allomorphs.contains(&(ei as u32, ai)) {
                missing.push(format!("root allomorph {ai} of entry {ei}"));
            }
        }
    }
    for (i, rule) in g.mrules.iter().enumerate() {
        let id = MRuleId(i as u32);
        let Some(parts) = part_count(rule) else {
            continue;
        };
        if reachable.contains(&id) {
            for k in 0..parts {
                if !acct.placed_allomorphs.contains(&(id, k)) {
                    missing.push(format!("allomorph {k} of rule {i}"));
                }
            }
            if !acct.emitted_rules.contains(&id) {
                missing.push(format!("rule {i} has no tagged arc in any zone layer"));
            }
            if acct.unreached_rules.contains(&id) {
                missing.push(format!("rule {i} is reachable but named unreached"));
            }
        } else if !acct.unreached_rules.contains(&id) {
            missing.push(format!("rule {i} (neither reachable nor named unreached)"));
        }
    }
    for slot in &expected_slots {
        if !acct.slots.contains(slot) {
            missing.push(format!("slot {} of template {}", slot.1, slot.0));
        }
    }
    let mut expected_prules = BTreeSet::new();
    let mut expected_subrules = 0;
    for stratum in &g.strata {
        for id in &stratum.prules {
            if let pg_grammar::model::PhonRuleDef::Rewrite(r) = &g.prules[id.0 as usize] {
                expected_prules.insert(id.0 as usize);
                expected_subrules += r.subrules.len();
            }
        }
    }
    for p in &expected_prules {
        if !acct.placed_prules.contains(p) {
            missing.push(format!("phonological rule {p} has no layer"));
        }
    }
    if acct.placed_subrules != expected_subrules {
        missing.push(format!(
            "{} subrules in layers, {expected_subrules} in the grammar",
            acct.placed_subrules
        ));
    }
    for si in 0..g.strata.len() {
        if !acct.zones.contains(&si) {
            missing.push(format!("stratum {si}"));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(BuildError::Accounting(missing.join("; ")))
    }
}

/// Runs the accounting check against `acct`, for tests.
pub fn verify_for_test(g: &Grammar, acct: &Accounting) -> Result<(), BuildError> {
    verify(g, acct)
}
