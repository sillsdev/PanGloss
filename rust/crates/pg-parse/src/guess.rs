//! The guesser's node matcher (P11 §4.3): a faithful, literal port of C#
//! `Morpher.MatchNodesWithPattern` (`Morpher.cs:597-625`) + the rendering half of
//! `Morpher.LexicalGuess` (`Morpher.cs:522-590` step 3, `match.ToString(table, false)`,
//! `HermitCrabExtensions.cs:251-270`).
//!
//! **Why not `pg-fst`.** C# itself does not route this through its `Matcher`/`Pattern` engine
//! — "the Matcher doesn't preserve the unifications of the nodes" (`Morpher.cs:138-140`) — and
//! this port follows: `match_nodes_with_pattern` is a direct recursive walk over a small
//! resolved node view (`GuessNode`), never through `pg_fst`'s FSA/pattern-compile machinery.
//! (The design doc's §3 blesses reuse of pure lane-arithmetic — this module keeps its own tiny
//! `unify_lanes`/`unify_cd_set` helpers rather than importing `pg_fst::lanes`, so there is no
//! dependency edge onto the FST engine from this file at all, not even an arithmetic one.)
//!
//! `GuessNode` is built from a `Shape`'s INTERIOR nodes — segments AND boundaries (anchors
//! excluded; they are not `ShapeNode`s in C#) — via `nodes_of`. This is the crucial difference
//! from `root_trie.rs`'s trie-edge builders, which filter to `Segment` nodes only: §1.3 step 2
//! is explicit that `MatchNodesWithPattern`'s `nodes` parameter is **every** node of the analysis
//! shape, boundaries included (they only drop out later, at `render_match` time, mirroring
//! `match.ToString(table, false)`'s `includeBdry = false`).
//!
//! Unification of an input node against a pattern node (`unify_shape_nodes`) is `root_trie.rs::
//! edge_matches`'s same shape of predicate — kind equality (the `Type` feature, which the trie
//! never needed since it pre-filters to segments), identity (concrete `char_def` equality /
//! `CdSet` membership / `NO_CHAR_DEF`-query wildcard), and phonological-lane unifiability — but
//! genuinely UNIFIES (narrows) rather than just checking compatibility: the returned node's
//! identity and lanes are the intersection of both sides, because a narrowed node is exactly what
//! `render_match` needs to pick the right candidate representations later (§4.3's "the
//! narrowing matters for rendering").

use std::rc::Rc;

use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::model::{AllomorphId, Grammar, LexEntryId, MorphemeId};
use pg_rules::shape_feat::segment_with_features;
use pg_rules::trace::{TraceHandle, TraceSink};
use pg_rules::word::{GuessedRoot, MorphRecord, SuppliedRootData, Word};
use pg_shape::{CdSet, NodeKind, Shape, NO_CHAR_DEF};
use rustc_hash::FxHashSet as HashSet;
use unicode_normalization::UnicodeNormalization;

use crate::morpher::{root_applies, supplied_word};
use crate::surface::{matching_cd_reps_for_node, matching_reps_for_node};

/// A resolved, table-independent view of one shape node — the `(kind, char_def, lanes, cd_set,
/// optional, iterative, deleted)` tuple §4.3 calls for. Built from a `Shape`'s interior nodes by
/// `nodes_of`; also the type `match_nodes_with_pattern` both consumes and produces (a matched
/// node may be a freshly unified value, not one of the original shape's own nodes).
#[derive(Clone, Debug, PartialEq)]
pub struct GuessNode {
    pub kind: NodeKind,
    /// `NO_CHAR_DEF` for an abstract (class-derived) node; a concrete char-def id otherwise. The
    /// `StrRep` analog, exactly `root_trie.rs`'s convention.
    pub char_def: u32,
    pub lanes: Vec<u64>,
    /// Consulted only when `char_def == NO_CHAR_DEF` (a concrete node is an implicit singleton of
    /// its own `char_def`) — same convention as `Shape::node_cd_set`/`root_trie.rs::TrieEdge`.
    pub cd_set: CdSet,
    pub optional: bool,
    pub iterative: bool,
    /// Always `false` in this port: frozen `Shape`s never carry deleted nodes (repeatedly noted
    /// elsewhere in this crate/`pg-rules`). Kept as a field for fidelity with C#'s
    /// `ShapeNode.IsDeleted()` check at the one call site that reads it (`render_match`) and so
    /// a future deletion-bearing node source needs no signature change here.
    pub deleted: bool,
}

/// Table-derived lanes for a concrete `char_def`; empty for `NO_CHAR_DEF` or a zero-phon-feature table.
fn table_lanes(table: &CharDefTable, cd: u32, feat_width: usize) -> Vec<u64> {
    if cd == NO_CHAR_DEF || feat_width == 0 {
        return Vec::new();
    }
    table.get(CharDefId(cd)).matching_lanes()
}

