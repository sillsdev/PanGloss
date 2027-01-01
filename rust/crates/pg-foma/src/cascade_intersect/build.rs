//! Compiles a grammar to layers and checks the accounting (plan 3.1, 7 row W5).
//!
//! Layer list: `Lex | zone of stratum 0 | … | zone of the last stratum | Repr`. `Spell` is the
//! identity here (see [`super::spell`]). The build ends with the **accounting check**: every
//! root allomorph, every allomorph of every placed affix or realizational rule, every template
//! slot and every stratum is mapped to a layer, or the rule is named unreached; a part with no
//! layer fails the build (mutations C23, C46).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pg_cascade::BuildMeter;
use pg_cascade::{CascadeLayers, PhonologyLayer};
use pg_cascade::{Layer, LayerScratch, NfaLayer, TagKind};
use pg_grammar::chardef::CharDefKind;
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef, MorphRuleOrder, PRuleId, StratumId};

use super::compound::classify_subrule;
use super::lex::{build_lex, non_head_lexicon, non_head_sets, NonHeadKey, NonHeadSets};
use super::pass_model::{pass_model, FlatReason};
use super::phon::{self, OpCaps};
use super::recipe::{recipe_t, RecipeCtx};
use super::refusal::{check, construct, BuildError, Refusal, MAX_LAYERS};
use super::repr::build_repr;
use super::schedule::{build_h, build_h_refs, pos_interior_components, HBuilt, HRule};
use super::spell::{spell_table, Spelling};
use super::zone::{
    build_pass_zone, build_zone, classify, resolve_redup, stage_is_vacuous, AffixedNh, AlloShape,
    Alt, NhBlock, PassSlot, PassTemplate, Position, ZoneKind,
};

type AffixedNhMap = std::collections::HashMap<NonHeadKey, Arc<AffixedNh>>;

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
    /// The foma units this build's phonology nets were limited to.
    pub foma_budget: u64,
    /// The foma construction units spent building this build's phonology nets.
    pub foma_units: u64,
    /// Phonology layers that needed the identity widening.
    pub wrapped_phonology: usize,
    /// Phonology layers widened by the per-rule subrule complexity ladder.
    pub widened_phonology: usize,
    /// Allomorphs placed in a zone layer.
    pub zone_allomorphs: BTreeSet<(MRuleId, usize)>,
    /// Allomorphs placed in an interior (`H`) layer.
    pub h_allomorphs: BTreeSet<(MRuleId, usize)>,
    /// Interior rules of Linear strata: every allomorph of these is in the rule's own layers.
    pub linear_interior_rules: BTreeSet<MRuleId>,
    /// Per Unordered stratum with interior rules: `A_s` read from the grammar and from the layers.
    pub a_s: Vec<(usize, u32, u32)>,
    /// Number of interior (`H`) layers, repeats included.
    pub h_layers: usize,
    pub layers: usize,
    /// Tokens whose only spelling is epsilon.
    pub epsilon_only_tokens: usize,
    /// Interior-rule member sets that hold a closure row beyond the table (an id >= table.len()).
    pub private_member_sets: usize,
    /// Image and `InsertContext` rows that gained an epsilon spelling because HC may drop the node.
    pub epsilon_widened_rows: usize,
    /// Zones built as template-stage pass zones.
    pub pass_zones: usize,
    /// Strata whose pass zone would accept all the pooled zone does: built as the pooled zone.
    pub vacuous_pass_strata: Vec<usize>,
    /// Pass zones whose model tracks no feature structure, and why.
    pub flat_pass_zones: Vec<(usize, FlatReason)>,
    /// Rules the pass model proves no template can ever reach: they have no arc in any pass zone, by construction.
    pub model_closed_rules: BTreeSet<MRuleId>,
}

/// The second, narrower cascade of the template stage: the Unordered strata whose template slots are all edge
/// suffixes get a pass zone in place of the pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateStage {
    /// Enforce non-optional slots in a non-empty pass. Defaults to `true` (`docs/design/screen-template-stage.md`).
    pub required_slots: bool,
}

impl Default for TemplateStage {
    fn default() -> Self {
        Self {
            required_slots: true,
        }
    }
}

fn rule_parts(
    g: &Grammar,
    id: MRuleId,
) -> Result<(&[pg_grammar::model::AffixAllomorphDef], u32), BuildError> {
    match &g.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(r) => Ok((&r.allomorphs, u32::from(r.max_apps))),
        // A realizational rule applies at most once per derivation, wherever it is listed.
        MorphRuleDef::Realizational(r) => Ok((&r.allomorphs, 1)),
        MorphRuleDef::Compounding(_) => Err(BuildError::Accounting(format!(
            "compounding rule {} has no affix allomorphs",
            id.0
        ))),
    }
}

/// The bound of a rule: `max_apps`, and 1 for a realizational rule.
fn rule_bound(g: &Grammar, id: MRuleId) -> Result<u32, BuildError> {
    match &g.mrules[id.0 as usize] {
        MorphRuleDef::Compounding(c) => Ok(u32::from(c.max_apps).max(1)),
        _ => Ok(rule_parts(g, id)?.1.max(1)),
    }
}

