use super::agreement::{environment_bindings, match_binding_environment, Bindings};
use super::deletion::{Ends, Pass};
use super::mut_shape::full_mask;
use crate::bridge::{AgreementNode, PatternBridge, VarOccur};
use pg_fst::{
    CompileInput, CompileNode, Direction, Fst, FstResult, Segment, Transduce, ENTIRE_MATCH,
};
use pg_grammar_model::chardef::{CharDefKind, CharDefTable};
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{Grammar, NaturalClass, Pattern, PatternNode, TableId};

/// Compile a lane sequence (DOCUMENT order) to a target FST traversed in `dir`; the `RightToLeft` reversal must happen HERE because `pg_fst` never reorders internally, unlike C#'s matcher.
pub(super) fn compile_lane_fst(lanes_seq: &[Vec<u64>], dir: Direction, deterministic: bool) -> Fst {
    let mut nodes: Vec<CompileNode> = lanes_seq
        .iter()
        .map(|l| CompileNode::Constraint(l.clone()))
        .collect();
    if dir == Direction::RightToLeft {
        nodes.reverse();
    }
    CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile_with_direction(dir)
}

/// `compile_lane_fst`, but wraps each row in a named group ("g0".."g{N-1}", stable across the right-to-left reorder) so a caller can recover which segment each row consumed; only a group's START offset is trustworthy, since an Optional-skip during traversal can widen a group's END tag instead.
pub(super) fn compile_lane_fst_grouped(
    lanes_seq: &[Vec<u64>],
    dir: Direction,
    deterministic: bool,
) -> (Fst, Vec<String>) {
    let names: Vec<String> = (0..lanes_seq.len()).map(|i| format!("g{i}")).collect();
    let mut nodes: Vec<CompileNode> = lanes_seq
        .iter()
        .zip(&names)
        .map(|(l, name)| CompileNode::Group {
            name: name.clone(),
            children: vec![CompileNode::Constraint(l.clone())],
        })
        .collect();
    if dir == Direction::RightToLeft {
        nodes.reverse(); // physical traversal order only -- each Group node keeps its own `name`.
    }
    let fst = CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile_with_direction(dir);
    (fst, names)
}

/// Shared width-mismatch guard. A nondeterministic match over a `segs` sequence containing Optional
/// segments can report an `ENTIRE_MATCH` span WIDER than the pattern that matched: the traversal's
/// "skip the next Optional annotation" branch reuses the same arc two segments ahead, and the
/// registers it writes record the skipped segment's extent too. Any call site that then indexes a
/// per-pattern-position array positionally must reject such a span first — for `ana_epenthesis`
/// that means a silent wrong mutation, for synthesis an out-of-bounds panic. A
/// too-narrow span cannot occur, since every arc consumes at least one segment, hence equality.
///
/// **Residual.** The guard assumes a tight, exactly-`pattern_len`-wide alternative always survives
/// alongside the over-wide one. That is false when an earlier rule's unapply has interposed an
/// Optional segment between every candidate pair of this pattern's real target positions — then no
/// tight alternative exists and the match is lost. `ana_feature` and `ana_narrow_general` instead
/// recover their rows through `compile_lane_fst_grouped`'s per-row captures; other positional
/// callers remain exposed in principle.
///
/// **A bounded `Quantifier` spanning the whole LHS or RHS is deliberately unsupported.** Such a
/// pattern has one node whatever its min/max, so every caller's plain node count rejects any real
/// match wider than one segment, and the quantifier's grouping is invisible to this machinery
/// rather than merely mis-measured. There is no C# behavior to converge on: its rule-spec
/// constructors cast every LHS/RHS child to a constraint type that a quantifier does not inherit
/// from, so C# throws on load for the same shape, even though its own DTD and loader permit it.
/// Loading it without crashing is the deliberate choice. Environments are the contrasting case —
/// there a quantifier is a pure existence test with no positional array, C# handles it, and so
/// does this module.
#[inline]
pub(crate) fn width_matches(target_nodes: &[usize], pattern_len: usize) -> bool {
    target_nodes.len() == pattern_len
}

