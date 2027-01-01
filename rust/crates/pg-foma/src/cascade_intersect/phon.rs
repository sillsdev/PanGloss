//! Phonology layers: one layer per rewrite rule, read from the reused foma nets (plan 2.3, W6).
//!
//! The rule relations are `CascadeParts` nets built under the joint row closure and a foma
//! [`Meter`]. The wrapper checks the meter after the build and turns a refusal into
//! `Refused { ConstructionBudget }` naming the rules; a net from a refused call, or a rule list
//! shorter than the grammar's, is never used (that layer would be narrower than HC). The nets are
//! copied into the backend's own tables, one token per foma symbol, so the per-word path calls no
//! foma. Every layer contains the identity from its start state: a net that does not pass the
//! linear test is widened with an identity loop at a new start state (a superset).
//!
//! A multi-token iterative deletion drops both environments (`compile_block` ignores environments).
//! Simultaneous deletions read environments on the unchanged input (`||`). Single-token iterative
//! deletions keep their environments via foma's directional `//` (mirrored for R->L): with `|lhs|
//! == 1`, HC's monotone cursor visits each node once, so the scanned side holds the exact output
//! prefix/suffix (lower tape) and the unscanned side holds the untouched input (upper tape); every
//! branch offers `| lhs`, parallel rules keep all subrule alternatives (`pair_filter` is skipped
//! if any `|rhs| >= 2`), alpha constraints in environments widen to class membership, quantifiers
//! lower to `Slot::Repeat`, anchors `.#.` ignore optional boundaries, and literal boundaries in
//! environments widen to `Slot::Union(all_boundaries)`. Oversized rules still widen soundly via
//! `widen_for_size`.

use std::collections::BTreeSet;

use foma::options::FomaOptions;
use foma::types::{Fsm, EPSILON, IDENTITY, UNKNOWN};
use pg_cascade::layer::{Layer, LayerScratch};
use pg_cascade::{
    BuildMeter, BuildRefused, BuildStop, Input, Interrupt, NfaBuilder, NfaLayer, Output, TokenSet,
};
use pg_grammar::model::{
    Grammar, MorphRuleDef, OutputAction, Pattern, PatternNode, PhonRuleDef, RewriteMode,
    RewriteRuleDef, RewriteSubruleDef,
};

use super::refusal::{construct, BuildError, Refusal};
use crate::cascade_parts::{CascadeParts, PrivateRow};
use crate::lower::{is_block_rule, is_free_insertion_rule, is_oversized_context_free_rule};
use crate::meter::Meter;
use crate::replace::PhonologyLoweringError;

const PUA_BASE: u32 = 0xE000;

/// Per-rule subrule threshold above which the widening ladder relaxes environments before foma lowering.
pub const MAX_SUBRULES_BEFORE_WIDEN: usize = 64;

/// The rule as synthesis sees it: `self_opaquing` gates only the analysis-side repeat-until-fixpoint loop (`pg_rules::rewrite::analysis::analyze*`). Synthesis, which the cascade relates, collects every site on the unchanged string and applies each once whatever the flag says. So the flag is cleared before any shape check or lowering; a one-token simultaneous rule is never refused for overlap or for the flag.
fn synthesis_view(r: &RewriteRuleDef) -> RewriteRuleDef {
    let mut view = r.clone();
    for s in &mut view.subrules {
        s.self_opaquing = false;
    }
    view
}

/// Why a rewrite rule is outside this backend's phonology, from the grammar alone.
pub fn rewrite_refusal(g: &Grammar, r: &RewriteRuleDef) -> Option<Refusal> {
    let view = synthesis_view(r);
    let r = &view;
    let simple = |nodes: &[PatternNode]| {
        nodes
            .iter()
            .all(|n| matches!(n, PatternNode::CharDef(_) | PatternNode::Context(_)))
    };
    let shape = |why: &str| {
        Some(Refusal::new(
            construct::PHONOLOGY_SHAPE,
            format!("rule {}: {why}", r.xml_id),
        ))
    };
    if r.mode == RewriteMode::Simultaneous
        && r.lhs.nodes.len() >= 2
        && crate::lower::focus_may_self_overlap(g, r)
        && !crate::lower::is_same_length_simultaneous_shape(g, r)
    {
        return Some(Refusal::new(
            construct::OVERLAPPING_FOCUS,
            format!(
                "rule {}: simultaneous multi-token focus (sites may overlap)",
                r.xml_id
            ),
        ));
    }
    if !simple(&r.lhs.nodes) || r.subrules.iter().any(|s| !simple(&s.rhs.nodes)) {
        return shape("quantified or grouped focus or replacement");
    }
    // One-token simultaneous rules are parallel replaces; multi-token simultaneous rules are block rules when disjoint and context-gated parallel replaces when same-length overlapping.
    None
}

/// Drops environments only for multi-token iterative deletions; single-token iterative deletions keep them via `//` (module header).
fn widened(r: &RewriteRuleDef) -> RewriteRuleDef {
    let mut w = synthesis_view(r);
    for s in &mut w.subrules {
        if r.mode == RewriteMode::Iterative && s.rhs.nodes.is_empty() && r.lhs.nodes.len() >= 2 {
            s.left_env = None;
            s.right_env = None;
        }
    }
    w
}

/// Keeps the first subrule for each distinct `(rhs, left_env, right_env)` tuple.
fn dedup_subrules(subrules: Vec<RewriteSubruleDef>) -> Vec<RewriteSubruleDef> {
    let mut kept: Vec<RewriteSubruleDef> = Vec::with_capacity(subrules.len());
    for s in subrules {
        let dup = kept
            .iter()
            .any(|k| k.rhs == s.rhs && k.left_env == s.left_env && k.right_env == s.right_env);
        if !dup {
            kept.push(s);
        }
    }
    kept
}