/// Build the full node-view sequence of `shape`'s interior (§1.3 step 2: "inputNodes = ALL of the
/// analysis shape's nodes"). Mirrors `root_trie.rs::shape_search_segments`'s prefer-the-shape's-
/// own-lanes-when-feature-bearing convention (`shape.feat_width() == phon_features.len()`):
/// a live, feature-bearing analysis shape uses its own per-node lanes; a feature-less shape (every
/// lexical-pattern shape, loaded by `segment_with_patterns`, which never attaches phonological
/// lanes) falls back to resolving lanes from `table` by `char_def` — exactly like a root
/// allomorph's stored shape.
pub fn nodes_of(shape: &Shape, table: &CharDefTable, feat_width: usize) -> Vec<GuessNode> {
    let use_shape_lanes = feat_width > 0
        && (shape.feat_width() as usize == feat_width
            || shape.feat_width() as usize == feat_width + 1);
    let mut out = Vec::with_capacity(shape.len());
    for i in 0..shape.len() {
        let kind = shape.kind(i);
        if kind != NodeKind::Segment && kind != NodeKind::Boundary {
            continue; // anchors are not ShapeNodes in C#
        }
        let cd = shape.char_def(i);
        let lanes = if use_shape_lanes {
            shape.node_lanes(i).to_vec()
        } else {
            table_lanes(table, cd, feat_width)
        };
        let cd_set = match shape.node_cd_set(i) {
            pg_shape::EffectiveCdSet::Members(b) => CdSet::Members(b.clone()),
            pg_shape::EffectiveCdSet::Singleton(_) | pg_shape::EffectiveCdSet::Unrestricted => {
                CdSet::Unrestricted
            }
        };
        let flags = shape.flags(i);
        out.push(GuessNode {
            kind,
            char_def: cd,
            lanes,
            cd_set,
            optional: flags.is_optional(),
            iterative: flags.is_iterative(),
            deleted: false,
        });
    }
    out
}

/// Does `cd_set` admit char-def `id`?
fn cd_set_contains(cd_set: &CdSet, id: u32) -> bool {
    match cd_set {
        CdSet::Unrestricted => true,
        CdSet::Members(b) => b.contains(id),
    }
}

/// Unifies two `(char_def, cd_set)` identity dimensions to the narrowed identity, or `None` if incompatible.
fn unify_identity(a_cd: u32, a_set: &CdSet, b_cd: u32, b_set: &CdSet) -> Option<(u32, CdSet)> {
    match (a_cd != NO_CHAR_DEF, b_cd != NO_CHAR_DEF) {
        (true, true) => (a_cd == b_cd).then(|| (a_cd, CdSet::Unrestricted)),
        (true, false) => cd_set_contains(b_set, a_cd).then(|| (a_cd, CdSet::Unrestricted)),
        (false, true) => cd_set_contains(a_set, b_cd).then(|| (b_cd, CdSet::Unrestricted)),
        (false, false) => unify_cd_set(a_set, b_set).map(|s| (NO_CHAR_DEF, s)),
    }
}

/// Intersects two abstract identity sets (class-membership narrowing, not a phonological lane).
fn unify_cd_set(a: &CdSet, b: &CdSet) -> Option<CdSet> {
    match (a, b) {
        (CdSet::Unrestricted, CdSet::Unrestricted) => Some(CdSet::Unrestricted),
        (CdSet::Unrestricted, CdSet::Members(m)) | (CdSet::Members(m), CdSet::Unrestricted) => {
            Some(CdSet::Members(m.clone()))
        }
        (CdSet::Members(m1), CdSet::Members(m2)) => {
            let inter = m1.intersect(m2);
            if inter.count() == 0 {
                None
            } else {
                Some(CdSet::Members(inter))
            }
        }
    }
}

/// Lane-wise AND of two flat constraints (absent lane = unconstrained); `None` if any lane empties.
fn unify_lanes(a: &[u64], b: &[u64]) -> Option<Vec<u64>> {
    let n = a.len().max(b.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let av = a.get(i).copied().unwrap_or(u64::MAX);
        let bv = b.get(i).copied().unwrap_or(u64::MAX);
        let v = av & bv;
        if v == 0 {
            return None;
        }
        out.push(v);
    }
    Some(out)
}

/// Unifies one input node against one pattern node; a kind mismatch fails (`Morpher.cs:640-647`).
fn unify_shape_nodes(node: &GuessNode, pattern: &GuessNode) -> Option<GuessNode> {
    if node.kind != pattern.kind {
        return None;
    }
    let (char_def, cd_set) = unify_identity(
        node.char_def,
        &node.cd_set,
        pattern.char_def,
        &pattern.cd_set,
    )?;
    let lanes = unify_lanes(&node.lanes, &pattern.lanes)?;
    Some(GuessNode {
        kind: node.kind,
        char_def,
        lanes,
        cd_set,
        // Inert here: the recursion reads optional/iterative off the original pattern slice only, never off `prefix`.
        optional: false,
        iterative: false,
        deleted: false,
    })
}