/// All match spans (in segment-position space) of `fst` over `segs`, sorted ascending, deduped.
pub(crate) fn all_spans(fst: &Fst, segs: &[Segment]) -> Vec<(usize, usize)> {
    if segs.is_empty() {
        return Vec::new();
    }
    let results = Transduce::new(fst, segs).all_matches();
    let mut spans: Vec<(usize, usize)> = results
        .iter()
        .filter_map(|r| fst.get_offsets(ENTIRE_MATCH, &r.registers))
        .map(|(a, b)| (a as usize, b as usize))
        .collect();
    spans.sort_unstable();
    spans.dedup();
    spans
}

/// Finds each target row's real segment position despite Optional skips.
pub(super) fn grouped_target_positions(
    target: &Fst,
    names: &[String],
    segs: &[Segment],
) -> Vec<Vec<usize>> {
    let rtl = target.direction() == Direction::RightToLeft;
    let mut rows: Vec<_> = Transduce::new(target, segs)
        .all_matches()
        .iter()
        .map(|r| {
            names
                .iter()
                .map(|name| {
                    let pos = read_position(target, name, &r.registers, rtl)
                        .unwrap_or_else(|| panic!("target capture {name} was not resolved"));
                    let pos = usize::try_from(pos)
                        .expect("target capture must identify a nonnegative node");
                    assert!(
                        pos < segs.len(),
                        "target capture {name} exceeds the segment sequence"
                    );
                    pos
                })
                .collect::<Vec<_>>()
        })
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

/// The segment a one-segment target capture read. A capture opens at the start of the annotation after the previous read and closes at the end of its own read, so it spans one segment, or two when the read skipped an optional segment after it (the segment is the first); when the read is a star read again, it opens after the star and has no width, and its closing end names the segment.
pub(super) fn read_position(
    target: &Fst,
    name: &str,
    registers: &[pg_fst::Register],
    rtl: bool,
) -> Option<i32> {
    let tag = target.group_tag(name)? as usize;
    let open = registers[tag * 2];
    let close = registers[(tag + 1) * 2 + 1];
    if !(open.has && close.has) {
        return None;
    }
    let (a, b) = if rtl {
        (close.offset, open.offset)
    } else {
        (open.offset, close.offset)
    };
    // A read with width names its segment by its start, one without by its end.
    Some(if (b > a) != rtl { a } else { b - 1 })
}

/// `all_spans`, reordered to the direction-side-first scan order an Iterative pick-one-then-rescan loop needs; keyed off `target.direction()` so synthesis (compiled in the rule's direction) and analysis (compiled reversed) both scan correctly through one function.
pub(super) fn ordered_spans(target: &Fst, segs: &[Segment]) -> Vec<(usize, usize)> {
    let mut spans = all_spans(target, segs);
    if target.direction() == Direction::RightToLeft {
        spans.reverse();
    }
    spans
}

/// A compiled environment, already lifted from a model `Pattern` with its anchors as flags. Also
/// serves `crate::validity`'s allomorph-environment gate, which needs the same anchored
/// suffix/prefix matching — one shared XML shape feeds both.
pub(crate) struct EnvFst {
    pub(super) fst: Fst,
    pub(super) anchor_start: bool,
    pub(super) anchor_end: bool,
    /// The compiled pattern nodes where `binding_nodes` does not hold them; read them through [`Self::pattern`].
    pub(super) unbound_nodes: Vec<AgreementNode>,
    /// The env is a bare word-boundary anchor (`#`) with no segment constraints.
    pub(super) only_anchor: bool,
    pub(super) node_vars: Vec<Vec<VarOccur>>,
    /// The capture-group name for each var-bearing `node_vars` entry (`None` if unwrapped); recovers which segment a quantifier elsewhere in the pattern let that node consume, since compilation erases variable-governed lanes before the FST is built and C# needs no such recovery (its arcs bind variables live).
    pub(super) group_names: Vec<Option<String>>,
    pub(super) agreement: Option<Vec<AgreementNode>>,
    pub(super) binding_nodes: Option<Vec<AgreementNode>>,
    pub(super) defaults: Vec<(usize, u64, u64)>,
    /// `(feature, full mask, sentinel bit)` per feature; an allomorph environment gives a segment lacking the feature the sentinel, so a pinned value fails as in C# subsumption.
    pub(super) absent_sentinels: Vec<(usize, u64, u64)>,
    /// Per pinned feature, the distinct value sets the allomorph environment pins; `env_input` recodes a segment's lane to the sets it lies inside, so a segment with several values passes only a pin that contains all of them, as in C# subsumption.
    pub(super) containment: Vec<crate::bridge::ContainmentTable>,
    pub(super) synthesis: bool,
}

/// Compile a rewrite synthesis environment with C#'s segment-boundary-anchor filter and
/// subsumption matching. Analysis and allomorph environments use their own constructors.
pub(crate) fn compile_env(g: &Grammar, table_id: TableId, env: Option<&Pattern>) -> Option<EnvFst> {
    compile_env_impl(g, table_id, env, false, false, true)
}

/// Allomorph environments use the identity lane carried by `crate::morph::transfer::segs_of`.
/// Rewrite environments use `compile_env` and its featureless literal encoding instead.
///
/// The split is not merely about precision. Allomorph environments feed the disjunctive re-check,
/// where an environment that OVER-matches flips into wrongly REJECTING the word — a passed-over
/// allomorph "matching" spuriously kills every parse through it.
pub(crate) fn compile_env_allomorph(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
) -> Option<EnvFst> {
    compile_env_impl(g, table_id, env, false, true, false)
}

/// Compile an environment for phonological **analysis**, stripping boundary constraints as C#'s
/// analysis subrule spec does.
///
/// The analysis matcher's filter admits segments and anchors only, so a boundary node never reaches
/// the traversal at all and a literal boundary constraint left in the pattern could never match. C#
/// drops the constraint entirely, which — with its matcher transparently stepping over physical
/// boundaries mid-traversal — makes a morpheme boundary invisible during analysis-side environment
/// matching: "delete before a boundary then `a`" degenerates to "the next real segment is `a`".
///
/// This port's `ana_*` functions mirror the same filter by building their match universe with
/// boundaries excluded. Without this stripping, any analysis subrule whose environment mentions a
/// morpheme boundary silently fails every time.
pub(crate) fn compile_env_analysis(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
) -> Option<EnvFst> {
    compile_env_impl(g, table_id, env, true, false, false)
}

fn compile_env_impl(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
    strip_boundaries: bool,
    id_lane: bool,
    synthesis: bool,
) -> Option<EnvFst> {
    try_compile_env_impl(
        g,
        table_id,
        env,
        strip_boundaries,
        id_lane,
        synthesis,
        &[],
        false,
        false,
    )
    .expect("environment compiles")
}

/// `compile_env` for an untrusted pattern (query text rather than a loaded grammar): a bridge failure comes back as `Err` instead of a panic. `extra_classes` are the classes the pattern defines itself, numbered after the grammar's own.
pub(crate) fn try_compile_env(
    g: &Grammar,
    table_id: TableId,
    env: &Pattern,
    extra_classes: &[NaturalClass],
    listed_exact: bool,
) -> Result<Option<EnvFst>, String> {
    try_compile_env_impl(
        g,
        table_id,
        Some(env),
        false,
        false,
        true,
        extra_classes,
        false,
        listed_exact,
    )
    .map_err(|e| e.to_string())
}

/// `try_compile_env` whose segment test is the one rule application compiles for a rule's target (`lhs_fst`): features decide, and identity only on a featureless grammar. A segment the engine's target FST accepts is accepted here, so the matcher never under-matches the engine.
pub(crate) fn try_compile_env_as_engine(
    g: &Grammar,
    table_id: TableId,
    env: &Pattern,
    extra_classes: &[NaturalClass],
) -> Result<Option<EnvFst>, String> {
    try_compile_env_impl(
        g,
        table_id,
        Some(env),
        false,
        false,
        true,
        extra_classes,
        true,
        false,
    )
    .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn try_compile_env_impl(
    g: &Grammar,
    table_id: TableId,
    env: Option<&Pattern>,
    strip_boundaries: bool,
    id_lane: bool,
    synthesis: bool,
    extra_classes: &[NaturalClass],
    engine_target: bool,
    listed_exact: bool,
) -> Result<Option<EnvFst>, crate::bridge::BridgeError> {
    let Some(env) = env else { return Ok(None) };
    let stripped;
    let nodes: &[PatternNode] = if strip_boundaries {
        let table = &g.char_tables[table_id.0 as usize];
        stripped = strip_boundary_nodes(table, &env.nodes);
        &stripped
    } else {
        &env.nodes
    };
    if nodes.is_empty() {
        return Ok(None); // C#: an empty (or fully boundary-stripped) environment pattern installs no matcher.
    }
    let owned_pattern;
    let pat_ref: &Pattern = if strip_boundaries {
        owned_pattern = Pattern {
            nodes: nodes.to_vec(),
        };
        &owned_pattern
    } else {
        env
    };
    // Only analysis strips boundaries, and C# matches its environments nondeterministically: a determinized arc's negated conditions reject a segment analysis has widened.
    let bridge = PatternBridge::new(g)
        .with_table(table_id)
        .with_extra_classes(extra_classes)
        .listed_exact(listed_exact)
        .id_lane(id_lane)
        .deterministic(!strip_boundaries);
    let bridge = if engine_target {
        bridge.strrep(true)
    } else {
        bridge.identity_lanes(!id_lane || crate::bridge::id_lane_width(g, table_id).is_none())
    };
    let mut compiled = bridge.compile_pattern(pat_ref)?;
    let only_anchor = compiled.top_level_len == 0 && (compiled.anchor_start || compiled.anchor_end);
    let agreement = compiled
        .agreement_nodes
        .iter()
        .any(AgreementNode::has_repeated_vars)
        .then(|| compiled.agreement_nodes.clone());

    // Wrap each var-bearing top-level node in a named capture group so its matched segment is recoverable independent of any quantifier elsewhere in the pattern; see `EnvFst::group_names`.
    let containment = if id_lane {
        compiled.encode_containment(g)
    } else {
        Vec::new()
    };
    let group_names: Vec<Option<String>> = compiled
        .node_vars
        .iter()
        .enumerate()
        .map(|(i, occs)| {
            if occs.is_empty() {
                None
            } else {
                Some(format!("av{i}"))
            }
        })
        .collect();
    for (i, name) in group_names.iter().enumerate() {
        if let Some(name) = name {
            let child = std::mem::replace(
                &mut compiled.input.nodes[i],
                CompileNode::Constraint(Vec::new()),
            );
            compiled.input.nodes[i] = CompileNode::Group {
                name: name.clone(),
                children: vec![child],
            };
        }
    }

    let (binding_nodes, unbound_nodes) = if synthesis || compiled.uses_alpha_vars {
        (Some(compiled.agreement_nodes), Vec::new())
    } else {
        (None, compiled.agreement_nodes)
    };

    Ok(Some(EnvFst {
        fst: compiled
            .input
            .compile_with_direction(Direction::LeftToRight),
        anchor_start: compiled.anchor_start,
        anchor_end: compiled.anchor_end,
        only_anchor,
        node_vars: compiled.node_vars,
        group_names,
        agreement,
        binding_nodes,
        unbound_nodes,
        synthesis,
        containment,
        absent_sentinels: if id_lane {
            (0..g.phon_features.len())
                .filter_map(|f| {
                    let full = full_mask(g, f);
                    let outside = !full;
                    (outside != 0).then(|| (f, full, outside & outside.wrapping_neg()))
                })
                .collect()
        } else {
            Vec::new()
        },
        defaults: if id_lane {
            Vec::new()
        } else {
            (0..g.phon_features.len())
                .filter_map(|f| {
                    g.phon_features
                        .default_bits(FlatIndex(f as u32))
                        .map(|bits| (f, full_mask(g, f), bits))
                })
                .collect()
        },
    }))
}

impl EnvFst {
    /// The compiled pattern nodes, in document order.
    pub(super) fn pattern(&self) -> &[AgreementNode] {
        self.binding_nodes.as_deref().unwrap_or(&self.unbound_nodes)
    }

    /// Every `(start, end)` span (half-open, in `segs` positions) where this pattern matches anywhere in `segs`, honouring its `#` anchors; sorted ascending and deduped. The query seam of `crate::pattern_match`; alpha-variable agreement is not resolved here.
    pub(crate) fn find_spans(&self, segs: &[Segment]) -> Vec<(usize, usize)> {
        if self.only_anchor {
            let all_optional = |s: &[Segment]| s.iter().all(|x| x.optional);
            return match (self.anchor_start, self.anchor_end) {
                (true, true) if all_optional(segs) => vec![(0, segs.len())],
                (true, false) => vec![(0, 0)],
                (false, true) => vec![(segs.len(), segs.len())],
                _ => Vec::new(),
            };
        }
        if segs.is_empty() {
            return Vec::new();
        }
        let input = env_input(self, segs);
        let results = Transduce::new(&self.fst, input)
            .anchored(self.anchor_start, self.anchor_end)
            .all_matches();
        let mut spans: Vec<(usize, usize)> = results
            .iter()
            .filter_map(|r| self.fst.get_offsets(ENTIRE_MATCH, &r.registers))
            .map(|(a, b)| (a as usize, b as usize))
            .collect();
        spans.sort_unstable();
        spans.dedup();
        spans
    }
}

pub(super) fn env_input<'a>(env: &EnvFst, segs: &'a [Segment]) -> std::borrow::Cow<'a, [Segment]> {
    if env.defaults.is_empty() && env.absent_sentinels.is_empty() && env.containment.is_empty() {
        return std::borrow::Cow::Borrowed(segs);
    }
    let mut input = segs.to_vec();
    for segment in &mut input {
        for &(feature, full, sentinel) in &env.absent_sentinels {
            if segment.lanes.get(feature) == Some(&full)
                && !segment.explicit_full.contains(&(feature as u32))
            {
                segment.lanes[feature] = sentinel;
            }
        }
        for (feature, sets) in &env.containment {
            // An all-ones lane is a feature-less shape's padding (the guessed-root and validity gates build root allomorph shapes with no feature lanes on purpose), which means features are ignored, so it keeps matching any pin as it did before #634. No debug assert can hold here: those gates reach this loop with such shapes, and every shape built from character definitions carries the feature's full mask or a narrower set instead.
            if let Some(lane) = segment.lanes.get_mut(*feature).filter(|l| **l != u64::MAX) {
                let value = *lane;
                *lane = sets
                    .iter()
                    .enumerate()
                    .filter(|(_, set)| value & !**set == 0)
                    .fold(crate::bridge::CONTAIN_RESERVED, |bits, (j, _)| {
                        bits | 1 << j
                    });
            }
        }
        for &(feature, mask, default) in &env.defaults {
            if segment.lanes.get(feature) == Some(&mask)
                && !segment.explicit_full.contains(&(feature as u32))
            {
                segment.lanes[feature] = default;
            }
        }
    }
    std::borrow::Cow::Owned(input)
}

