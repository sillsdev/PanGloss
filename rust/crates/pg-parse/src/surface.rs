//! Surface-form rendering + input matching: the batch signature's surface half.
//!
//! Faithful ports of two C# `SIL.Machine.Morphology.HermitCrab` primitives that together define the
//! batch protocol's `surface` column and the `IsMatch` synthesis filter:
//!
//! - `to_regex_display` = `HermitCrabExtensions.ToRegexString(shape, table, displayFormat: true)`
//!   (HermitCrabExtensions.cs:209-249): for each shape node, emit the representations of every
//!   character definition whose feature structure unifies with the node — `[..]` when more than one
//!   matches (the underspecified `[gG]`), `(rep)` when a representation is multi-character (`(ng)`),
//!   and a trailing `?` on an optional node (boundaries: `+?`). This is the exact string the golden
//!   `BatchCommand.BuildSignature` prints after the `|`.
//! - `to_plain_string` = `IEnumerable<ShapeNode>.ToString(table, includeBdry)`
//!   (HermitCrabExtensions.cs:251-269): for each non-deleted node (boundaries skipped when
//!   `includeBdry` is false), take the FIRST matching representation only — no `[..]` alternation, no
//!   multi-char parens, no `?` — and concatenate. This is what `Morpher.GenerateWords` renders as its
//!   output surface string (Morpher.cs:222: `validWord.Shape.ToString(surfaceTable, false)`), a
//!   different method from the signature's `to_regex_display`, not just a formatting variant of it.
//! - `is_match` = `CharacterDefinitionTable.IsMatch(word, shape)` (CharacterDefinitionTable.cs:274)
//!   = `Regex.IsMatch(word.NFD, shape.ToRegexString(table, displayFormat:false).NFD)`. Rather than
//!   pull in a regex engine, this is the equivalent structural match: the NFD input string is
//!   consumed node-by-node, each node accepting any of its matching (NFD) representations, optional
//!   nodes skippable, anchored start-to-end. The synthesis filter in `Morpher.Synthesize`
//!   (Morpher.cs:294/323) keeps only synthesized words whose shape matches the input surface.
//!
//! ## The `StrRep` analog
//! C# matches on `cd.FeatureStruct.IsUnifiable(node.Annotation.FeatureStruct)`, whose feature
//! structure includes the segment/boundary *type* symbol. Here the type is the node/char-def
//! `pg_shape::NodeKind` / `pg_grammar_model::chardef::CharDefKind` (segment nodes match only segment
//! char-defs, boundary nodes only boundary char-defs), and the phonological lanes are compared with
//! `pg_featstruct::flat_unifiable` (a boundary char-def carries no phonological features → empty
//! constraint → trivially unifiable, exactly as C#'s boundary FS unifies on lanes). Char-defs are
//! visited in table document order (`CharDefTable::iter`), matching C#'s `foreach (cd in this)`,
//! so the representation order inside `[..]` is byte-identical to the golden.
//!
//! `CharacterDefinitionTable.Add` (`CharacterDefinitionTable.cs:68-81`) attaches `StrRep` **only**
//! on the `fs == null` branch (zero authored phonological `<FeatureValue>`s, e.g. Sena); a
//! feature-bearing grammar's segment carries `Type + features` and **no** `StrRep` at all
//! (`XmlLanguageLoader.cs:670-673`). `matching_reps_for_node`'s concrete-identity gate (below)
//! therefore falls back to `CharDefTable::unifiable_cds`'s build-time closure (Design A) when
//! literal `char_def` equality misses — this is the synthesis-confirm counterpart of
//! `root_trie.rs`'s same fallback, required because a
//! rule can leave a node's `char_def` at its as-segmented identity (`root_trie.rs`'s "Stale
//! `char_def`" invariant) while the surface word it must confirm against was segmented in a
//! different (but unifying) char-def.

use pg_featstruct::flat_unifiable;
use pg_grammar_model::chardef::{CharDef, CharDefId, CharDefKind, CharDefTable};
use pg_shape::{EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};
use unicode_normalization::UnicodeNormalization;

/// Whether a char-def's kind matches a shape node's kind, the segment/boundary type discriminator that is part of the C# feature-struct unification.
fn kind_matches(node: NodeKind, cd: &CharDef) -> bool {
    match node {
        NodeKind::Segment => cd.kind() == CharDefKind::Segment,
        NodeKind::Boundary => cd.kind() == CharDefKind::Boundary,
        _ => false, // anchors are not `ShapeNode`s in C#
    }
}