fn env_len(p: &Option<Pattern>) -> usize {
    p.as_ref().map_or(0, |pat| pat.nodes.len())
}

#[derive(Clone, Copy)]
enum RelaxSide {
    Shorter,
    KeepRight,
    KeepLeft,
}

fn relax_rung_a(subrules: &[RewriteSubruleDef], side: RelaxSide) -> Vec<RewriteSubruleDef> {
    let relaxed = subrules
        .iter()
        .cloned()
        .map(|mut s| {
            if s.left_env.is_some() && s.right_env.is_some() {
                match side {
                    RelaxSide::KeepRight => s.left_env = None,
                    RelaxSide::KeepLeft => s.right_env = None,
                    // Ties keep right_env so gemination-style insertions drop the longer/left anchor.
                    RelaxSide::Shorter => {
                        if env_len(&s.left_env) < env_len(&s.right_env) {
                            s.right_env = None;
                        } else {
                            s.left_env = None;
                        }
                    }
                }
            }
            s
        })
        .collect();
    dedup_subrules(relaxed)
}

/// Widens an oversized rewrite rule via strictly sound optional rungs (`L(exact) ⊆ L(widened)`), returning whether environments were dropped or the mode was widened.
fn widen_for_size(g: &Grammar, r: &RewriteRuleDef) -> (RewriteRuleDef, bool) {
    let mut w = widened(r);
    if w.subrules.len() <= MAX_SUBRULES_BEFORE_WIDEN || is_block_rule(g, &w) {
        return (w, false);
    }
    // Exact deduplication removes redundant subrules with no precision loss.
    let deduped = dedup_subrules(w.subrules);
    if deduped.len() <= MAX_SUBRULES_BEFORE_WIDEN {
        w.subrules = deduped;
        return (w, false);
    }
    let has_env = deduped
        .iter()
        .any(|s| s.left_env.is_some() || s.right_env.is_some());
    // Rung A: drop one environment side and deduplicate, picking the smallest result.
    let best_a = [
        RelaxSide::Shorter,
        RelaxSide::KeepRight,
        RelaxSide::KeepLeft,
    ]
    .into_iter()
    .map(|side| relax_rung_a(&deduped, side))
    .min_by_key(Vec::len)
    .expect("three relax candidates");
    if best_a.len() <= MAX_SUBRULES_BEFORE_WIDEN {
        w.subrules = best_a;
        return (w, true);
    }
    // Rung B: drop both environments to optional context-free rewrites (deduplicated by `rhs`).
    let context_free: Vec<RewriteSubruleDef> = deduped
        .into_iter()
        .map(|mut s| {
            s.left_env = None;
            s.right_env = None;
            s
        })
        .collect();
    w.subrules = dedup_subrules(context_free);
    let mode_widened = w.lhs.nodes.is_empty() && w.mode == RewriteMode::Simultaneous;
    if mode_widened {
        // Reuses `compile_free_insertion`'s 1-state `[? | [0 .x. [rows]]]*` superset.
        w.mode = RewriteMode::Iterative;
    }
    let cross_product_widened = is_oversized_context_free_rule(&w);
    (w, has_env || mode_widened || cross_product_widened)
}

/// Whether the layer is built from the rule without its environments (iterative epenthesis, multi-token iterative deletion) that the rule has.
fn dropped_environments(r: &RewriteRuleDef) -> bool {
    let has_env = r
        .subrules
        .iter()
        .any(|s| s.left_env.is_some() || s.right_env.is_some());
    let iterative = r.mode == RewriteMode::Iterative;
    let epenthesis = is_free_insertion_rule(r);
    let deletion =
        iterative && r.lhs.nodes.len() >= 2 && r.subrules.iter().any(|s| s.rhs.nodes.is_empty());
    has_env && (epenthesis || deletion)
}

fn lowering_refusal(e: &PhonologyLoweringError) -> BuildError {
    BuildError::Refused(Refusal::new(construct::PHONOLOGY_SHAPE, e.to_string()))
}

fn budget_error(what: String) -> BuildError {
    BuildError::Budget(BuildRefused {
        dim: BuildStop::BuildSteps,
        what,
    })
}

/// The compiled rule relations of a grammar, before they are laid out as layers.
pub struct PhonNets {
    parts: CascadeParts,
    /// `(stratum, xml id, prule index)` for each net, in cascade order.
    pub order: Vec<(usize, String, usize)>,
    /// Extra tokens after the table's.
    pub(crate) private: Vec<PrivateRow>,
    /// For each net, the rule's one-pass relation with its environments kept, when its layer was built without them.
    sites: Vec<Option<Fsm>>,
    /// Whether each net was widened by the per-rule complexity ladder.
    widened: Vec<bool>,
    /// Foma construction units spent compiling these nets and their site nets.
    foma_units: u64,
}

impl PhonNets {
    /// Foma construction units spent compiling these nets and their site nets.
    pub fn foma_units(&self) -> u64 {
        self.foma_units
    }

    #[doc(hidden)]
    /// The one-pass site net of the rule at `k`, when its layer carries a sites layer.
    pub fn site_net(&self, k: usize) -> Option<&Fsm> {
        self.sites.get(k).and_then(Option::as_ref)
    }

    #[doc(hidden)]
    /// The joint nets, read-only, for the whole-rule test.
    pub fn parts(&self) -> &CascadeParts {
        &self.parts
    }
}

/// One phonology layer.
pub struct PhonLayer {
    pub stratum: usize,
    pub rule: String,
    pub prule: usize,
    pub layer: NfaLayer,
    /// Subrules of the rule this layer relates.
    pub subrules: usize,
    pub identity_wrapped: bool,
    /// Whether this layer was widened by the per-rule complexity ladder.
    pub widened: bool,
}