/// C# `DeepCloneExceptBoundaries`: drops nodes denoting a literal boundary char-def, recursing into quantifiers; a pre-segmented `Segments` node could embed a boundary too, but that shape only occurs on allomorphs, which take the unstripped `compile_env` path instead.
fn strip_boundary_nodes(table: &CharDefTable, nodes: &[PatternNode]) -> Vec<PatternNode> {
    nodes
        .iter()
        .filter_map(|n| match n {
            PatternNode::CharDef(cd) if table.get(*cd).kind() == CharDefKind::Boundary => None,
            PatternNode::Quantifier { min, max, children } => {
                let filtered = strip_boundary_nodes(table, children);
                if filtered.is_empty() {
                    None
                } else {
                    Some(PatternNode::Quantifier {
                        min: *min,
                        max: *max,
                        children: filtered,
                    })
                }
            }
            other => Some(other.clone()),
        })
        .collect()
}

/// Left environment holds iff some suffix of `segs[0..left_end]`, ending adjacent to the target,
/// matches the env; a bare `#` left env holds iff the target is at the word start.
///
/// The nested `Option` is so `resolve_bindings` can reuse this same traversal's registers instead
/// of re-running the FST. Outer `None` means the environment failed — reject the candidate;
/// `Some(None)` means none was authored, a vacuous pass with nothing to bind; `Some(Some(r))` means
/// matched, with `r.registers` holding the capture groups.
pub(crate) fn left_env_match(
    env: &Option<EnvFst>,
    segs: &[Segment],
    left_end: usize,
) -> Option<Option<Vec<FstResult>>> {
    let Some(env) = env else { return Some(None) };
    left_env_match_ref(env, segs, left_end)
}

