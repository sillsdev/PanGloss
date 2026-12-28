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
//! An iterative deletion subrule is built with both environments dropped: HC rescans the edited
//! string after each deletion, so an environment that holds only after an earlier deletion is outside
//! the one-pass net (plan section 19.x, option b). That costs precision, never recall. A simultaneous
//! deletion reads its environments on the unchanged input and keeps them.

use std::collections::BTreeSet;

use foma::options::FomaOptions;
use foma::types::{Fsm, EPSILON, IDENTITY, UNKNOWN};
use pg_cascade::layer::{Layer, LayerScratch};
use pg_cascade::{
    BuildMeter, BuildRefused, BuildStop, Input, Interrupt, NfaBuilder, NfaLayer, Output, TokenSet,
};
use pg_grammar::model::{
    Grammar, MorphRuleDef, OutputAction, PatternNode, PhonRuleDef, RewriteMode, RewriteRuleDef,
};

use super::refusal::{construct, BuildError, Refusal};
use crate::cascade_parts::{CascadeParts, PrivateRow};
use crate::lower::is_free_insertion_rule;
use crate::meter::Meter;
use crate::replace::PhonologyLoweringError;

const PUA_BASE: u32 = 0xE000;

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

/// The rule with iterative deletion environments dropped; a simultaneous rule reads them on its unchanged input and keeps them.
fn widened(r: &RewriteRuleDef) -> RewriteRuleDef {
    let mut w = synthesis_view(r);
    for s in &mut w.subrules {
        if r.mode == RewriteMode::Iterative && s.rhs.nodes.is_empty() && !r.lhs.nodes.is_empty() {
            s.left_env = None;
            s.right_env = None;
        }
    }
    w
}

/// Whether the layer is built from the rule without its environments (iterative epenthesis, iterative deletion) that the rule has.
fn dropped_environments(r: &RewriteRuleDef) -> bool {
    let has_env = r
        .subrules
        .iter()
        .any(|s| s.left_env.is_some() || s.right_env.is_some());
    let iterative = r.mode == RewriteMode::Iterative;
    let epenthesis = is_free_insertion_rule(r);
    let deletion =
        iterative && !r.lhs.nodes.is_empty() && r.subrules.iter().any(|s| s.rhs.nodes.is_empty());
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
}

impl PhonNets {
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

/// The rewrite rules of every stratum as the cascade's joint closure sees them (iterative deletion environments dropped), in cascade order; the one list [`compile_nets`] and the environment witness both close the rows under.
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
    let list = rewrites_of(g);
    if list.is_empty() && !has_morphology_rows(g) {
        return Ok(None);
    }
    let widened: Vec<PhonRuleDef> = closure_rules(g)?
        .into_iter()
        .map(PhonRuleDef::Rewrite)
        .collect();
    let refs: Vec<&PhonRuleDef> = widened.iter().collect();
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
                        "foma phase of phonology rule {}: {why}; the rule nets are laid over {} alphabet rows ({} attested)",
                        at.rule, at.rows, at.attested
                    ),
                    None => format!("foma phase of phonology rule {}: {why}", names()),
                };
                return Err(budget_error(detail));
            }
            return Err(lowering_refusal(&err.error));
        }
    };
    if parts.rules.len() != list.len() {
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
        .map(|(_, _, r)| {
            dropped_environments(r)
                .then(|| parts.site_net(&opts, g, &synthesis_view(r), &site_meter))
                .flatten()
        })
        .collect();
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