/// A rule is interior iff at least one allomorph is (plan 2.4.2); a compounding rule never is.
fn rule_interior(g: &Grammar, id: MRuleId) -> Result<bool, BuildError> {
    if matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_)) {
        return Ok(false);
    }
    Ok(rule_parts(g, id)?
        .0
        .iter()
        .any(|a| matches!(classify(a), AlloShape::Interior(_))))
}

fn build_affixed_nh(
    g: &Grammar,
    si: usize,
    id: MRuleId,
    c: &pg_grammar::model::CompoundingRuleDef,
    units: &Arc<[u32]>,
    ctx: Option<&RecipeCtx>,
) -> Result<Option<Arc<AffixedNh>>, BuildError> {
    if !c.inflect_before_compounding && !c.derive_before_compounding {
        return Ok(None);
    }
    let mut pre_edges = Vec::new();
    let mut suf_edges = Vec::new();
    let mut pre_redups = Vec::new();
    let mut suf_redups = Vec::new();
    let mut null_rules = Vec::new();
    for aff_id in pg_rules::morph::affixed_non_head::allowed_rule_ids(g, c, StratumId(si as u8)) {
        let Some(allos) = g.mrules[aff_id.0 as usize].affix_allomorphs() else {
            continue;
        };
        for (k, a) in allos.iter().enumerate() {
            match classify(a) {
                AlloShape::Edge { pre, suf } => {
                    if pre.is_empty() && suf.is_empty() {
                        if !null_rules.contains(&aff_id) {
                            null_rules.push(aff_id);
                        }
                    } else {
                        if !pre.is_empty() {
                            pre_edges.push((aff_id, pre));
                        }
                        if !suf.is_empty() {
                            suf_edges.push((aff_id, suf));
                        }
                    }
                }
                AlloShape::Redup(r) => {
                    let r = ctx
                        .and_then(|c| resolve_redup(a, |n| c.copy_node_tokens(n, units)))
                        .unwrap_or(r);
                    if !r.pre.is_empty() {
                        pre_redups.push((aff_id, r.pre));
                    }
                    if !r.suf.is_empty() {
                        suf_redups.push((aff_id, r.suf));
                    }
                }
                AlloShape::Interior(kind) => {
                    return Err(BuildError::Accounting(format!(
                        "compounding rule {} in stratum {si} allowed interior affix rule {} allomorph {k} ({kind:?}) past refusal",
                        id.0, aff_id.0
                    )));
                }
            }
        }
    }
    Ok(Some(Arc::new(AffixedNh {
        pre_edges,
        suf_edges,
        pre_redups,
        suf_redups,
        null_rules,
        units: units.clone(),
    })))
}