/// `Morpher.MatchNodesWithPattern` (`Morpher.cs:597-625`): match `nodes` against `pattern` in
/// full — the whole `nodes` sequence must be consumed (`pattern.Count == p` only accepts when
/// `nodes.Count == n`; this is a whole-shape match, not a substring search). Input-side
/// `optional`/`iterative` flags are ignored (every input node must be consumed); only
/// pattern-side flags drive skip/repeat. Returns every matched node-list path (there can be more
/// than one, e.g. `([Seg])([Seg])`'s two ways to place a single real segment) — deduping the
/// rendered strings is the caller's job (`pg-parse::guess::lexical_guess`, P11 chunk 5), exactly
/// as the C# doc comment says: "It is up to the caller to eliminate duplicates."
pub fn match_nodes_with_pattern(nodes: &[GuessNode], pattern: &[GuessNode]) -> Vec<Vec<GuessNode>> {
    match_rec(nodes, pattern, 0, 0, false, &[])
}

/// `n`/`p` are cursors into nodes/pattern; `obligatory` suppresses a duplicate skip-after-iterate path; `prefix` is the matched-so-far list.
fn match_rec(
    nodes: &[GuessNode],
    pattern: &[GuessNode],
    n: usize,
    p: usize,
    obligatory: bool,
    prefix: &[GuessNode],
) -> Vec<Vec<GuessNode>> {
    if !pg_fst::work::consume() {
        return Vec::new();
    }
    let mut results = Vec::new();
    if p == pattern.len() {
        if n == nodes.len() {
            // We match because we are at the end of both the pattern and the nodes.
            results.push(prefix.to_vec());
        }
        return results;
    }
    if pattern[p].optional && !obligatory {
        // Try skipping this item in the pattern.
        results.extend(match_rec(nodes, pattern, n, p + 1, false, prefix));
    }
    if n == nodes.len() {
        // We fail to match because we are at the end of the nodes but not the pattern.
        return results;
    }
    let Some(new_node) = unify_shape_nodes(&nodes[n], &pattern[p]) else {
        // We fail because the pattern didn't match the node here.
        return results;
    };
    let mut new_prefix = prefix.to_vec();
    new_prefix.push(new_node);
    if pattern[p].iterative {
        // Try using this item in the pattern again.
        results.extend(match_rec(nodes, pattern, n + 1, p, true, &new_prefix));
    }
    // Try the remainder of the nodes against the remainder of the pattern.
    results.extend(match_rec(nodes, pattern, n + 1, p + 1, false, &new_prefix));
    results
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuessSpellingMode<'a> {
    FirstRepresentation,
    AsTyped(&'a str),
    RecoverUnderspecified(&'a str),
}

/// How a guessed stem is spelled where a node matches multiple character definitions or spellings.
/// Ordinary parses use `GuessSpelling::recover_underspecified` (or `GuessSpelling::FIRST_REPRESENTATION`
/// for direct callers seeking C#'s exact `FirstOrDefault()` rule). Only a `stems` guess parse (an
/// overlay with wildcard roots) spells as typed, and only this crate can build the non-default modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuessSpelling<'a>(GuessSpellingMode<'a>);

impl GuessSpelling<'static> {
    /// The first representation of the first matching character definition (`HermitCrabExtensions.cs:251-270`).
    pub const FIRST_REPRESENTATION: Self = GuessSpelling(GuessSpellingMode::FirstRepresentation);
}

impl<'a> GuessSpelling<'a> {
    /// The representation the typed `word` uses wins, so a proposed stem is written the way the word was (a dependent
    /// vowel sign stays a sign). A stems guess in this mode also leaves out the analysis word's optional nodes.
    pub(crate) fn as_typed(word: &'a str) -> Self {
        GuessSpelling(GuessSpellingMode::AsTyped(word))
    }

    /// Recover the input surface segment's matching `CharDef` **only** for underspecified nodes
    /// (those matching multiple distinct `CharDefId`s, e.g. left by vowel-harmony un-application),
    /// emitting that `CharDef`'s first authored representation. Single-`CharDef` nodes (including
    /// multi-representation ones) keep `GuessSpelling::FIRST_REPRESENTATION`.
    pub(crate) fn recover_underspecified(word: &'a str) -> Self {
        GuessSpelling(GuessSpellingMode::RecoverUnderspecified(word))
    }

    fn is_as_typed(self) -> bool {
        matches!(self.0, GuessSpellingMode::AsTyped(_))
    }
}

/// §1.3 step 3: `match.ToString(table, false)` (`HermitCrabExtensions.cs:251-270`, `includeBdry =
/// false`) — skip boundary and deleted nodes; per remaining node, the FIRST representation of the
/// FIRST table char-def whose kind/identity/lanes match (table document order). Delegates to
/// `surface::matching_reps_for_node`, the node-view-generalized core of `surface::
/// matching_str_reps` (P11 §4.3's refactor), so this is *exactly* the same rendering rule the
/// batch signature's surface column uses — no separate/duplicated predicate.
///
/// With `GuessSpelling::as_typed` the representation the typed word uses wins instead of the first, read left to
/// right through the typed word. With `GuessSpelling::recover_underspecified`, nodes that match multiple distinct
/// `CharDefId`s recover the matching `CharDef` from an anchored NFD alignment against the input word and emit that
/// `CharDef`'s first authored representation; single-`CharDef` nodes keep `FIRST_REPRESENTATION`.
pub fn render_match(
    table: &CharDefTable,
    matched: &[GuessNode],
    spelling: GuessSpelling<'_>,
) -> String {
    let typed = match spelling.0 {
        GuessSpellingMode::RecoverUnderspecified(word) => {
            return render_recover_underspecified(table, matched, word);
        }
        GuessSpellingMode::AsTyped(word) => Some(word),
        GuessSpellingMode::FirstRepresentation => None,
    };
    let mut out = String::new();
    // The typed text not yet matched: each node takes the spelling that occurs earliest in it (the longer on a tie, so a base letter never shadows its accented spelling), and the cursor moves past it.
    let mut rest = typed.unwrap_or("");
    for node in matched {
        if node.kind == NodeKind::Boundary || node.deleted {
            continue;
        }
        let reps = matching_reps_for_node(
            table,
            node.kind,
            node.char_def,
            &node.cd_set,
            &node.lanes,
            false,
        );
        let picked_typed = reps
            .iter()
            .filter_map(|rep| rest.find(*rep).map(|at| (at, *rep)))
            .min_by_key(|&(at, rep)| (at, std::cmp::Reverse(rep.len())));
        if let Some((at, rep)) = picked_typed {
            rest = &rest[at + rep.len()..];
        }
        let pick = picked_typed
            .map(|(_, rep)| rep)
            .or_else(|| reps.first().copied());
        if let Some(rep) = pick {
            out.push_str(rep);
        }
    }
    out
}

/// Maximum DP cell count (`nodes.len() * char_count`) for skip-allowing fallback alignment.
const RECOVER_DP_CELL_LIMIT: usize = 16_384;

struct AlignCandidate<'t> {
    char_def: CharDefId,
    rep: &'t str,
    rep_chars: usize,
}