fn left_env_match_ref(
    env: &EnvFst,
    segs: &[Segment],
    left_end: usize,
) -> Option<Option<Vec<FstResult>>> {
    if env.only_anchor {
        // C#'s anchored traversal skips Optional annotations, so only optional segments may precede the target.
        return segs[..left_end].iter().all(|s| s.optional).then_some(None);
    }
    if left_end == 0 {
        return empty_env_match(env);
    }
    let slice = env_input(env, &segs[..left_end]);
    let traversal = Transduce::new(&env.fst, slice).anchored(env.anchor_start, true);
    env_matches(env, traversal).or_else(|| {
        // The traversal seeds no position beside the target, so an all-optional pattern matching nothing there is tested here.
        (!env.anchor_start || segs[..left_end].iter().all(|s| s.optional))
            .then(|| empty_env_match(env))
            .flatten()
    })
}

/// Bool projection of `left_env_match` for callers that don't need alpha-variable bindings
/// (the narrow/epenthesis rule shapes, whose reference-grammar instances use no variables).
pub(crate) fn left_env_ok(env: &Option<EnvFst>, segs: &[Segment], left_end: usize) -> bool {
    left_env_match(env, segs, left_end).is_some()
}

/// Right environment holds iff a prefix of `segs[right_start..]`, starting adjacent to the target,
/// matches the env; a bare `#` right env holds iff the target is at the word end. See
/// `left_env_match` for the nested-`Option` shape.
pub(crate) fn right_env_match(
    env: &Option<EnvFst>,
    segs: &[Segment],
    right_start: usize,
) -> Option<Option<Vec<FstResult>>> {
    let Some(env) = env else { return Some(None) };
    right_env_match_ref(env, segs, right_start)
}