fn rewrites_of(g: &Grammar) -> Vec<(usize, usize, &RewriteRuleDef)> {
    let mut out = Vec::new();
    for (si, s) in g.strata.iter().enumerate() {
        for id in &s.prules {
            if let PhonRuleDef::Rewrite(r) = &g.prules[id.0 as usize] {
                out.push((si, id.0 as usize, r));
            }
        }
    }
    out
}

/// The rewrite rules of every stratum as the cascade's joint closure sees them (multi-token iterative deletion environments dropped), in cascade order; the one list [`compile_nets`] and the environment witness both close the rows under.
pub(crate) fn closure_rules(g: &Grammar) -> Result<Vec<RewriteRuleDef>, BuildError> {
    let list = rewrites_of(g);
    for (_, _, r) in &list {
        if let Some(refusal) = rewrite_refusal(g, r) {
            return Err(refusal.into());
        }
    }
    Ok(list.iter().map(|(_, _, r)| widened(r)).collect())
}

/// Whether an affix or compounding rule writes a `Modify` or `InsertContext`, whose rows only the joint closure holds.
pub fn has_morphology_rows(g: &Grammar) -> bool {
    let writes = |actions: &[OutputAction]| {
        actions
            .iter()
            .any(|a| matches!(a, OutputAction::Modify(..) | OutputAction::InsertContext(_)))
    };
    g.mrules.iter().any(|rule| match rule {
        MorphRuleDef::Compounding(c) => c.subrules.iter().any(|s| writes(&s.rhs)),
        other => other
            .affix_allomorphs()
            .is_some_and(|alls| alls.iter().any(|a| writes(&a.rhs))),
    })
}

/// What one operation of the phonology build may cost before the build is refused.
#[derive(Debug, Clone, Copy)]
pub struct OpCaps {
    /// Units one operation may be charged, checked before it runs.
    pub op_units: u64,
    /// Arcs one net an operation makes may hold.
    pub arcs: u64,
}

impl OpCaps {
    /// The caps of a screen build.
    pub const SCREEN: OpCaps = OpCaps {
        op_units: OP_UNIT_CAP,
        arcs: NET_ARC_CAP,
    };

    /// No per-operation cap; only the unit budget bounds the build.
    pub const NONE: OpCaps = OpCaps {
        op_units: u64::MAX,
        arcs: u64::MAX,
    };
}

/// Most foma construction units one operation of the phonology build may be charged, checked before it runs (about 185 MB). The largest operation of any grammar that builds is 0.79M (sme's gradation rule, 97 subrules writing 18 changes), which held under 8 MB: a rule's parse is charged by its time, far above the memory it holds. Mbugwe's first rule asks for 2.9M and held 527 MB, because every rule net is laid over its 5,333-row alphabet.
pub const OP_UNIT_CAP: u64 = 1_000_000;

/// Most arcs one net of the phonology build may hold (about 16 MB). Memory is bounded by the operation cap, which is what refuses Mbugwe (at its first rule, 2,855,085 units); this cap only stops a net a rule's cross product would make before its per-row filter is laid.
pub const NET_ARC_CAP: u64 = 1_000_000;

/// Builds the nets of every rewrite rule of every stratum under a foma budget of `units`; a grammar with only `Modify` or `InsertContext` still gets the closure.
pub fn compile_nets(
    g: &Grammar,
    units: u64,
    caps: OpCaps,
    interrupt: &Interrupt,
) -> Result<Option<PhonNets>, BuildError> {
    compile_nets_inner(g, units, caps, interrupt, None)
}

/// `compile_nets` recording spent foma units into `build_meter` on both success and refusal.
pub(crate) fn compile_nets_metered(
    g: &Grammar,
    units: u64,
    caps: OpCaps,
    interrupt: &Interrupt,
    build_meter: &mut BuildMeter,
) -> Result<Option<PhonNets>, BuildError> {
    compile_nets_inner(g, units, caps, interrupt, Some(build_meter))
}