/// The representations of every char-def whose feature struct unifies with the node at `i` (C# `CharacterDefinitionTable.GetMatchingStrReps`). `nfd = true` selects NFD-normalized representations (for `is_match`); `false` the as-authored ones (for `to_regex_display`). Order = table document order, then representation order within a char-def. Delegates to `matching_reps_for_node`, the node-view-generalized core.
fn matching_str_reps<'t>(
    table: &'t CharDefTable,
    shape: &Shape,
    i: usize,
    nfd: bool,
) -> Vec<&'t str> {
    let node_kind = shape.kind(i);
    // Boundaries carry no phonological features and would trivially unify with every boundary char-def, so the Rust `StrRep` analog is the node's own `char_def`: a boundary renders exactly its authored representation (`+` -> `+?`).
    if node_kind == NodeKind::Boundary {
        return matching_reps_for_node(
            table,
            node_kind,
            shape.char_def(i),
            &pg_shape::CdSet::Unrestricted,
            &[],
            nfd,
        );
    }

    // Segments: C# unifies on the full FS, which always includes the StrRep disjunction in addition to phonological lanes. The port's analog is `Shape::node_cd_set`: a concrete node is an implicit singleton of its own `char_def`; an underspecified node uses its stored membership set. Without the `cd_set` term, a zero-phonological-feature grammar's lanes are all `&[]`, making `flat_unifiable` vacuously true for every table entry and rendering the whole inventory instead of the node's real identity -- the confirmed mechanism behind a full-inventory-bracket rendering bug.
    let node_lanes = shape.node_lanes(i);
    let char_def = shape.char_def(i);
    // `matching_reps_for_node`'s identity gate is "concrete singleton OR the given CdSet"; a concrete char_def short-circuits before CdSet is read, so the match arm below folds Singleton into Unrestricted rather than giving it a distinct case.
    let cd_set = match shape.node_cd_set(i) {
        EffectiveCdSet::Members(b) => pg_shape::CdSet::Members(b.clone()),
        EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => {
            pg_shape::CdSet::Unrestricted
        }
    };
    matching_reps_for_node(table, node_kind, char_def, &cd_set, node_lanes, nfd)
}

/// The node-view-generalized core of `matching_str_reps`'s identity+lane predicate:
/// takes a node's kind/identity/lanes directly rather than `(shape, i)`, so the guess matcher
/// (`pg-parse/src/guess.rs::render_match`) can reuse the *exact* rendering rule
/// `MatchNodesWithPattern`'s caller needs (`match.ToString(table, false)`,
/// `HermitCrabExtensions.cs:251-270`) without duplicating it. `char_def != NO_CHAR_DEF` is the
/// concrete-singleton identity (a boundary's own representation, or a segment's own char-def);
/// `char_def == NO_CHAR_DEF` defers to `cd_set` (`CdSet::Unrestricted`/`Members`), mirroring
/// `Shape::node_cd_set`'s convention and `root_trie.rs::edge_matches`'s same shape of predicate.
pub(crate) fn matching_reps_for_node<'t>(
    table: &'t CharDefTable,
    kind: NodeKind,
    char_def: u32,
    cd_set: &pg_shape::CdSet,
    lanes: &[u64],
    nfd: bool,
) -> Vec<&'t str> {
    let mut out = Vec::new();
    visit_matching_reps(table, kind, char_def, cd_set, lanes, nfd, |_, rep| {
        out.push(rep);
    });
    out
}

