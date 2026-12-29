use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{Grammar, NaturalClassKind, PartRef, SimpleContext, TableId};
use pg_shape::{CdSet, EffectiveCdSet, Shape, NO_CHAR_DEF};
use rustc_hash::FxHashSet as HashSet;

pub(super) fn feat_width(g: &Grammar) -> usize {
    pg_grammar_model::membership::width(&g.phon_features)
}

pub(super) fn full_mask(g: &Grammar, f: usize) -> u64 {
    pg_grammar_model::membership::mask(&g.phon_features, f)
}

/// Driver full-mask lane vector (width `W`, unconstrained everywhere).
fn full_lanes(g: &Grammar) -> Vec<u64> {
    (0..feat_width(g)).map(|f| full_mask(g, f)).collect()
}

/// Fit a lane row to width `W`: truncate extra, pad missing with `full_mask` (unconstrained).
pub(super) fn fit(g: &Grammar, lanes: &[u64]) -> Vec<u64> {
    let mut out = Vec::new();
    fit_into(g, lanes, &mut out);
    out
}

/// `fit` written over `out`, so a caller fitting one row after another keeps one buffer.
pub(super) fn fit_into(g: &Grammar, lanes: &[u64], out: &mut Vec<u64>) {
    out.clear();
    out.extend(
        (0..feat_width(g)).map(|f| lanes.get(f).copied().unwrap_or_else(|| full_mask(g, f))),
    );
}

/// Driver lanes for a char-def, `full_mask` for unmentioned/boundary lanes; `table` is the rule's own owning table, never an implicit default.
pub(crate) fn cd_lanes(g: &Grammar, table: TableId, cd_raw: u32) -> Vec<u64> {
    if cd_raw == NO_CHAR_DEF {
        return full_lanes(g);
    }
    let t = &g.char_tables[table.0 as usize];
    fit(g, &t.get(CharDefId(cd_raw)).matching_lanes())
}

/// The `(feature, symbol-bits)` a `SimpleContext` pins; alpha-variable features are left unconstrained.
pub fn ctx_pins(g: &Grammar, table: TableId, ctx: &SimpleContext) -> Vec<(usize, u64)> {
    let w = feat_width(g);
    let t = &g.char_tables[table.0 as usize];
    let nc = &g.natural_classes[ctx.nat_class.0 as usize];
    let alpha: HashSet<usize> = ctx.vars.iter().map(|v| v.feature.0 as usize).collect();
    let mut pins: Vec<(usize, u64)> = match &nc.kind {
        NaturalClassKind::Feature(pairs) | NaturalClassKind::SharedFeatures { pairs, .. } => pairs
            .iter()
            .filter(|(f, _)| !alpha.contains(&(f.0 as usize)))
            .map(|(f, b)| (f.0 as usize, b.0))
            .collect(),
        NaturalClassKind::Segments(segs) => (0..w)
            .filter_map(|f| {
                let bits = segs.iter().fold(0u64, |acc, cd| {
                    acc | fit(g, &t.get(*cd).matching_lanes())[f]
                });
                (bits != full_mask(g, f)).then_some((f, bits))
            })
            .collect(),
    };
    pins.retain(|(f, _)| *f < g.phon_features.len());
    pins.push((
        g.phon_features.len(),
        pg_grammar_model::membership::class_bits(nc, g.phon_features.type_flat()),
    ));
    pins
}

/// Driver lanes for a `SimpleContext` (width `W`).
pub(crate) fn ctx_lanes(g: &Grammar, table: TableId, ctx: &SimpleContext) -> Vec<u64> {
    let mut lanes = full_lanes(g);
    for (f, bits) in ctx_pins(g, table, ctx) {
        lanes[f] = bits;
    }
    lanes
}