/// The zone alternatives of a rule: its edge-only allomorphs, or its compounding subrules.
fn rule_alts(
    g: &Grammar,
    stratum: usize,
    id: MRuleId,
    units: &Arc<[u32]>,
    nh_sets: &NonHeadSets,
    affixed_nhs: &mut AffixedNhMap,
    ctx: Option<&RecipeCtx>,
) -> Result<(Vec<Alt>, u32), BuildError> {
    if let MorphRuleDef::Compounding(c) = &g.mrules[id.0 as usize] {
        let affixed = if let Some(cached) = affixed_nhs.get(&(stratum, id)) {
            Some(Arc::clone(cached))
        } else {
            let built = build_affixed_nh(g, stratum, id, c, units, ctx)?;
            if let Some(ref a) = built {
                affixed_nhs.insert((stratum, id), Arc::clone(a));
            }
            built
        };
        let lexicon = nh_sets.get(&(stratum, id)).cloned().ok_or_else(|| {
            BuildError::Accounting(format!(
                "compounding rule {} in stratum {stratum} has no non-head set",
                id.0
            ))
        })?;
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
                lexicon: lexicon.clone(),
                affixed: affixed.clone(),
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
    let (allomorphs, max_apps) = rule_parts(g, id)?;
    let mut alts = Vec::new();
    for (k, a) in allomorphs.iter().enumerate() {
        let (pre, suf, redup) = match classify(a) {
            AlloShape::Edge { pre, suf } => (pre, suf, None),
            AlloShape::Redup(r) => {
                let r = ctx
                    .and_then(|c| resolve_redup(a, |n| c.copy_node_tokens(n, units)))
                    .unwrap_or(r);
                (Vec::new(), Vec::new(), Some((r, units.clone())))
            }
            // Interior allomorphs belong to the rule's H layers.
            AlloShape::Interior(_) => continue,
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

/// The reduplication alternatives of a rule and its bound.
fn redup_alts(
    g: &Grammar,
    stratum: usize,
    id: MRuleId,
    units: &Arc<[u32]>,
    nh_sets: &NonHeadSets,
    affixed_nhs: &mut AffixedNhMap,
    ctx: &RecipeCtx,
) -> Result<(Vec<Alt>, u32), BuildError> {
    let (alts, bound) = rule_alts(g, stratum, id, units, nh_sets, affixed_nhs, Some(ctx))?;
    Ok((
        alts.into_iter().filter(|a| a.redup.is_some()).collect(),
        bound,
    ))
}

/// Recipe T machines of a rule: every allomorph but reduplication, or only the interior ones.
fn rule_h(
    ctx: &RecipeCtx,
    g: &Grammar,
    id: MRuleId,
    interior_only: bool,
) -> Result<HRule, BuildError> {
    let mut machines = Vec::new();
    for (k, a) in rule_parts(g, id)?.0.iter().enumerate() {
        // Edge and reduplication allomorphs of an interior rule belong to the zones; a Linear rule's own layers keep its edge ones.
        let shape = classify(a);
        let skip = if interior_only {
            !matches!(shape, AlloShape::Interior(_))
        } else {
            matches!(shape, AlloShape::Redup(_))
        };
        if skip {
            continue;
        }
        machines.push((k, recipe_t(ctx, a)?));
    }
    Ok(HRule { rule: id, machines })
}

/// Whether `before_repr` layers plus the closing `Repr` layer exceed the one layer limit.
fn over_layer_limit(before_repr: usize) -> bool {
    before_repr + 1 > MAX_LAYERS
}

fn too_many_layers(n: usize) -> BuildError {
    BuildError::Refused(Refusal::new(
        construct::LAYERS,
        format!("grammar needs {n} layers"),
    ))
}

struct Stratum<'a> {
    names: &'a mut Vec<String>,
    layers: &'a mut Vec<NfaLayer>,
}

impl Stratum<'_> {
    fn push(&mut self, name: String, layer: NfaLayer) -> Result<(), BuildError> {
        if over_layer_limit(self.layers.len() + 1) {
            return Err(too_many_layers(self.layers.len() + 2));
        }
        self.names.push(name);
        self.layers.push(layer);
        Ok(())
    }
}

/// The written forms of a closure row beyond the table: the forms of its spellings, and nothing when no attested segment is compatible or some realization of its zero lanes may match none.
pub(crate) fn private_row_forms(
    table: &pg_grammar::chardef::CharDefTable,
    row: &crate::cascade_parts::PrivateRow,
) -> Vec<Vec<char>> {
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
    if forms.is_empty() || row.may_be_empty {
        forms.insert(Vec::new());
    }
    forms.into_iter().collect()
}

/// Foma construction units (states plus arcs each operation reads) the phonology nets of one cascade build may spend. Measured on grammars that build: sme 1.18M, tam 0.50M, indonesian 0.17M, swh 0.13M; 1e8 is about 85 times the largest, and Mbugwe (673M) is refused partway. The rule nets and the site nets each get their own meter of this size, so a build can spend up to twice this before it is refused.
pub const FOMA_BUILD_UNITS: u64 = 100_000_000;

/// Compiles `g`. `supplied_roots` is the reference morpher's `has_supplied_roots()`.
pub fn build_cascade(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    build_cascade_within(g, supplied_roots, meter, FOMA_BUILD_UNITS)
}

/// [`build_cascade`] with the foma work of the phonology nets limited to `foma_units`.
#[doc(hidden)]
pub fn build_cascade_within(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    build_cascade_capped(g, supplied_roots, meter, foma_units, OpCaps::SCREEN)
}

/// [`build_cascade_within`] with the per-operation caps `caps`, for a test that builds a grammar the screen caps refuse.
#[doc(hidden)]
pub fn build_cascade_capped(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
    caps: OpCaps,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    build_cascade_staged(g, supplied_roots, meter, foma_units, caps, None)
}

/// What the template stage would do for a grammar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StageNeed {
    /// No Unordered stratum has templates, or none of its templates with three or more slots has slot rules that are all edge suffixes.
    None,
    /// Strata with a template of [`MIN_STAGE_SLOTS`] or more slots exist, but each pass zone accepts every rule sequence its pooled zone does, so the stage rejects nothing.
    Vacuous,
    /// Unordered strata have templates but none has [`MIN_STAGE_SLOTS`] or more slots, so the stage is not worth its start-up (read from the slot counts alone).
    Short,
    /// Some stratum has a template of [`MIN_STAGE_SLOTS`] or more slots and a pass zone stricter than its pooled zone.
    Binds,
}

/// The slot count from which a template's order and count limits repay the stage's start-up (cost rule, `docs/formats/screen.md`).
pub const MIN_STAGE_SLOTS: usize = 3;

/// Whether [`build_cascade_staged`] with a stage would build a pass zone that can reject something.
pub fn template_stage_applies(g: &Grammar) -> bool {
    template_stage_need(g) == StageNeed::Binds
}

/// What the stage would do for `g`, decided from the grammar alone (no automaton is built).
pub fn template_stage_need(g: &Grammar) -> StageNeed {
    // a grammar the default meter refuses is not known to be vacuous, so the stage is tried
    template_stage_need_metered(g, &mut BuildMeter::default_limits()).unwrap_or(StageNeed::Binds)
}

/// [`template_stage_need`], charged to `meter` and stopped by its interrupt.
pub fn template_stage_need_metered(
    g: &Grammar,
    meter: &mut BuildMeter,
) -> Result<StageNeed, BuildError> {
    let units: Arc<[u32]> = Arc::from(Vec::new());
    let mut nh_sets = None;
    let (mut short, mut long_vacuous) = (false, false);
    for (si, st) in g.strata.iter().enumerate() {
        if st.mrule_order != MorphRuleOrder::Unordered || st.templates.is_empty() {
            continue;
        }
        // the cost rule reads only the slot counts, before any rule alternative is compiled
        let long = |t: &pg_grammar::model::TemplateId| {
            g.templates[t.0 as usize].slots.len() >= MIN_STAGE_SLOTS
        };
        if !st.templates.iter().any(long) {
            short = true;
            continue;
        }
        let nh_sets = nh_sets.get_or_insert_with(|| {
            if g.mrules
                .iter()
                .any(|r| matches!(r, MorphRuleDef::Compounding(_)))
            {
                non_head_sets(g, &non_head_lexicon(g))
            } else {
                NonHeadSets::new()
            }
        });
        let Ok(Some(pt)) = pass_templates_of(g, si, st, &units, nh_sets, None) else {
            continue;
        };
        match stage_is_vacuous_in(
            g,
            (si, st),
            &pt,
            &units,
            nh_sets,
            TemplateStage::default().required_slots,
            meter,
        ) {
            Ok(true) => long_vacuous = true,
            Err(e) if e.interrupted().is_some() => return Err(e),
            _ => return Ok(StageNeed::Binds),
        }
    }
    Ok(match (long_vacuous, short) {
        (true, _) => StageNeed::Vacuous,
        (false, true) => StageNeed::Short,
        (false, false) => StageNeed::None,
    })
}

/// A built cascade together with its accounting report.
pub type BuiltCascade = (CascadeLayers, Accounting);

/// Compiles the phonology nets once for [`build_cascade_with_nets`], after validating grammar admission.
#[doc(hidden)]
pub fn compile_phon_nets(
    g: &Grammar,
    supplied_roots: bool,
    foma_units: u64,
    caps: OpCaps,
    interrupt: &pg_cascade::Interrupt,
) -> Result<Option<phon::PhonNets>, BuildError> {
    check(g, supplied_roots)?;
    phon::compile_nets(g, foma_units, caps, interrupt)
}

fn compile_phon_nets_metered(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
    caps: OpCaps,
) -> Result<Option<phon::PhonNets>, BuildError> {
    check(g, supplied_roots)?;
    let interrupt = meter.interrupt().clone();
    phon::compile_nets_metered(g, foma_units, caps, &interrupt, meter)
}

/// Compiles both the plain and template-staged cascades while compiling phonological nets once.
#[doc(hidden)]
pub fn build_cascade_pair(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
    caps: OpCaps,
    stage: TemplateStage,
) -> Result<(BuiltCascade, BuiltCascade), BuildError> {
    let nets = compile_phon_nets_metered(g, supplied_roots, meter, foma_units, caps)?;
    let plain = build_cascade_inner(g, supplied_roots, meter, foma_units, None, nets.as_ref())?;
    let staged = build_cascade_inner(
        g,
        supplied_roots,
        meter,
        foma_units,
        Some(stage),
        nets.as_ref(),
    )?;
    Ok((plain, staged))
}

/// [`build_cascade_staged`] reusing precompiled phonological nets from [`compile_phon_nets`].
#[doc(hidden)]
pub fn build_cascade_with_nets(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
    stage: Option<TemplateStage>,
    nets: Option<&phon::PhonNets>,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    check(g, supplied_roots)?;
    build_cascade_inner(g, supplied_roots, meter, foma_units, stage, nets)
}

/// [`build_cascade_capped`], with the template stage's pass zones when `stage` is set.
#[doc(hidden)]
pub fn build_cascade_staged(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
    caps: OpCaps,
    stage: Option<TemplateStage>,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    let nets = compile_phon_nets_metered(g, supplied_roots, meter, foma_units, caps)?;
    build_cascade_inner(g, supplied_roots, meter, foma_units, stage, nets.as_ref())
}

fn build_cascade_inner(
    g: &Grammar,
    supplied_roots: bool,
    meter: &mut BuildMeter,
    foma_units: u64,
    stage: Option<TemplateStage>,
    nets: Option<&phon::PhonNets>,
) -> Result<(CascadeLayers, Accounting), BuildError> {
    let table = &g.char_tables[0];
    let mut spelling = spell_table(table, meter)?;
    let private = nets.as_ref().map_or(&[][..], |n| &n.private[..]);
    for (k, row) in private.iter().enumerate() {
        if row.id.0 as usize != table.len() + k {
            return Err(BuildError::Accounting(
                "closure rows are not numbered after the table".into(),
            ));
        }
        let forms = private_row_forms(table, row);
        spelling.forms.push(forms);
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
        foma_budget: foma_units,
        foma_units: nets.map_or(0, phon::PhonNets::foma_units),
        ..Accounting::default()
    };
    // The unit tokens a free copy may write: table rows, plus private rows once a rule can write them (phonology of an earlier stratum, or a Modify or InsertContext).
    let table_units: Arc<[u32]> = (0..table.len() as u32).collect();
    let all_units: Arc<[u32]> = (0..token_count).collect();
    let mut earlier_phonology = phon::has_morphology_rows(g);
    let lex = build_lex(g, universe, meter)?;
    acct.root_allomorphs = lex.allomorphs;
    let mut layers = vec![lex.layer];
    let mut names = vec!["Lex".to_string()];
    let mut phonology: Vec<PhonologyLayer> = Vec::new();

    let nh_sets = if g
        .mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::Compounding(_)))
    {
        non_head_sets(g, &non_head_lexicon(g))
    } else {
        NonHeadSets::new()
    };
    let mut affixed_nhs = AffixedNhMap::new();
    let mut phon_layers: Option<Vec<phon::PhonLayer>> = None;
    let ctx = RecipeCtx::new(g, nets.as_ref().map(|n| n.parts())).map_err(BuildError::Refused)?;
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
        let mut slot_rules: Vec<Vec<MRuleId>> = Vec::new();
        for &tid in &stratum.templates {
            for (k, slot) in g.templates[tid.0 as usize].slots.iter().enumerate() {
                acct.slots.insert((tid.0 as usize, k));
                slot_rules.push(slot.rules.clone());
            }
        }
        let mut st = Stratum {
            names: &mut names,
            layers: &mut layers,
        };
        let zone_no = std::cell::Cell::new(0usize);
        let zone = |st: &mut Stratum,
                    acct: &mut Accounting,
                    kind: ZoneKind,
                    positions: &[Position],
                    meter: &mut BuildMeter|
         -> Result<(), BuildError> {
            let name = format!("Zone {si}.{}", zone_no.get());
            zone_no.set(zone_no.get() + 1);
            let z = build_zone(&name, universe, &boundaries, kind, positions, meter)?;
            if !z.layer.identity_test(meter)? {
                return Err(BuildError::Accounting(format!(
                    "{name} does not contain the identity from its start state"
                )));
            }
            acct.emitted_rules.extend(rule_tags(&z.layer));
            acct.zone_allomorphs.extend(z.placed.iter().copied());
            st.push(name, z.layer)
        };
        match stratum.mrule_order {
            MorphRuleOrder::Linear => {
                let mut run: Vec<Position> = Vec::new();
                let mut hno = 0usize;
                for &id in &stratum.mrules {
                    if rule_interior(g, id)? {
                        if !run.is_empty() {
                            zone(&mut st, &mut acct, ZoneKind::Ordered, &run, meter)?;
                            run.clear();
                        }
                        acct.linear_interior_rules.insert(id);
                        let bound = rule_bound(g, id)? as usize;
                        let (alts, _) =
                            redup_alts(g, si, id, units, &nh_sets, &mut affixed_nhs, &ctx)?;
                        let per_copy = if alts.is_empty() { 1 } else { 2 };
                        if over_layer_limit(st.layers.len() + bound * per_copy) {
                            return Err(too_many_layers(st.layers.len() + bound * per_copy + 2));
                        }
                        let h = build_h(
                            &format!("H {si}.{hno}"),
                            universe,
                            &boundaries,
                            &[rule_h(&ctx, g, id, false)?],
                            meter,
                        )?;
                        hno += 1;
                        acct.emitted_rules.extend(rule_tags(&h.layer));
                        acct.h_allomorphs.extend(h.placed.iter().copied());
                        for c in 0..bound {
                            acct.h_layers += 1;
                            st.push(
                                format!("H {si}.{hno} rule {} copy {c}", id.0),
                                h.layer.clone(),
                            )?;
                            if !alts.is_empty() {
                                // HC may apply a reduplication allomorph between any two interior applications.
                                zone(
                                    &mut st,
                                    &mut acct,
                                    ZoneKind::Ordered,
                                    &[Position::new(1, alts.clone())],
                                    meter,
                                )?;
                            }
                        }
                    } else {
                        let (alts, max_apps) =
                            rule_alts(g, si, id, units, &nh_sets, &mut affixed_nhs, Some(&ctx))?;
                        run.push(Position::new(max_apps, alts));
                    }
                }
                for rules in &slot_rules {
                    if rules
                        .iter()
                        .map(|&id| rule_interior(g, id))
                        .collect::<Result<Vec<_>, _>>()?
                        .contains(&true)
                    {
                        if !run.is_empty() {
                            zone(&mut st, &mut acct, ZoneKind::Ordered, &run, meter)?;
                            run.clear();
                        }
                        let mut hrules = Vec::new();
                        for &id in rules {
                            if rule_interior(g, id)? {
                                acct.linear_interior_rules.insert(id);
                            }
                            hrules.push(rule_h(&ctx, g, id, false)?);
                        }
                        let h = build_h(
                            &format!("H {si}.{hno}"),
                            universe,
                            &boundaries,
                            &hrules,
                            meter,
                        )?;
                        hno += 1;
                        acct.emitted_rules.extend(rule_tags(&h.layer));
                        acct.h_allomorphs.extend(h.placed.iter().copied());
                        acct.h_layers += 1;
                        st.push(format!("H {si}.{hno} slot"), h.layer)?;
                        let mut redups = Vec::new();
                        for &id in rules {
                            redups.extend(
                                redup_alts(g, si, id, units, &nh_sets, &mut affixed_nhs, &ctx)?.0,
                            );
                        }
                        if !redups.is_empty() {
                            run.push(Position::new(1, redups));
                        }
                    } else {
                        let mut alts = Vec::new();
                        for &id in rules {
                            alts.extend(
                                rule_alts(
                                    g,
                                    si,
                                    id,
                                    units,
                                    &nh_sets,
                                    &mut affixed_nhs,
                                    Some(&ctx),
                                )?
                                .0,
                            );
                        }
                        run.push(Position::new(1, alts));
                    }
                }
                zone(&mut st, &mut acct, ZoneKind::Ordered, &run, meter)?;
            }
            MorphRuleOrder::Unordered => {
                let mut positions = Vec::new();
                let mut interior: Vec<MRuleId> = Vec::new();
                let mut roles: Vec<MRuleId> = stratum.mrules.clone();
                let pass_templates = match stage {
                    Some(_) if !stratum.templates.is_empty() => {
                        pass_templates_of(g, si, stratum, units, &nh_sets, Some(&ctx))?
                    }
                    _ => None,
                };
                let pass_templates = match (pass_templates, stage) {
                    (Some(pt), Some(opts))
                        if stage_is_vacuous_in(
                            g,
                            (si, stratum),
                            &pt,
                            units,
                            &nh_sets,
                            opts.required_slots,
                            meter,
                        )? =>
                    {
                        acct.vacuous_pass_strata.push(si);
                        None
                    }
                    (pt, _) => pt,
                };
                let mut all_stratum_rules: Vec<MRuleId> = stratum.mrules.clone();
                all_stratum_rules.extend(slot_rules.iter().flatten().copied());
                if pass_templates.is_none() {
                    roles.extend(slot_rules.iter().flatten().copied());
                }
                for &id in &roles {
                    let (alts, max_apps) =
                        rule_alts(g, si, id, units, &nh_sets, &mut affixed_nhs, Some(&ctx))?;
                    positions.push(Position::new(max_apps, alts));
                    if rule_interior(g, id)? && !interior.contains(&id) {
                        interior.push(id);
                    }
                }
                let components = pos_interior_components(g, &all_stratum_rules, &interior);
                let mut comp_as = Vec::with_capacity(components.len());
                for comp in &components {
                    let mut sum = 0u32;
                    for &id in comp {
                        sum += rule_bound(g, id)?;
                    }
                    comp_as.push(sum);
                }
                let a_s = comp_as.iter().copied().max().unwrap_or(0);
                if let (Some(pt), Some(stage)) = (&pass_templates, stage) {
                    let name = format!("Zone {si}.{}", zone_no.get());
                    zone_no.set(zone_no.get() + 1);
                    pass_zone(
                        &mut st,
                        &mut acct,
                        PassZoneInput {
                            g,
                            si,
                            name,
                            universe,
                            boundaries: &boundaries,
                            pool: &stratum.mrules,
                            positions: &positions,
                            templates: pt,
                            required: stage.required_slots,
                        },
                        meter,
                    )?;
                } else {
                    zone(&mut st, &mut acct, ZoneKind::Pool, &positions, meter)?;
                }
                if a_s > 0 {
                    if over_layer_limit(st.layers.len() + 2 * a_s as usize) {
                        return Err(too_many_layers(st.layers.len() + 2 * a_s as usize + 1));
                    }
                    // Z_s is built once per copy; the layers are immutable and cloned.
                    let z = st.layers.pop().expect("the pool zone was just pushed");
                    let zname = st.names.pop().expect("the pool zone was just pushed");
                    st.layers.push(z.clone());
                    st.names.push(zname);
                    if components.len() == 1 {
                        let mut hrules = Vec::new();
                        for &id in &interior {
                            hrules.push(rule_h(&ctx, g, id, true)?);
                        }
                        let h = build_h(&format!("H {si}"), universe, &boundaries, &hrules, meter)?;
                        // The build assertion: A_s recomputed from the layer must equal the repeat count.
                        let mut from_layer = 0u32;
                        for &id in &h.members {
                            from_layer += rule_bound(g, id)?;
                        }
                        acct.a_s.push((si, a_s, from_layer));
                        if from_layer != a_s {
                            return Err(BuildError::Accounting(format!(
                                "stratum {si}: A_s is {a_s} from the grammar but {from_layer} from the interior layer"
                            )));
                        }
                        acct.emitted_rules.extend(rule_tags(&h.layer));
                        acct.h_allomorphs.extend(h.placed.iter().copied());
                        for c in 0..a_s {
                            acct.h_layers += 1;
                            st.push(format!("H {si} copy {c}"), h.layer.clone())?;
                            st.push(format!("Zone {si}.{}", c + 1), z.clone())?;
                        }
                    } else {
                        // Build each interior rule's Recipe T once, then emit H_c = id ∪ ⋃{H_i : c < A_i}.
                        let mut hrules_by_id: BTreeMap<MRuleId, HRule> = BTreeMap::new();
                        for &id in &interior {
                            hrules_by_id.insert(id, rule_h(&ctx, g, id, true)?);
                        }
                        let mut cached: Option<(Vec<usize>, HBuilt)> = None;
                        let mut rule_layers: BTreeMap<MRuleId, u32> = BTreeMap::new();
                        for c in 0..a_s {
                            let active: Vec<usize> = comp_as
                                .iter()
                                .enumerate()
                                .filter(|&(_, &ca)| c < ca)
                                .map(|(ci, _)| ci)
                                .collect();
                            let reuse = cached.as_ref().is_some_and(|(prev, _)| *prev == active);
                            if !reuse {
                                let mut active_refs = Vec::new();
                                for &ci in &active {
                                    for id in &components[ci] {
                                        let Some(hrule) = hrules_by_id.get(id) else {
                                            return Err(BuildError::Accounting(format!(
                                                "stratum {si}: missing compiled HRule for interior rule {} at step {c}",
                                                id.0
                                            )));
                                        };
                                        active_refs.push(hrule);
                                    }
                                }
                                let built = build_h_refs(
                                    &format!("H {si} step {c}"),
                                    universe,
                                    &boundaries,
                                    &active_refs,
                                    meter,
                                )?;
                                acct.emitted_rules.extend(rule_tags(&built.layer));
                                acct.h_allomorphs.extend(built.placed.iter().copied());
                                cached = Some((active, built));
                            }
                            let Some((_, h)) = cached.as_ref() else {
                                return Err(BuildError::Accounting(format!(
                                    "stratum {si}: missing cached interior layer at step {c}"
                                )));
                            };
                            for &id in &h.members {
                                *rule_layers.entry(id).or_default() += 1;
                            }
                            acct.h_layers += 1;
                            st.push(format!("H {si} step {c}"), h.layer.clone())?;
                            st.push(format!("Zone {si}.{}", c + 1), z.clone())?;
                        }
                        let mut from_layer_max = 0u32;
                        for (ci, comp) in components.iter().enumerate() {
                            let expected = comp_as[ci];
                            for &id in comp {
                                let got = rule_layers.get(&id).copied().unwrap_or(0);
                                if got != expected {
                                    return Err(BuildError::Accounting(format!(
                                        "stratum {si}: interior rule {} appeared in {got} H layers, expected {expected}",
                                        id.0
                                    )));
                                }
                                from_layer_max = from_layer_max.max(got);
                            }
                        }
                        acct.a_s.push((si, a_s, from_layer_max));
                        if from_layer_max != a_s {
                            return Err(BuildError::Accounting(format!(
                                "stratum {si}: A_s is {a_s} from the grammar but {from_layer_max} from the interior layers"
                            )));
                        }
                    }
                }
            }
        }
        acct.zones.insert(si);
        if let Some(nets) = &nets {
            if phon_layers.is_none() {
                phon_layers = Some(phon::layers(g, nets, token_count, universe, meter)?);
            }
            for p in phon_layers.iter().flatten().filter(|p| p.stratum == si) {
                acct.placed_prules.insert(p.prule);
                acct.placed_subrules += p.subrules;
                acct.wrapped_phonology += usize::from(p.identity_wrapped);
                acct.widened_phonology += usize::from(p.widened);
                phonology.push(PhonologyLayer {
                    layer: layers.len(),
                    rule: PRuleId(p.prule as u32),
                });
                layers.push(p.layer.clone());
                names.push(format!("Phon {} (stratum {si})", p.rule));
            }
        }
    }
    acct.placed_allomorphs
        .extend(acct.zone_allomorphs.iter().copied());
    acct.placed_allomorphs
        .extend(acct.h_allomorphs.iter().copied());
    if over_layer_limit(layers.len()) {
        return Err(too_many_layers(layers.len() + 1));
    }
    let widened = ctx.epsilon_rows.borrow().clone();
    for t in &widened {
        let forms = &mut spelling.forms[*t as usize];
        if !forms.iter().any(Vec::is_empty) {
            forms.insert(0, Vec::new());
        }
    }
    acct.epsilon_widened_rows = widened.len();
    layers.push(build_repr(&spelling, &char_ids, universe, meter)?);
    names.push("Repr".to_string());
    acct.layers = layers.len();
    acct.private_member_sets = ctx.private_member_sets.get();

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
            phonology,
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
            if !acct.emitted_rules.contains(&id) && !acct.model_closed_rules.contains(&id) {
                missing.push(format!("rule {i} has no tagged arc in any zone layer"));
            }
            if acct.unreached_rules.contains(&id) {
                missing.push(format!("rule {i} is reachable but named unreached"));
            }
        } else if !acct.unreached_rules.contains(&id) {
            missing.push(format!("rule {i} (neither reachable nor named unreached)"));
        }
    }
    for (id, k) in &acct.zone_allomorphs {
        // A Linear interior rule's reduplication allomorphs live in the zones, which have the copy machinery.
        let redup = rule_parts(g, *id)
            .ok()
            .and_then(|(alls, _)| alls.get(*k))
            .is_some_and(|a| matches!(classify(a), AlloShape::Redup(_)));
        if acct.linear_interior_rules.contains(id) && !redup {
            missing.push(format!(
                "allomorph {k} of interior Linear rule {} is placed in a zone",
                id.0
            ));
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

/// The templates of `stratum` as passes, or `None` when any slot rule is not a plain edge suffix.
fn pass_templates_of(
    g: &Grammar,
    si: usize,
    stratum: &pg_grammar::model::StratumDef,
    units: &Arc<[u32]>,
    nh_sets: &NonHeadSets,
    ctx: Option<&RecipeCtx>,
) -> Result<Option<Vec<(PassTemplate, usize)>>, BuildError> {
    let mut affixed_nhs = AffixedNhMap::new();
    for &id in &stratum.mrules {
        if rule_interior(g, id)? {
            return Ok(None);
        }
    }
    let mut out = Vec::new();
    for &tid in &stratum.templates {
        let mut slots = Vec::new();
        for slot in &g.templates[tid.0 as usize].slots {
            let mut alts = Vec::new();
            for &id in &slot.rules {
                if rule_interior(g, id)?
                    || matches!(g.mrules[id.0 as usize], MorphRuleDef::Compounding(_))
                {
                    return Ok(None);
                }
                let (a, _) = rule_alts(g, si, id, units, nh_sets, &mut affixed_nhs, ctx)?;
                if a.iter()
                    .any(|x| x.redup.is_some() || x.nonhead.is_some() || !x.pre.is_empty())
                {
                    return Ok(None);
                }
                alts.extend(a);
            }
            slots.push(PassSlot {
                // HC's `slot_optional` treats a slot with no rules as optional.
                optional: slot.optional || slot.rules.is_empty(),
                alts,
            });
        }
        out.push((PassTemplate { slots }, tid.0 as usize));
    }
    Ok(Some(out))
}

/// Whether the pass zone of `stratum` is as loose as its pooled zone.
fn stage_is_vacuous_in(
    g: &Grammar,
    (si, stratum): (usize, &pg_grammar::model::StratumDef),
    templates: &[(PassTemplate, usize)],
    units: &Arc<[u32]>,
    nh_sets: &NonHeadSets,
    required: bool,
    meter: &mut BuildMeter,
) -> Result<bool, BuildError> {
    let mut positions = Vec::new();
    let mut affixed_nhs = AffixedNhMap::new();
    for &id in &stratum.mrules {
        let (alts, max_apps) = rule_alts(g, si, id, units, nh_sets, &mut affixed_nhs, None)?;
        positions.push(Position::new(max_apps, alts));
    }
    let modelled = pass_model(g, si, &stratum.mrules, templates, required);
    let passes: Vec<PassTemplate> = templates.iter().map(|(t, _)| t.clone()).collect();
    Ok(stage_is_vacuous(
        &positions,
        &passes,
        &modelled.model,
        meter,
    )?)
}

struct PassZoneInput<'a> {
    g: &'a Grammar,
    si: usize,
    name: String,
    universe: u32,
    boundaries: &'a [u32],
    pool: &'a [MRuleId],
    positions: &'a [Position],
    templates: &'a [(PassTemplate, usize)],
    required: bool,
}

/// Builds and accounts one pass zone: the identity self-test, the rules it tags, and the rules the model closes.
fn pass_zone(
    st: &mut Stratum,
    acct: &mut Accounting,
    z: PassZoneInput,
    meter: &mut BuildMeter,
) -> Result<(), BuildError> {
    let modelled = pass_model(z.g, z.si, z.pool, z.templates, z.required);
    let templates: Vec<PassTemplate> = z.templates.iter().map(|(t, _)| t.clone()).collect();
    let built = build_pass_zone(
        &z.name,
        z.universe,
        z.boundaries,
        z.positions,
        &templates,
        &modelled.model,
        meter,
    )?;
    if !built.layer.identity_test(meter)? {
        return Err(BuildError::Accounting(format!(
            "{} does not contain the identity from its start state",
            z.name
        )));
    }
    let tags = rule_tags(&built.layer);
    // A slot rule loses its arcs only when every template that lists it can never open.
    let mut open_rules = BTreeSet::new();
    let mut closed_rules = BTreeSet::new();
    for (ti, (t, _)) in z.templates.iter().enumerate() {
        let rules = t.slots.iter().flat_map(|s| s.alts.iter().map(|a| a.rule));
        if modelled.model.open[ti].is_empty() {
            closed_rules.extend(rules);
        } else {
            open_rules.extend(rules);
        }
    }
    for id in &open_rules {
        if !tags.contains(id) && !z.pool.contains(id) {
            return Err(BuildError::Accounting(format!(
                "{}: rule {} is on an open template and has no arc",
                z.name, id.0
            )));
        }
    }
    acct.model_closed_rules.extend(
        closed_rules
            .into_iter()
            .filter(|id| !tags.contains(id) && !open_rules.contains(id)),
    );
    for (pi, &id) in z.pool.iter().enumerate() {
        if modelled.model.pool_edges[pi].is_empty()
            && !tags.contains(&id)
            && !open_rules.contains(&id)
        {
            acct.model_closed_rules.insert(id);
        }
    }
    acct.pass_zones += 1;
    if let Some(why) = modelled.flat {
        acct.flat_pass_zones.push((z.si, why));
    }
    acct.emitted_rules.extend(tags);
    acct.zone_allomorphs.extend(built.placed.iter().copied());
    st.push(z.name, built.layer)
}