/// Like `matching_reps_for_node`, returning `(CharDefId, rep)` pairs in table document order
/// (then representation order) together with whether more than one distinct `CharDefId` yielded
/// a representation. On a feature-bearing table, matching compares features even when
/// `char_def != NO_CHAR_DEF`, so callers distinguishing underspecified nodes from single-`CharDef`
/// multi-representation nodes must check this flag rather than testing `char_def == NO_CHAR_DEF`.
pub(crate) fn matching_cd_reps_for_node<'t>(
    table: &'t CharDefTable,
    kind: NodeKind,
    char_def: u32,
    cd_set: &pg_shape::CdSet,
    lanes: &[u64],
    nfd: bool,
) -> (Vec<(CharDefId, &'t str)>, bool) {
    let mut out = Vec::new();
    let mut first_cd: Option<CharDefId> = None;
    let mut multi_cd = false;
    visit_matching_reps(table, kind, char_def, cd_set, lanes, nfd, |id, rep| {
        match first_cd {
            None => first_cd = Some(id),
            Some(first) if first != id => multi_cd = true,
            Some(_) => {}
        }
        out.push((id, rep));
    });
    (out, multi_cd)
}

fn visit_matching_reps<'t>(
    table: &'t CharDefTable,
    kind: NodeKind,
    char_def: u32,
    cd_set: &pg_shape::CdSet,
    lanes: &[u64],
    nfd: bool,
    mut emit: impl FnMut(CharDefId, &'t str),
) {
    let reps_of = |cd: &'t CharDef| -> &'t [String] {
        if nfd {
            cd.representations_nfd()
        } else {
            cd.representations()
        }
    };
    if kind == NodeKind::Boundary {
        if char_def != NO_CHAR_DEF && (char_def as usize) < table.len() {
            let id = CharDefId(char_def);
            for rep in reps_of(table.get(id)) {
                emit(id, rep.as_str());
            }
        }
        return;
    }
    // `None` iff the grammar declared zero authored phon features; pinned by `zero_feat_grammar_phon_features_len_is_one_not_zero`.
    let feature_bearing_table = char_def != NO_CHAR_DEF
        && (char_def as usize) < table.len()
        && table.unifiable_cds(CharDefId(char_def)).is_some();
    if char_def != NO_CHAR_DEF && !feature_bearing_table && (char_def as usize) < table.len() {
        let id = CharDefId(char_def);
        let cd = table.get(id);
        if kind_matches(kind, cd) && flat_unifiable(lanes, &cd.literal_constraint_lanes()) {
            for rep in reps_of(cd) {
                emit(id, rep.as_str());
            }
        }
        return;
    }
    for (id, cd) in table.iter() {
        if !kind_matches(kind, cd) {
            continue;
        }
        let member = if char_def == NO_CHAR_DEF {
            match cd_set {
                pg_shape::CdSet::Unrestricted => true,
                pg_shape::CdSet::Members(b) => b.contains(id.0),
            }
        } else if feature_bearing_table {
            let src = table.get(CharDefId(char_def));
            // Feature-bearing tables match by features except distinct featureless or provisional segments stay apart.
            id.0 == char_def
                || !(src.is_featureless() && cd.is_featureless())
                    && !(src.is_provisional() && cd.is_provisional())
        } else {
            // Zero-feature table, or `char_def` names a foreign index this table can't resolve at all: identity is the only signal available.
            id.0 == char_def
        };
        if !member {
            continue;
        }
        if flat_unifiable(lanes, &cd.literal_constraint_lanes()) {
            for rep in reps_of(cd) {
                emit(id, rep.as_str());
            }
        }
    }
}

/// `Shape.ToRegexString(table, displayFormat: true)` (HermitCrabExtensions.cs:209). See module docs.
pub fn to_regex_display(table: &CharDefTable, shape: &Shape) -> String {
    let mut sb = String::new();
    render_regex_display(table, shape, &mut sb).expect("string writes cannot fail");
    sb
}

pub(crate) fn to_regex_display_bounded(
    table: &CharDefTable,
    shape: &Shape,
    limit: usize,
) -> Option<String> {
    struct BoundedString {
        text: String,
        limit: usize,
    }

    impl std::fmt::Write for BoundedString {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            if text.len() > self.limit - self.text.len() {
                return Err(std::fmt::Error);
            }
            self.text.push_str(text);
            Ok(())
        }
    }

    let mut out = BoundedString {
        text: String::new(),
        limit,
    };
    render_regex_display(table, shape, &mut out).ok()?;
    Some(out.text)
}

#[inline]
fn render_regex_display(
    table: &CharDefTable,
    shape: &Shape,
    sb: &mut impl std::fmt::Write,
) -> std::fmt::Result {
    for i in 0..shape.len() {
        let kind = shape.kind(i);
        if kind != NodeKind::Segment && kind != NodeKind::Boundary {
            continue; // C# iterates ShapeNodes only (anchors excluded); frozen shapes have no deletes.
        }
        let reps = matching_str_reps(table, shape, i, false);
        if reps.is_empty() {
            continue; // `strRepCount > 0` guard (cs:221)
        }
        let multi = reps.len() > 1;
        if multi {
            sb.write_char('[')?;
        }
        for r in &reps {
            let multichar = r.chars().count() > 1;
            if multichar {
                sb.write_char('(')?;
            }
            sb.write_str(r)?;
            if multichar {
                sb.write_char(')')?;
            }
        }
        if multi {
            sb.write_char(']')?;
        }
        if shape.flags(i).is_optional() {
            sb.write_char('?')?;
        }
    }
    Ok(())
}