/// The char-def-set a `SimpleContext`'s natural class carries; `Unrestricted` rather than a full-table bitset when the class means "any segment".
pub(super) fn ctx_cd_set(g: &Grammar, table: TableId, ctx: &SimpleContext) -> CdSet {
    let nc = &g.natural_classes[ctx.nat_class.0 as usize];
    let pins: Vec<_> = ctx_pins(g, table, ctx)
        .into_iter()
        .map(|(lane, bits)| (FlatIndex(lane as u32), pg_featstruct::SymbolBits(bits)))
        .collect();
    pg_grammar_model::segment::nat_class_cd_set_with_constraints(
        &g.char_tables[table.0 as usize],
        nc,
        &pins,
    )
}

/// The char-defs a `SimpleContext` node is spelled from: `None` when the class means any segment.
pub fn ctx_cd_members(g: &Grammar, table: TableId, ctx: &SimpleContext) -> Option<Vec<CharDefId>> {
    match ctx_cd_set(g, table, ctx) {
        CdSet::Unrestricted => None,
        CdSet::Members(bits) => Some(
            g.char_tables[table.0 as usize]
                .iter()
                .filter(|(id, _)| bits.contains(id.0))
                .map(|(id, _)| id)
                .collect(),
        ),
    }
}

/// The owned `CdSet` for a copied `OutNode`: harmlessly `Unrestricted` for a concrete source (its `char_def` already carries identity), real propagation only when the source was itself `NO_CHAR_DEF`.
pub(super) fn cd_set_of(shape: &Shape, p: usize) -> CdSet {
    match shape.node_cd_set(p) {
        EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => CdSet::Unrestricted,
        EffectiveCdSet::Members(b) => CdSet::Members(b.clone()),
    }
}

/// Converts driver full-mask lanes to FST-facing lanes (`full_mask` -> `u64::MAX`) so constraints canonicalize identically to `bridge`/`rewrite`.
pub(super) fn to_fst(g: &Grammar, lanes: &[u64]) -> Vec<u64> {
    lanes
        .iter()
        .enumerate()
        .map(|(f, &l)| if l == full_mask(g, f) { u64::MAX } else { l })
        .collect()
}

// Segment sequences + shape freezing.

pub(super) fn to_fst_lane(g: &Grammar, f: usize, bits: u64) -> u64 {
    if bits == full_mask(g, f) {
        u64::MAX
    } else {
        bits
    }
}

pub(super) fn part_name(pr: &PartRef) -> String {
    match pr {
        PartRef::Input(i) => format!("p{i}"),
        PartRef::Head(i) => format!("h{i}"),
        PartRef::NonHead(i) => format!("n{i}"),
    }
}

pub(super) fn group_name(part: &str, idx: usize) -> String {
    format!("{part}_{idx}")
}

/// The name of input part `idx` (`p0`, `p1`, ...): the first 16 are static strings, so naming a part allocates nothing.
pub(super) fn input_part_name(prefix: char, idx: usize) -> std::borrow::Cow<'static, str> {
    const P: [&str; 16] = [
        "p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11", "p12", "p13",
        "p14", "p15",
    ];
    match (prefix, P.get(idx)) {
        ('p', Some(name)) => std::borrow::Cow::Borrowed(name),
        _ => std::borrow::Cow::Owned(format!("{prefix}{idx}")),
    }
}

/// `group_name` written into `buf`, so a loop over capture indexes keeps one string.
pub(super) fn group_name_into<'a>(buf: &'a mut String, part: &str, idx: usize) -> &'a str {
    use std::fmt::Write;
    buf.clear();
    let _ = write!(buf, "{part}_{idx}");
    buf
}

/// A lane row of width `W`: `lanes` itself when it already has that width (the usual case), else a fitted copy.
pub(super) fn fit_cow<'a>(g: &Grammar, lanes: &'a [u64]) -> std::borrow::Cow<'a, [u64]> {
    if lanes.len() == feat_width(g) {
        std::borrow::Cow::Borrowed(lanes)
    } else {
        std::borrow::Cow::Owned(fit(g, lanes))
    }
}