fn right_env_match_ref(
    env: &EnvFst,
    segs: &[Segment],
    right_start: usize,
) -> Option<Option<Vec<FstResult>>> {
    if env.only_anchor {
        // Mirror of `left_env_match`: a re-inserted Optional segment after the target must not hide the word end.
        return segs[right_start.min(segs.len())..]
            .iter()
            .all(|s| s.optional)
            .then_some(None);
    }
    if right_start >= segs.len() {
        return empty_env_match(env);
    }
    let slice = env_input(env, &segs[right_start..]);
    let traversal = Transduce::new(&env.fst, slice).anchored(true, env.anchor_end);
    env_matches(env, traversal).or_else(|| {
        // The traversal seeds no position at the word end, so a pattern matching nothing before it is tested here.
        (env.anchor_end && segs[right_start..].iter().all(|s| s.optional))
            .then(|| empty_env_match(env))
            .flatten()
    })
}

fn env_matches(env: &EnvFst, traversal: Transduce<'_>) -> Option<Option<Vec<FstResult>>> {
    let matches = if env.agreement.is_some() {
        traversal.all_matches()
    } else {
        traversal.first_match().into_iter().collect()
    };
    (!matches.is_empty()).then_some(Some(matches))
}

fn empty_env_match(env: &EnvFst) -> Option<Option<Vec<FstResult>>> {
    env.fst.states()[env.fst.start() as usize]
        .accepting
        .then(|| Some(Vec::new()))
}