/// `IEnumerable<ShapeNode>.ToString(table, includeBdry)` (HermitCrabExtensions.cs:251-269). See
/// module docs. `include_boundaries = false` is C# `Morpher.GenerateWords`'s only call site
/// (Morpher.cs:222); the parameter exists for fidelity to the (unused-elsewhere-in-this-port)
/// two-arity C# signature, not because a second caller needs `true`.
pub fn to_plain_string(table: &CharDefTable, shape: &Shape, include_boundaries: bool) -> String {
    to_plain_string_range(table, shape, include_boundaries, 0..shape.len())
}

/// [`to_plain_string`] over the shape nodes whose indices lie in `nodes` (anchors included in the
/// index space, never rendered).
pub fn to_plain_string_range(
    table: &CharDefTable,
    shape: &Shape,
    include_boundaries: bool,
    nodes: std::ops::Range<usize>,
) -> String {
    let mut sb = String::new();
    for i in nodes.start.min(shape.len())..nodes.end.min(shape.len()) {
        let kind = shape.kind(i);
        if kind != NodeKind::Segment && kind != NodeKind::Boundary {
            continue; // C# iterates ShapeNodes only; frozen shapes have no deletes.
        }
        if kind == NodeKind::Boundary && !include_boundaries {
            continue;
        }
        // C# takes GetMatchingStrReps(node).FirstOrDefault(), the single first representation, not the full alternation to_regex_display brackets.
        if let Some(first) = matching_str_reps(table, shape, i, false).into_iter().next() {
            sb.push_str(first);
        }
    }
    sb
}

/// Render an exact surface for diagnostics when a traced rule supplies segment spellings that a
/// feature-only output shape no longer identifies.
pub(crate) fn to_diagnostic_string(
    table: &CharDefTable,
    shape: &Shape,
    spellings: &std::collections::BTreeMap<usize, String>,
) -> (String, bool) {
    let mut rendered = String::new();
    let mut unresolved = false;
    for i in 0..shape.len() {
        if shape.kind(i) != NodeKind::Segment {
            continue;
        }
        if let Some(spelling) = spellings.get(&i) {
            rendered.push_str(spelling);
            continue;
        }
        let matches = matching_str_reps(table, shape, i, false);
        unresolved |= matches.len() > 1;
        if let Some(first) = matches.first() {
            rendered.push_str(first);
        }
    }
    (rendered, unresolved)
}

/// `CharacterDefinitionTable.IsMatch(word, shape)` (CharacterDefinitionTable.cs:274): does the NFD
/// input word match the shape's node sequence (each node an alternation of its matching NFD
/// representations, optional nodes skippable), anchored start-to-end. See module docs.
pub fn is_match(table: &CharDefTable, shape: &Shape, word: &str) -> bool {
    let input: String = word.nfd().collect();
    // Per-node candidate representations + optionality; nodes with zero matching reps contribute the empty string in the C# regex, modelled by dropping them here.
    let mut nodes: Vec<(Vec<&str>, bool)> = Vec::with_capacity(shape.len());
    for i in 0..shape.len() {
        let kind = shape.kind(i);
        if kind != NodeKind::Segment && kind != NodeKind::Boundary {
            continue;
        }
        let reps = matching_str_reps(table, shape, i, true);
        if reps.is_empty() {
            continue;
        }
        nodes.push((reps, shape.flags(i).is_optional()));
    }
    match_nodes(input.as_bytes(), &nodes, 0, 0)
}

/// Backtracking anchored match of `input[ipos..]` against `nodes[npos..]`.
fn match_nodes(input: &[u8], nodes: &[(Vec<&str>, bool)], ipos: usize, npos: usize) -> bool {
    if !pg_fst::work::consume() {
        return false;
    }
    if npos == nodes.len() {
        return ipos == input.len();
    }
    let (reps, optional) = &nodes[npos];
    if *optional && match_nodes(input, nodes, ipos, npos + 1) {
        return true;
    }
    for r in reps {
        let rb = r.as_bytes();
        if input[ipos..].starts_with(rb) && match_nodes(input, nodes, ipos + rb.len(), npos + 1) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests;