struct AlignNode<'t> {
    first_rep: &'t str,
    multi_cd: bool,
    reps: Vec<AlignCandidate<'t>>,
}

fn first_authored_rep(table: &CharDefTable, cd: CharDefId) -> Option<&str> {
    table.get(cd).representations().first().map(String::as_str)
}

fn render_recover_underspecified(
    table: &CharDefTable,
    matched: &[GuessNode],
    word: &str,
) -> String {
    let mut out = String::new();
    let mut has_multi_cd = false;
    for node in matched {
        if node.kind == NodeKind::Boundary || node.deleted {
            continue;
        }
        let (nfd_pairs, multi_cd) = matching_cd_reps_for_node(
            table,
            node.kind,
            node.char_def,
            &node.cd_set,
            &node.lanes,
            true,
        );
        let Some(&(first_cd, _)) = nfd_pairs.first() else {
            continue;
        };
        let Some(first_rep) = first_authored_rep(table, first_cd) else {
            continue;
        };
        if multi_cd {
            has_multi_cd = true;
            break;
        }
        out.push_str(first_rep);
    }
    if !has_multi_cd {
        return out;
    }

    let mut nodes: Vec<AlignNode<'_>> = Vec::with_capacity(matched.len());
    for node in matched {
        if node.kind == NodeKind::Boundary || node.deleted {
            continue;
        }
        let (nfd_pairs, multi_cd) = matching_cd_reps_for_node(
            table,
            node.kind,
            node.char_def,
            &node.cd_set,
            &node.lanes,
            true,
        );
        let Some(&(first_cd, _)) = nfd_pairs.first() else {
            continue;
        };
        let Some(first_rep) = first_authored_rep(table, first_cd) else {
            continue;
        };
        let mut reps: Vec<AlignCandidate<'_>> = nfd_pairs
            .into_iter()
            .map(|(char_def, rep)| AlignCandidate {
                char_def,
                rep,
                rep_chars: rep.chars().count(),
            })
            .collect();
        // Longest rep first so a base letter never shadows an accented/digraph form; stable sort preserves table order.
        reps.sort_by_key(|cand| std::cmp::Reverse(cand.rep.len()));
        nodes.push(AlignNode {
            first_rep,
            multi_cd,
            reps,
        });
    }

    let input: String = word.nfd().collect();
    let aligned = match align_exact(&input, &nodes) {
        ExactAlign::Matched(picks) => Some(picks),
        ExactAlign::NoMatch => align_with_skips(&input, &nodes),
        ExactAlign::Stopped => None,
    };

    out.clear();
    for (i, node) in nodes.iter().enumerate() {
        let rep = if node.multi_cd {
            aligned
                .as_deref()
                .and_then(|picks| picks.get(i).copied().flatten())
                .and_then(|cd| first_authored_rep(table, cd))
                .unwrap_or(node.first_rep)
        } else {
            node.first_rep
        };
        out.push_str(rep);
    }
    out
}

enum ExactAlign {
    Matched(Vec<Option<CharDefId>>),
    NoMatch,
    Stopped,
}