fn compile_nets_inner(
    g: &Grammar,
    units: u64,
    caps: OpCaps,
    interrupt: &Interrupt,
    build_meter: Option<&mut BuildMeter>,
) -> Result<Option<PhonNets>, BuildError> {
    let list = rewrites_of(g);
    if list.is_empty() && !has_morphology_rows(g) {
        return Ok(None);
    }
    let mut widened_rules: Vec<PhonRuleDef> = Vec::with_capacity(list.len());
    let mut widened_flags: Vec<bool> = Vec::with_capacity(list.len());
    for (_, _, r) in &list {
        if let Some(refusal) = rewrite_refusal(g, r) {
            return Err(refusal.into());
        }
        let (rule, did_widen) = widen_for_size(g, r);
        widened_flags.push(did_widen);
        widened_rules.push(PhonRuleDef::Rewrite(rule));
    }
    let refs: Vec<&PhonRuleDef> = widened_rules.iter().collect();
    let meter = Meter::within(units)
        .with_caps(caps.op_units, caps.arcs)
        .with_interrupt(interrupt.clone());
    let opts = FomaOptions::default();
    let built = CascadeParts::build_joint_within(&opts, g, &refs, &meter);
    let names = || {
        list.iter()
            .map(|(_, _, r)| r.xml_id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let parts = match built {
        Ok(parts) => parts,
        Err(err) => {
            let spent = meter.units();
            if let Some(m) = build_meter {
                m.record_steps(spent);
            }
            if let Some(reason) = meter.interrupted() {
                return Err(BuildError::Budget(Interrupt::refusal(
                    reason,
                    "the foma phase of the phonology rules",
                )));
            }
            if matches!(err.error, PhonologyLoweringError::BudgetRefused { .. }) {
                let why = meter.stopped_by().unwrap_or_default();
                let detail = match err.refused_at {
                    Some(at) => format!(
                        "foma phase of phonology rule {}: {why}; the rule nets are laid over {} alphabet rows ({} attested) after {spent} units",
                        at.rule, at.rows, at.attested
                    ),
                    None => format!(
                        "foma phase of phonology rule {}: {why} after {spent} units",
                        names()
                    ),
                };
                return Err(budget_error(detail));
            }
            return Err(lowering_refusal(&err.error));
        }
    };
    if parts.rules.len() != list.len() {
        if let Some(m) = build_meter {
            m.record_steps(meter.units());
        }
        return Err(BuildError::Accounting(format!(
            "phonology rules {}: {} of {} built",
            names(),
            parts.rules.len(),
            list.len()
        )));
    }
    let private = parts.private_rows(g);
    // A separate meter, so the whole phase may spend up to twice `units`: a rule whose site net does not fit keeps its wide layer.
    let site_meter = Meter::within(units).with_interrupt(interrupt.clone());
    let sites = list
        .iter()
        .zip(&widened_flags)
        .map(|((_, _, r), &did_widen)| {
            (!did_widen && dropped_environments(r))
                .then(|| parts.site_net(&opts, g, &synthesis_view(r), &site_meter))
                .flatten()
        })
        .collect();
    let spent = meter.units().saturating_add(site_meter.units());
    if let Some(m) = build_meter {
        m.record_steps(spent);
    }
    if let Some(reason) = site_meter.interrupted() {
        return Err(BuildError::Budget(Interrupt::refusal(
            reason,
            "the site nets of the phonology rules",
        )));
    }
    let order = list
        .iter()
        .map(|(s, p, r)| (*s, r.xml_id.clone(), *p))
        .collect();
    Ok(Some(PhonNets {
        parts,
        order,
        private,
        sites,
        widened: widened_flags,
        foma_units: spent,
    }))
}

struct Skeleton {
    finals: Vec<bool>,
    start: usize,
    arcs: Vec<(usize, Input, Output, usize)>,
}

fn read_net(
    net: &Fsm,
    rule: &str,
    tokens: u32,
    universe: u32,
    set_of: &mut dyn FnMut(TokenSet) -> Result<u32, BuildRefused>,
) -> Result<Skeleton, BuildError> {
    let bad = |what: String| {
        BuildError::Refused(Refusal::new(
            construct::PHONOLOGY_SHAPE,
            format!("rule {rule}: {what}"),
        ))
    };
    let mut symbol: std::collections::HashMap<i32, u32> = Default::default();
    let mut named = BTreeSet::new();
    let mut scratch = BTreeSet::new();
    for s in &net.sigma {
        if s.number <= IDENTITY {
            continue;
        }
        // The replace compiler's insertion markers stay in sigma after their arcs are erased.
        if s.symbol == "@PG_OPTIONAL_INSERTION@" || s.symbol.starts_with("@PG_INSERTION_") {
            scratch.insert(s.number);
            continue;
        }
        let mut chars = s.symbol.chars();
        let id = match (chars.next(), chars.next()) {
            (Some(c), None) if (c as u32) >= PUA_BASE && (c as u32) - PUA_BASE < tokens => {
                c as u32 - PUA_BASE
            }
            _ => return Err(bad(format!("foma symbol {:?} is not a token", s.symbol))),
        };
        symbol.insert(s.number, id);
        named.insert(id);
    }
    let other: Vec<u32> = (0..universe).filter(|t| !named.contains(t)).collect();
    let other_set = TokenSet::from_tokens(universe, &other);
    let mut other_id: Option<u32> = None;
    let mut sk = Skeleton {
        finals: vec![false; net.statecount.max(0) as usize],
        start: 0,
        arcs: Vec::new(),
    };
    for (block, arcs) in net.states.iter_blocks() {
        let from = block.state_no as usize;
        sk.finals[from] = block.final_state != 0;
        if block.start_state != 0 {
            sk.start = from;
        }
        for a in arcs {
            if a.target < 0 {
                continue;
            }
            let (i, o, to) = (i32::from(a.r#in), i32::from(a.out), a.target as usize);
            if scratch.contains(&i) {
                // The marker is not a token, so an arc that reads it never fires on a real string.
                continue;
            }
            if scratch.contains(&o) {
                return Err(bad(
                    "an insertion marker survives on an arc output".to_owned()
                ));
            }
            let mut class = |sk: &mut Skeleton, out: Output| -> Result<(), BuildError> {
                let id = match other_id {
                    Some(id) => id,
                    None => {
                        let id = set_of(other_set.clone())?;
                        other_id = Some(id);
                        id
                    }
                };
                sk.arcs.push((from, Input::Class(id), out, to));
                Ok(())
            };
            match (i, o) {
                (EPSILON, EPSILON) => sk.arcs.push((from, Input::Eps, Output::Eps, to)),
                (IDENTITY, IDENTITY) => class(&mut sk, Output::Same)?,
                (UNKNOWN, EPSILON) | (IDENTITY, EPSILON) => class(&mut sk, Output::Eps)?,
                (UNKNOWN, y) if y > IDENTITY => {
                    class(&mut sk, Output::Tok(symbol[&y]))?;
                }
                (x, y) if x > IDENTITY && y > IDENTITY => {
                    sk.arcs
                        .push((from, Input::Tok(symbol[&x]), Output::Tok(symbol[&y]), to));
                }
                (x, EPSILON) if x > IDENTITY => {
                    sk.arcs
                        .push((from, Input::Tok(symbol[&x]), Output::Eps, to));
                }
                (EPSILON, y) if y > IDENTITY => {
                    sk.arcs
                        .push((from, Input::Eps, Output::Tok(symbol[&y]), to));
                }
                (x, UNKNOWN) | (x, IDENTITY) if x > IDENTITY => {
                    for &t in &other {
                        sk.arcs
                            .push((from, Input::Tok(symbol[&x]), Output::Tok(t), to));
                    }
                }
                _ => return Err(bad(format!("foma arc {i}:{o} is not modelled"))),
            }
        }
    }
    Ok(sk)
}

fn assemble(
    name: &str,
    universe: u32,
    pending: &[TokenSet],
    sk: &Skeleton,
    wrap: bool,
    meter: &mut BuildMeter,
) -> Result<NfaLayer, BuildRefused> {
    let mut b = NfaBuilder::new(name, universe, meter);
    for set in pending {
        b.add_set(set.clone())?;
    }
    for &f in &sk.finals {
        b.add_state(f)?;
    }
    let mut start = sk.start as u32;
    if wrap {
        let all = b.add_set(TokenSet::from_tokens(
            universe,
            &(0..universe).collect::<Vec<_>>(),
        ))?;
        let s = b.add_state(true)?;
        b.add_arc(s, Input::Class(all), Output::Same, s, &[], 0, 0)?;
        for (from, i, o, to) in &sk.arcs {
            if *from == sk.start {
                b.add_arc(s, *i, *o, *to as u32, &[], 0, 0)?;
            }
        }
        start = s;
    }
    b.set_start(start);
    for (from, i, o, to) in &sk.arcs {
        b.add_arc(*from as u32, *i, *o, *to as u32, &[], 0, 0)?;
    }
    Ok(b.finish())
}

/// The identity on the inputs where the rule's one-pass net changes something; `None` when the net changes nothing.
fn site_layer(
    net: &Fsm,
    rule: &str,
    tokens: u32,
    universe: u32,
    name: &str,
    meter: &mut BuildMeter,
) -> Result<Option<NfaLayer>, BuildError> {
    let mut pending: Vec<TokenSet> = Vec::new();
    let sk = read_net(net, rule, tokens, universe, &mut |s| {
        pending.push(s);
        Ok(pending.len() as u32 - 1)
    })?;
    let one_pass = assemble(
        &format!("{name} sites"),
        universe,
        &pending,
        &sk,
        false,
        meter,
    )?;
    Ok(one_pass.firing_inputs(meter)?)
}

/// One layer per net, each checked for the identity from its start state.
pub fn layers(
    g: &Grammar,
    nets: &PhonNets,
    tokens: u32,
    universe: u32,
    meter: &mut BuildMeter,
) -> Result<Vec<PhonLayer>, BuildError> {
    let rules = rewrites_of(g);
    let mut out = Vec::new();
    for (k, part) in nets.parts.rules.iter().enumerate() {
        let (stratum, prule, r) = rules[k];
        let name = format!("Phon {} (stratum {stratum})", r.xml_id);
        let mut pending: Vec<TokenSet> = Vec::new();
        let sk = read_net(&part.net, &r.xml_id, tokens, universe, &mut |s| {
            pending.push(s);
            Ok(pending.len() as u32 - 1)
        })?;
        let build = |wrap: bool, meter: &mut BuildMeter| {
            assemble(&name, universe, &pending, &sk, wrap, meter)
        };
        let mut layer = build(false, meter)?;
        let mut wrapped = false;
        if !layer.identity_test(meter)? {
            // The wrapped start is final with a full identity loop, so it holds the identity by construction.
            layer = build(true, meter)?;
            wrapped = true;
            debug_assert!(start_is_identity_loop(&layer, universe));
        }
        if let Some(net) = &nets.sites[k] {
            // Site layers have their own build meter and never refuse the cascade: a rule whose site layer does not fit keeps its wide layer.
            let mut site_meter = BuildMeter::default_limits();
            if let Ok(Some(sites)) =
                site_layer(net, &r.xml_id, tokens, universe, &name, &mut site_meter)
            {
                layer = layer.with_sites(sites);
            }
        }
        out.push(PhonLayer {
            stratum,
            rule: r.xml_id.clone(),
            prule,
            layer,
            subrules: r.subrules.len(),
            identity_wrapped: wrapped,
            widened: nets.widened[k],
        });
    }
    Ok(out)
}

/// The start state is final and every token has an identity arc from it back to it.
fn start_is_identity_loop(layer: &NfaLayer, universe: u32) -> bool {
    let mut scratch = LayerScratch::default();
    let start = layer.start(&mut scratch);
    layer.is_final(&scratch, start)
        && (0..universe).all(|t| {
            let mut looped = false;
            layer.arcs_from(&mut scratch, start, Some(t), &mut |a| {
                looped |= a.to == start && a.output == Some(t);
            });
            looped
        })
}

/// The strata that own at least one rewrite rule.
pub fn strata_with_rules(g: &Grammar) -> BTreeSet<usize> {
    rewrites_of(g).into_iter().map(|(s, _, _)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cascade_intersect::{
        build_cascade, build_cascade_capped, build_cascade_within, BuildError,
    };
    use pg_cascade::layer::ReduceCaps;
    use pg_cascade::screen::{Screen, ScreenCaps, Screened};

    fn screen_accepts(g: &Grammar, word: &str) -> (bool, usize) {
        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(g, false, &mut meter).expect("cascade builds");
        let reduced = layers.screen_layers(ReduceCaps::default());
        let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        let chars: Vec<u32> = word
            .chars()
            .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
            .collect();
        (
            matches!(screen.screen(&chars), Screened::Yes),
            acct.widened_phonology,
        )
    }

    fn gemination_xml(mode: &str, roots: &[&str], subrules: &str, segs: &str) -> String {
        let entries: String = roots
            .iter()
            .enumerate()
            .map(|(i, root)| {
                format!(
                    r#"<LexicalEntry id="le{i}" partOfSpeech="posN"><Allomorphs><Allomorph id="al{i}"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M{i}</MorphemeId><Gloss>{root}</Gloss></LexicalEntry>"#
                )
            })
            .collect();
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>WidenTest</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{segs}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr" multipleApplicationOrder="{mode}"><Name>r</Name>
<PhoneticInput><PhoneticSequence /></PhoneticInput>
<PhonologicalSubrules>{subrules}</PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries>{entries}</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
        )
    }

    fn seg_defs(chars: &str) -> String {
        chars
            .chars()
            .map(|c| {
                format!(
                    r#"<SegmentDefinition id="s_{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#
                )
            })
            .collect()
    }

    fn insert_subrule(ins: char, left: char, right: char) -> String {
        format!(
            r#"<PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="s_{ins}" /></PhoneticSequence></PhoneticOutput>
<Environment>
<LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="s_{left}" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
<RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="s_{right}" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
</Environment>
</PhonologicalSubrule>"#
        )
    }

    #[test]
    fn rung_a_collapses_97_subrule_gemination_preserving_recall_and_rejecting_unrelated() {
        // 16 complete rows of 6 left contexts plus 1 row of 1 left context => 97 subrules collapsing to 17 `(ins, right)` pairs.
        let lefts = ['a', 'e', 'i', 'o', 'u', 'y'];
        let rights = [
            'b', 'c', 'd', 'f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'p', 'q', 'r', 's', 't', 'v',
            'w',
        ];
        let mut subrules = String::new();
        let mut count = 0usize;
        'outer: for &r in &rights {
            for &l in &lefts {
                if count == 97 {
                    break 'outer;
                }
                subrules.push_str(&insert_subrule(r, l, r));
                count += 1;
            }
        }
        assert_eq!(count, 97);

        let all_chars = "aeiouybcdfghjklmnpqrstvwxz";
        let xml = gemination_xml(
            "simultaneous",
            &["ab", "xb", "at", "ax"],
            &subrules,
            &seg_defs(all_chars),
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
            panic!("expected rewrite rule");
        };
        let (widened_rule, did_widen) = widen_for_size(&g, orig);
        assert!(did_widen);
        assert_eq!(widened_rule.subrules.len(), 17);
        assert!(widened_rule
            .subrules
            .iter()
            .all(|s| s.left_env.is_none() && s.right_env.is_some()));

        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(&g, false, &mut meter).expect("cascade builds");
        assert_eq!(acct.widened_phonology, 1);
        assert_eq!(acct.placed_subrules, 97);
        let reduced = layers.screen_layers(ReduceCaps::default());
        let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        let accepts = |word: &str, screen: &mut Screen| {
            let chars: Vec<u32> = word
                .chars()
                .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
                .collect();
            matches!(screen.screen(&chars), Screened::Yes)
        };
        // Both applied and unapplied exact forms are accepted (100% recall).
        assert!(accepts("abb", &mut screen));
        assert!(accepts("ab", &mut screen));
        assert!(accepts("att", &mut screen));
        assert!(accepts("at", &mut screen));
        // Widened form (dropped left env) is accepted, while unrelated insertions are still rejected.
        assert!(accepts("xbb", &mut screen));
        assert!(!accepts("azzb", &mut screen));
        assert!(!accepts("axx", &mut screen));
        assert!(!accepts("azx", &mut screen));
        assert!(!accepts("abx", &mut screen));
    }

    #[test]
    fn rung_a_keeps_left_env_when_smaller_than_right_env() {
        let lefts = ['a', 'e', 'i', 'o', 'u', 'y'];
        let rights = [
            'b', 'c', 'd', 'f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'p', 'q', 'r', 's', 't', 'v',
            'w',
        ];
        let mut subrules = String::new();
        let mut count = 0usize;
        'outer: for &l in &lefts {
            for &r in &rights {
                if count == 70 {
                    break 'outer;
                }
                subrules.push_str(&insert_subrule(l, l, r));
                count += 1;
            }
        }
        let xml = gemination_xml(
            "simultaneous",
            &["ab", "xb"],
            &subrules,
            &seg_defs("aeiouybcdfghjklmnpqrstvwxz"),
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
            panic!("expected rewrite rule");
        };
        let (widened_rule, did_widen) = widen_for_size(&g, orig);
        assert!(did_widen);
        assert_eq!(widened_rule.subrules.len(), 4);
        assert!(widened_rule
            .subrules
            .iter()
            .all(|s| s.left_env.is_some() && s.right_env.is_none()));
    }

    #[test]
    fn rung_b_fires_when_rung_a_still_exceeds_budget_and_preserves_recall() {
        // 9 lefts x 9 rights with cycling inserts yields 72 distinct pairs on either side (> 64), forcing Rung B.
        let lefts = ['a', 'e', 'i', 'o', 'u', 'y', 'b', 'c', 'd'];
        let rights = ['f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'p'];
        let inserts = ['q', 'r', 's', 't', 'v', 'w', 'x', 'z'];
        let mut subrules = String::new();
        for (li, &l) in lefts.iter().enumerate() {
            for (ri, &r) in rights.iter().enumerate() {
                let ins = inserts[(li + ri) % inserts.len()];
                subrules.push_str(&insert_subrule(ins, l, r));
            }
        }
        let xml = gemination_xml(
            "simultaneous",
            &["af", "kf"],
            &subrules,
            &seg_defs("aeiouybcdfghjklmnpqrstvwxz"),
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
            panic!("expected rewrite rule");
        };
        let (widened_rule, did_widen) = widen_for_size(&g, orig);
        assert!(did_widen);
        assert_eq!(widened_rule.mode, RewriteMode::Iterative);
        assert_eq!(widened_rule.subrules.len(), inserts.len());
        assert!(widened_rule
            .subrules
            .iter()
            .all(|s| s.left_env.is_none() && s.right_env.is_none()));

        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(&g, false, &mut meter).expect("cascade builds");
        assert_eq!(acct.widened_phonology, 1);
        let phon_idx = layers.phonology[0].layer;
        assert_eq!(layers.layers[phon_idx].state_count(), 1);
        let reduced = layers.screen_layers(ReduceCaps::default());
        let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        let accepts = |word: &str, screen: &mut Screen| {
            let chars: Vec<u32> = word
                .chars()
                .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
                .collect();
            matches!(screen.screen(&chars), Screened::Yes)
        };
        // Both applied and unapplied exact forms accepted.
        assert!(accepts("aqf", &mut screen));
        assert!(accepts("af", &mut screen));
        // Segment `a` was never an insertable token, so inserting `a` is still rejected.
        assert!(!accepts("aaf", &mut screen));
    }

    #[test]
    fn normal_and_duplicate_rules_keep_widened_phonology_zero() {
        let sub = r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_b" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule>"#;
        let make = |n: usize| {
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Dup</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions><PhonologicalRule id="pr"><Name>r</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s_a" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>{}</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
                seg_defs("ab"),
                sub.repeat(n)
            )
        };
        for n in [1usize, 64, 65] {
            let g = pg_grammar::load(&make(n)).expect("grammar loads");
            let (yes, widened) = screen_accepts(&g, "b");
            assert!(yes);
            assert_eq!(widened, 0, "{n} subrules should not widen");
        }
    }

    #[test]
    fn rung_b_non_empty_lhs_over_64_distinct_rhs_uses_one_state_optional_cross_product() {
        let outputs: Vec<char> = ('b'..='z')
            .chain('A'..='Z')
            .chain('0'..='9')
            .chain("αβγδεζηθκ".chars())
            .collect();
        assert_eq!(outputs.len(), 70);
        let segs: String = std::iter::once('a')
            .chain(outputs.iter().copied())
            .chain(std::iter::once('ι'))
            .enumerate()
            .map(|(i, c)| {
                format!(
                    r#"<SegmentDefinition id="s{i}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#
                )
            })
            .collect();
        let subrules: String = (0..outputs.len())
            .map(|k| {
                let id = k + 1;
                format!(
                    r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s{id}" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule>"#
                )
            })
            .collect();
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>WideRhs70</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{segs}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions><PhonologicalRule id="pr" multipleApplicationOrder="simultaneous"><Name>r</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s0" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
            panic!("expected rewrite rule");
        };
        let (widened_rule, did_widen) = widen_for_size(&g, orig);
        assert!(did_widen);
        assert!(is_oversized_context_free_rule(&widened_rule));

        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(&g, false, &mut meter).expect("cascade builds");
        assert_eq!(acct.widened_phonology, 1);
        let phon_idx = layers.phonology[0].layer;
        assert_eq!(layers.layers[phon_idx].state_count(), 1);
        let reduced = layers.screen_layers(ReduceCaps::default());
        let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        let accepts = |word: &str, screen: &mut Screen| {
            let chars: Vec<u32> = word
                .chars()
                .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
                .collect();
            matches!(screen.screen(&chars), Screened::Yes)
        };
        assert!(accepts("a", &mut screen));
        assert!(accepts("b", &mut screen));
        assert!(accepts("θ", &mut screen));
        assert!(!accepts("ι", &mut screen));
    }

    #[test]
    fn foma_budget_refusal_reports_spent_units_and_records_them_in_meter() {
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>TwoRules</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr1"><Name>r1</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s_a" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_b" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="pr2"><Name>r2</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s_b" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_c" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr1 pr2" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
            seg_defs("abc")
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let mut full_meter = BuildMeter::default_limits();
        let (_, acct) = build_cascade(&g, false, &mut full_meter).expect("cascade builds");
        assert!(acct.foma_units > 0);
        assert!(full_meter.steps() >= acct.foma_units);

        let mut tight_meter = BuildMeter::default_limits();
        let refused = match build_cascade_within(&g, false, &mut tight_meter, acct.foma_units - 1) {
            Err(BuildError::Budget(b)) => b,
            Err(other) => panic!("{}", other.text()),
            Ok(_) => panic!("expected refusal under tight budget"),
        };
        let spent = tight_meter.steps();
        assert!(spent > 0, "expected spent units on refusal: {refused:?}");
        assert!(
            spent <= acct.foma_units,
            "spent {spent} exceeded full build {}",
            acct.foma_units
        );
        assert!(
            refused.what.ends_with(&format!(" after {spent} units")),
            "expected trailing spent units in detail: {refused:?}"
        );
    }

    #[test]
    fn foma_arc_cap_refusal_reports_spent_units_and_records_them_in_meter() {
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>ArcCap</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr1"><Name>r1</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s_a" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_b" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr1" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
            seg_defs("abc")
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let mut meter = BuildMeter::default_limits();
        let caps = OpCaps {
            op_units: u64::MAX,
            arcs: 1,
        };
        let refused = match build_cascade_capped(&g, false, &mut meter, u64::MAX, caps) {
            Err(BuildError::Budget(b)) => b,
            Err(other) => panic!("{}", other.text()),
            Ok(_) => panic!("expected refusal under arc cap"),
        };
        let spent = meter.steps();
        assert!(spent > 0, "expected spent units on refusal: {refused:?}");
        assert!(
            refused.what.contains("over the cap of 1 arcs"),
            "{refused:?}"
        );
        assert!(
            refused.what.ends_with(&format!(" after {spent} units")),
            "expected trailing spent units in detail: {refused:?}"
        );
    }

    fn deletion_rule_xml(mode: &str, focus: &[&str], subrules: &str, roots: &[&str]) -> String {
        let lhs: String = focus
            .iter()
            .map(|s| format!(r#"<Segment segment="{s}" />"#))
            .collect();
        let entries: String = roots
            .iter()
            .enumerate()
            .map(|(i, root)| {
                format!(
                    r#"<LexicalEntry id="le{i}" partOfSpeech="posN"><Allomorphs><Allomorph id="al{i}"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M{i}</MorphemeId><Gloss>{root}</Gloss></LexicalEntry>"#
                )
            })
            .collect();
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>IterDelTest</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr" multipleApplicationOrder="{mode}"><Name>r</Name>
<PhoneticInput><PhoneticSequence>{lhs}</PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>{subrules}</PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries>{entries}</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
            seg_defs("atkbxy")
        )
    }

    fn del_subrule(left: Option<char>, right: Option<char>) -> String {
        let side = |tag: &str, ch: Option<char>| {
            ch.map(|c| {
                format!(
                    r#"<{tag}><PhoneticTemplate><PhoneticSequence><Segment segment="s_{c}" /></PhoneticSequence></PhoneticTemplate></{tag}>"#
                )
            })
            .unwrap_or_default()
        };
        format!(
            r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence /></PhoneticOutput><Environment>{}{}</Environment></PhonologicalSubrule>"#,
            side("LeftEnvironment", left),
            side("RightEnvironment", right)
        )
    }

    #[test]
    fn single_token_iterative_deletion_keeps_environments_and_rejects_wrong_context() {
        for mode in ["leftToRightIterative", "rightToLeftIterative"] {
            let xml =
                deletion_rule_xml(mode, &["s_t"], &del_subrule(Some('a'), None), &["at", "kt"]);
            let g = pg_grammar::load(&xml).expect("grammar loads");
            let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
                panic!("expected rewrite rule");
            };
            let w = widened(orig);
            assert!(w.subrules[0].left_env.is_some(), "{mode}");
            assert!(!dropped_environments(orig), "{mode}");

            let (yes_valid_del, widened_count) = screen_accepts(&g, "a");
            assert!(yes_valid_del, "{mode}: at -> a must pass");
            assert_eq!(widened_count, 0, "{mode}");
            assert!(screen_accepts(&g, "at").0, "{mode}: identity at");
            assert!(screen_accepts(&g, "kt").0, "{mode}: identity kt");
            // Deleting `t` after `k` violates `a _` and must be rejected.
            assert!(
                !screen_accepts(&g, "k").0,
                "{mode}: kt -> k violates left env a _ and must be rejected"
            );
        }
    }

    #[test]
    fn multi_token_iterative_deletion_still_drops_environments() {
        for mode in ["leftToRightIterative", "rightToLeftIterative"] {
            let xml = deletion_rule_xml(
                mode,
                &["s_t", "s_k"],
                &del_subrule(Some('a'), None),
                &["atk", "btk"],
            );
            let g = pg_grammar::load(&xml).expect("grammar loads");
            let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
                panic!("expected rewrite rule");
            };
            let w = widened(orig);
            assert!(w.subrules[0].left_env.is_none(), "{mode}");
            assert!(w.subrules[0].right_env.is_none(), "{mode}");
            assert!(dropped_environments(orig), "{mode}");
        }
    }

    #[test]
    fn oversized_single_token_iterative_deletion_widens_soundly_via_ladder() {
        let lefts = ['a', 'e', 'i', 'o', 'u', 'y', 'b', 'c', 'd'];
        let rights = ['f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'p'];
        let mut subrules = String::new();
        for &l in &lefts {
            for &r in &rights {
                subrules.push_str(&format!(
                    r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence /></PhoneticOutput><Environment>
<LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="s_{l}" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
<RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="s_{r}" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
</Environment></PhonologicalSubrule>"#
                ));
            }
        }
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>OversizedIterDel</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr" multipleApplicationOrder="leftToRightIterative"><Name>r</Name>
<PhoneticInput><PhoneticSequence><Segment segment="s_t" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>{subrules}</PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le0" partOfSpeech="posN"><Allomorphs><Allomorph id="al0"><PhoneticShape>atf</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M0</MorphemeId><Gloss>atf</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
            seg_defs("aeiouybcdfghjklmnpqrstxz")
        );
        let g = pg_grammar::load(&xml).expect("grammar loads");
        let PhonRuleDef::Rewrite(orig) = &g.prules[0] else {
            panic!("expected rewrite rule");
        };
        let (widened_rule, did_widen) = widen_for_size(&g, orig);
        assert!(did_widen);
        assert_eq!(widened_rule.subrules.len(), 9);
        assert!(widened_rule
            .subrules
            .iter()
            .all(|s| s.left_env.is_none() && s.right_env.is_some()));

        let (yes, widened_count) = screen_accepts(&g, "af");
        assert!(yes);
        assert_eq!(widened_count, 1);
        // Deleting `t` before `z` (never in any right env) must still be rejected.
        let xml2 = xml.replace(
            "<PhoneticShape>atf</PhoneticShape>",
            "<PhoneticShape>atz</PhoneticShape>",
        );
        let g2 = pg_grammar::load(&xml2).expect("grammar loads");
        assert!(!screen_accepts(&g2, "az").0);
    }
}