/// Bool projection of `right_env_match` for callers that don't need alpha-variable bindings.
pub(crate) fn right_env_ok(env: &Option<EnvFst>, segs: &[Segment], right_start: usize) -> bool {
    right_env_match(env, segs, right_start).is_some()
}

// Variable-bearing environments must wait for target bindings; variable-free ones retain the FST path.
pub(super) fn left_env_match_for_binding(
    env: &Option<EnvFst>,
    segs: &[Segment],
    end: usize,
) -> Option<Option<Vec<FstResult>>> {
    if env.as_ref().is_some_and(|env| env.binding_nodes.is_some()) {
        Some(None)
    } else {
        left_env_match(env, segs, end)
    }
}

pub(super) fn right_env_match_for_binding(
    env: &Option<EnvFst>,
    segs: &[Segment],
    start: usize,
) -> Option<Option<Vec<FstResult>>> {
    if env.as_ref().is_some_and(|env| env.binding_nodes.is_some()) {
        Some(None)
    } else {
        right_env_match(env, segs, start)
    }
}

// Bind alpha variables in target, left-environment, then right-environment order.

pub(crate) fn independent_env_ok(
    g: &Grammar,
    env: Option<&EnvFst>,
    segs: &[Segment],
    boundary: usize,
    reverse: bool,
) -> bool {
    let Some(compiled) = env else {
        return true;
    };
    if let Some(nodes) = &compiled.binding_nodes {
        let input = if reverse {
            &segs[..boundary]
        } else {
            &segs[boundary..]
        };
        match_binding_environment(
            g,
            compiled,
            nodes,
            input,
            reverse,
            Pass::Synthesis,
            &Bindings::default(),
            &mut Some,
        )
        .is_some()
    } else if reverse {
        left_env_match_ref(compiled, segs, boundary).is_some()
    } else {
        right_env_match_ref(compiled, segs, boundary).is_some()
    }
}

/// Whether the target span `[start, end)` of `segs` has both environments, checked as a rule application checks them, with `bindings` (the target's alpha variables, from [`bind_exact_span`](super::agreement::bind_exact_span)) already bound; a side that is `None` holds. The query seam of `crate::pattern_match` for `target / left _ right`.
pub(crate) fn environment_holds(
    g: &Grammar,
    segs: &[Segment],
    start: usize,
    end: usize,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    bindings: Bindings,
) -> bool {
    environment_bindings(
        g,
        segs,
        Ends::whole(start, end),
        Pass::Synthesis,
        left,
        right,
        bindings,
    )
    .is_some()
}

impl EnvFst {
    /// Whether the pattern holds an alpha variable, which the compiled FST cannot bind, so its spans are a superset until [`bind_exact_span`](super::agreement::bind_exact_span) confirms them.
    pub(crate) fn uses_alpha(&self) -> bool {
        self.binding_nodes
            .as_ref()
            .is_some_and(|nodes| nodes.iter().any(AgreementNode::has_vars))
    }
}