/// Exact contiguous substring alignment of `nodes` inside NFD `input`, memoizing failed `(ipos, npos)` states.
fn align_exact(input: &str, nodes: &[AlignNode<'_>]) -> ExactAlign {
    let bytes = input.as_bytes();
    let mut failed: HashSet<(usize, usize)> = HashSet::default();
    let mut chosen: Vec<Option<CharDefId>> = Vec::with_capacity(nodes.len());

    for (start, _) in input.char_indices() {
        chosen.clear();
        let mut stopped = false;
        if match_exact_from(
            bytes,
            nodes,
            start,
            0,
            &mut failed,
            &mut chosen,
            &mut stopped,
        ) {
            return ExactAlign::Matched(chosen);
        }
        if stopped {
            return ExactAlign::Stopped;
        }
    }
    ExactAlign::NoMatch
}

fn match_exact_from(
    input: &[u8],
    nodes: &[AlignNode<'_>],
    ipos: usize,
    npos: usize,
    failed: &mut HashSet<(usize, usize)>,
    chosen: &mut Vec<Option<CharDefId>>,
    stopped: &mut bool,
) -> bool {
    if !pg_fst::work::consume() {
        *stopped = true;
        return false;
    }
    if npos == nodes.len() {
        return true;
    }
    if failed.contains(&(ipos, npos)) {
        return false;
    }
    for cand in &nodes[npos].reps {
        let rb = cand.rep.as_bytes();
        if input[ipos..].starts_with(rb) {
            chosen.push(Some(cand.char_def));
            if match_exact_from(
                input,
                nodes,
                ipos + rb.len(),
                npos + 1,
                failed,
                chosen,
                stopped,
            ) {
                return true;
            }
            chosen.pop();
            if *stopped {
                return false;
            }
        }
    }
    if failed.len() >= RECOVER_DP_CELL_LIMIT {
        *stopped = true;
        return false;
    }
    failed.insert((ipos, npos));
    false
}

#[derive(Clone, Copy)]
enum SkipStep {
    Done,
    SkipNode,
    SkipChar,
    Match { cd: CharDefId, next_ci: usize },
}

/// Bounded semi-global DP fallback minimizing `(node_skips + char_skips, char_skips)` with free leading/trailing input chars.
fn align_with_skips(input: &str, nodes: &[AlignNode<'_>]) -> Option<Vec<Option<CharDefId>>> {
    let m = nodes.len();
    let mut bounds: Vec<usize> = input.char_indices().map(|(i, _)| i).collect();
    let c = bounds.len();
    bounds.push(input.len());
    if m == 0 || c == 0 || m.saturating_mul(c) > RECOVER_DP_CELL_LIMIT {
        return None;
    }

    let bytes = input.as_bytes();
    let cols = c + 1;
    let size = (m + 1) * cols;
    let mut started = vec![(0usize, 0usize); size];
    let mut choice = vec![SkipStep::Done; size];

    for r in (0..m).rev() {
        for k in (0..=c).rev() {
            if !pg_fst::work::consume() {
                return None;
            }
            let mut best = (usize::MAX, usize::MAX);
            let mut step = SkipStep::SkipNode;

            for cand in &nodes[r].reps {
                if !pg_fst::work::consume() {
                    return None;
                }
                let next_ci = k + cand.rep_chars;
                if next_ci <= c && bytes[bounds[k]..].starts_with(cand.rep.as_bytes()) {
                    let cost = started[(r + 1) * cols + next_ci];
                    if cost < best {
                        best = cost;
                        step = SkipStep::Match {
                            cd: cand.char_def,
                            next_ci,
                        };
                    }
                }
            }

            let skip_node_tail = started[(r + 1) * cols + k];
            let skip_node_cost = (skip_node_tail.0 + 1, skip_node_tail.1);
            if skip_node_cost < best {
                best = skip_node_cost;
                step = SkipStep::SkipNode;
            }

            if k < c {
                let skip_char_tail = started[r * cols + (k + 1)];
                let skip_char_cost = (skip_char_tail.0 + 1, skip_char_tail.1 + 1);
                if skip_char_cost < best {
                    best = skip_char_cost;
                    step = SkipStep::SkipChar;
                }
            }

            started[r * cols + k] = best;
            choice[r * cols + k] = step;
        }
    }

    let mut best = (m, 0usize);
    let mut best_entry: Option<(usize, CharDefId, usize)> = None;
    for r in 0..m {
        for k in 0..c {
            if !pg_fst::work::consume() {
                return None;
            }
            for cand in &nodes[r].reps {
                if !pg_fst::work::consume() {
                    return None;
                }
                let next_ci = k + cand.rep_chars;
                if next_ci <= c && bytes[bounds[k]..].starts_with(cand.rep.as_bytes()) {
                    let tail = started[(r + 1) * cols + next_ci];
                    let total = (r + tail.0, tail.1);
                    if total < best {
                        best = total;
                        best_entry = Some((r, cand.char_def, next_ci));
                    }
                }
            }
        }
    }

    let (start_r, start_cd, mut k) = best_entry?;
    let mut picks = vec![None; m];
    picks[start_r] = Some(start_cd);
    let mut r = start_r + 1;
    while r < m {
        match choice[r * cols + k] {
            SkipStep::Done => break,
            SkipStep::SkipNode => {
                r += 1;
            }
            SkipStep::SkipChar => {
                k += 1;
            }
            SkipStep::Match { cd, next_ci } => {
                picks[r] = Some(cd);
                r += 1;
                k = next_ci;
            }
        }
    }
    Some(picks)
}

/// C# `Morpher.LexicalGuess` (`Morpher.cs:522-590`), §1.3 steps 1-7. Per lexical pattern (flat
/// across all strata, `Morpher::lexical_patterns`), match the analysis word `aw`'s shape against
/// the pattern's own shape, render each surviving match to a literal string (deduped PER PATTERN
/// — §1.3 step 4, C#'s `shapeSet`), and fabricate a concrete guessed root + owning entry for each
/// surviving string, cloning `aw` onto it exactly as `pg-parse::morpher::Morpher::lexical_lookup`
/// does for a real root.
///
/// **Table choice (§1.3 step 1, literal from C#):** `table` = `aw`'s OWN stratum's character-
/// definition table — used for BOTH matching (`nodes_of` on both the analysis shape and the
/// pattern's stored shape) and rendering (`render_match`), even though `lexical_patterns` draws
/// from every stratum. This is C#'s own literal behavior (`CharacterDefinitionTable table =
/// input.Stratum.CharacterDefinitionTable;`, declared once and reused for every pattern
/// regardless of which stratum it came from) — correct for every grammar where strata share one
/// table (true of all three reference grammars; `root_trie.rs`'s M5b module doc already flags a
/// same-table assumption elsewhere in this pipeline for the identical reason).
///
/// **The fabrication's re-segmentation table is different, deliberately** (design doc §4.3): the
/// FABRICATED root's shape is re-segmented via `segment_with_features` against the PATTERN
/// ENTRY's own stratum table — mirroring `Morpher::set_root_allomorph`'s treatment of an ordinary
/// root exactly (a fresh text→shape conversion keyed to the entry that will own it, independent
/// of whichever stratum's char-def ids the matching step above used). For every grammar in scope
/// this is the identical table object to the one used above, so the two choices are
/// observationally indistinguishable on any fixture this port targets; documented here as the
/// deliberate (not overlooked) simplification the design doc calls for.
///
/// **Simplification (documented, not a gap):** C# takes the `if (lexicalPattern.Morpheme != null)`
/// branch to overwrite the fabricated entry's stratum/syn-FS/MPR/is_partial from the pattern's
/// OWNING entry (`Morpher.cs:564-579`); every Rust lexical pattern has a real owning `LexEntryId`
/// via `Grammar::allomorph_owners` (the loader never produces an ownerless allomorph), so this
/// port always takes that branch — the "else" branch (leave the fabricated entry's fields
/// initialized straight from aw) is unreachable here and not implemented.
///
/// No dedup across patterns or across this function's own output (§1.2: C#'s `.Distinct()` on the
/// call site is a documented no-op — every yielded `Word` is a fresh clone with no `Equals`
/// override — the real dedup is the per-pattern `shape_set` here); duplicates across different
/// patterns are real and survive, matching C#.
///
/// `spelling` is `GuessSpelling::recover_underspecified` in ordinary parses (`GuessSpelling::FIRST_REPRESENTATION`
/// remains available to direct callers seeking C#'s exact `FirstOrDefault()` rule). In a `stems` guess
/// parse it is `GuessSpelling::as_typed`: the guess is spelled as typed and leaves out the analysis word's optional
/// nodes, exactly as a wildcard stem does, so the authored and wildcard guesses of one parse agree on the stem.
pub fn lexical_guess(
    g: &Grammar,
    lexical_patterns: &[(AllomorphId, LexEntryId)],
    aw: &Word,
    spelling: GuessSpelling<'_>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> Vec<Word> {
    // Mirrors `Morpher::lexical_lookup_filtered`'s trace hook (Morpher.cs:378-379): once per call, before pattern matching.
    let lookup = if trace.is_tracing() {
        let node_parent = aw.trace.unwrap_or(parent);
        Some(trace.lexical_lookup(node_parent, aw.stratum, aw))
    } else {
        None
    };
    let table = &g.char_tables[g.strata[aw.stratum.0 as usize].table.0 as usize];
    let feat_width = g.phon_features.len();
    let mut input_nodes = nodes_of(&aw.shape, table, feat_width);
    if spelling.is_as_typed() {
        input_nodes.retain(|node| !node.optional);
    }

    let mut out = Vec::new();
    for &(pattern_allo, pattern_entry) in lexical_patterns {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let pattern_def = g.entries[pattern_entry.0 as usize]
            .allomorphs
            .iter()
            .find(|a| a.id == pattern_allo)
            .expect("lexical_patterns pair must resolve to a real allomorph on its owning entry");
        let pattern_nodes = nodes_of(&pattern_def.shape.shape, table, feat_width);

        // Per-pattern dedup by rendered string: cross-pattern homographs are real, so this set resets for every pattern.
        let mut shape_set: HashSet<String> = HashSet::default();
        for m in match_nodes_with_pattern(&input_nodes, &pattern_nodes) {
            let shape_string = render_match(table, &m, spelling);
            if !shape_set.insert(shape_string.clone()) {
                continue;
            }

            // Fabricates the owning entry: same as the pattern's, except Id/Gloss and the allomorph list.
            let owning_entry = &g.entries[pattern_entry.0 as usize];
            let fab_stratum = g.morphemes[owning_entry.morpheme.0 as usize].stratum;
            let fab_table = &g.char_tables[g.strata[fab_stratum.0 as usize].table.0 as usize];
            let Ok(fab_shape) = segment_with_features(g, fab_table, &shape_string) else {
                // No stored fallback shape exists for a freshly rendered guess; drop it silently.
                continue;
            };

            // Mirrors `Morpher::lexical_lookup`'s clone-and-reroot exactly.
            let mut nw = aw.clone_without_alternatives();
            nw.source = Some(Rc::new(aw.clone()));
            nw.shape = fab_shape;
            nw.stratum = fab_stratum;
            nw.syn_fs = g.fs_interner.get(owning_entry.syn_fs).clone();
            nw.mpr = owning_entry.mpr.clone();
            nw.flags.set_is_partial(owning_entry.is_partial());
            nw.root_allomorph = Some(AllomorphId::GUESSED);
            let runtime = pg_rules::word::RuntimeRoot::Guessed(GuessedRoot {
                pattern_allo,
                pattern_entry,
                text: shape_string.clone(),
            });
            nw.set_root_runtime_id(Some(shape_string));
            nw.morphs = vec![
                MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                    .with_runtime_root(runtime),
            ];
            out.push(nw);
        }
    }
    if let Some(lookup) = lookup.filter(|_| trace.captures_details()) {
        trace.complete_lexical_lookup(
            lookup,
            pg_rules::trace::LookupResult {
                mode: pg_rules::trace::LookupMode::Guesser,
                match_count: out.len(),
            },
        );
    }
    out
}

/// One stem text a wildcard guess tries.
struct GuessStem {
    text: String,
    shape: pg_shape::Shape,
    /// The stem keeps segments an unapplied deletion rule may reinsert.
    hidden: bool,
}

/// How many of the analysis word's `optional` reinsertable segments, counted from its end, each stem keeps: none first (the visible stem), then the last one, two and three, as far as the word has them. Without `keeping_hidden` only the visible stem is tried.
fn kept_counts(optional: usize, keeping_hidden: bool) -> Vec<usize> {
    let most = if keeping_hidden { optional.min(3) } else { 0 };
    (0..=most).collect()
}

/// One analysis word's wildcard guess: the stem text its whole shape renders to, then one rerooted word per class whose stratum is the word's, built only as the caller asks for it.
///
/// The pattern is a single iterative segment node, `[Any]+`: the same matcher and rendering as [`lexical_guess`], so the stem text is what an authored `[Any]*` would give, less the empty stem. A class's stratum must be the analysis word's, as for a real root, so the rendering table and the table the stem is read back with are one.
pub(crate) struct WildcardGuess<'a> {
    aw: &'a Word,
    roots: &'a [SuppliedRootData],
    /// The stem texts to try, the visible one first: then the visible one with each choice of the segments an unapplied deletion rule may reinsert.
    stems: Vec<GuessStem>,
    /// Per lane, the indexes in `roots` of the classes that apply, in the order they are tried.
    order: Vec<Vec<usize>>,
    /// Per lane, the position in `order` of the next class to try.
    next: Vec<usize>,
    /// The stem and realization id of the root the last yielded word used.
    pub(crate) last: Option<(String, String)>,
    /// The last yielded word kept hidden segments.
    pub(crate) last_hidden: bool,
    /// Classes of the word's stratum that could not be tried because the rendered stem does not segment in its table.
    pub(crate) unwritable: usize,
    /// The analysis word carried segments an unapplied deletion rule may reinsert, and the stem leaves them out.
    pub(crate) hidden_left_out: bool,
}

impl<'a> WildcardGuess<'a> {
    pub(crate) fn new(
        g: &Grammar,
        roots: &'a [SuppliedRootData],
        aw: &'a Word,
        surface: &str,
        hidden_stem: Option<&crate::overlay::StemFilter>,
        trace: &dyn TraceSink,
        parent: TraceHandle,
    ) -> Self {
        let lookup = if trace.is_tracing() {
            let node_parent = aw.trace.unwrap_or(parent);
            Some(trace.lexical_lookup(node_parent, aw.stratum, aw))
        } else {
            None
        };
        let table = &g.char_tables[g.strata[aw.stratum.0 as usize].table.0 as usize];
        let all_nodes = nodes_of(&aw.shape, table, g.phon_features.len());
        let optional: Vec<usize> = (0..all_nodes.len())
            .filter(|&i| all_nodes[i].optional)
            .collect();
        let hidden_left_out = !optional.is_empty();
        let any = GuessNode {
            kind: NodeKind::Segment,
            char_def: NO_CHAR_DEF,
            lanes: Vec::new(),
            cd_set: CdSet::Unrestricted,
            optional: false,
            iterative: true,
            deleted: false,
        };
        let eligible = roots.iter().filter(|r| Self::applies(r, aw)).count();
        // The visible stem first, then the stems that keep the last one, two or three of the segments a deletion rule may reinsert: such a segment sits where the affix was taken off.
        let n = optional.len();
        let mut unwritable = 0;
        let mut stems: Vec<GuessStem> = Vec::new();
        for kept in kept_counts(n, hidden_stem.is_some()) {
            let hidden = kept > 0;
            let nodes: Vec<GuessNode> = all_nodes
                .iter()
                .enumerate()
                .filter(|(i, node)| {
                    !node.optional
                        || optional
                            .iter()
                            .position(|o| o == i)
                            .is_some_and(|at| at + kept >= n)
                })
                .map(|(_, node)| node.clone())
                .collect();
            let rendered = match_nodes_with_pattern(&nodes, std::slice::from_ref(&any))
                .first()
                .map(|m| render_match(table, m, GuessSpelling::as_typed(surface)))
                .filter(|text| !text.is_empty());
            let Some(text) = rendered else { continue };
            if hidden && !hidden_stem.is_some_and(|f| f.offers(&text)) {
                continue;
            }
            if stems.iter().any(|stem| stem.text == text) {
                continue;
            }
            match segment_with_features(g, table, &text) {
                Ok(shape) => stems.push(GuessStem {
                    text,
                    shape,
                    hidden,
                }),
                Err(_) if !hidden => unwritable = eligible,
                Err(_) => {}
            }
        }
        let stem = stems.first();
        if let Some(lookup) = lookup.filter(|_| trace.captures_details()) {
            trace.complete_lexical_lookup(
                lookup,
                pg_rules::trace::LookupResult {
                    mode: pg_rules::trace::LookupMode::Guesser,
                    match_count: if stem.is_some() { eligible } else { 0 },
                },
            );
        }
        Self {
            aw,
            roots,
            order: vec![
                (0..roots.len())
                    .filter(|&at| Self::applies(&roots[at], aw))
                    .collect();
                stems.len()
            ],
            next: vec![0; stems.len()],
            stems,
            last: None,
            last_hidden: false,
            unwritable,
            hidden_left_out,
        }
    }

    /// Orders each lane's classes by `rank.order`, best first; equal classes keep the order given.
    pub(crate) fn order_classes(&mut self, rank: &dyn crate::SettleRank, floor: usize) {
        for (lane, order) in self.order.iter_mut().enumerate() {
            let stem = &self.stems[lane].text;
            let mut scored: Vec<(f64, usize)> = order
                .iter()
                .map(|&at| (rank.order(stem, &self.roots[at].realization_id, floor), at))
                .collect();
            scored.sort_by(|a, b| a.0.total_cmp(&b.0));
            *order = scored.into_iter().map(|(_, at)| at).collect();
        }
    }

    /// The stem texts, one lane each: a lane is one stem tried in every class that applies, in the order `order_classes` gives.
    pub(crate) fn lanes(&self) -> usize {
        self.stems.len()
    }

    /// Whether the lane's stem keeps hidden segments.
    pub(crate) fn lane_hidden(&self, lane: usize) -> bool {
        self.stems[lane].hidden
    }

    /// The lane's stem text.
    pub(crate) fn lane_stem(&self, lane: usize) -> &str {
        &self.stems[lane].text
    }

    /// Syntheses the lane has not yielded yet.
    pub(crate) fn lane_remaining(&self, lane: usize) -> usize {
        self.order[lane].len() - self.next[lane]
    }

    /// The score of the lane's next synthesis, were its reading to have `floor` morphemes; none when the lane has no class left. `order_classes` under the same `rank` keeps this score from falling.
    pub(crate) fn lane_head(
        &self,
        lane: usize,
        rank: &dyn crate::SettleRank,
        floor: usize,
    ) -> Option<f64> {
        let at = *self.order[lane].get(self.next[lane])?;
        Some(rank.order(
            &self.stems[lane].text,
            &self.roots[at].realization_id,
            floor,
        ))
    }

    /// A class applies to an analysis word when root lookup would admit it.
    pub(crate) fn applies(root: &SuppliedRootData, aw: &Word) -> bool {
        root_applies(root.stratum, &root.syn_fs, aw)
    }

    /// The lane's next synthesis word, or none when it has tried every class.
    pub(crate) fn lane_next(&mut self, lane: usize) -> Option<Word> {
        let at = *self.order[lane].get(self.next[lane])?;
        self.next[lane] += 1;
        let stem = &self.stems[lane];
        let mut root = self.roots[at].clone();
        root.lexical_spelling.clone_from(&stem.text);
        self.last = Some((stem.text.clone(), root.realization_id.clone()));
        self.last_hidden = stem.hidden;
        Some(supplied_word(self.aw, root, stem.shape.clone()))
    }
}

#[cfg(test)]
mod tests;
