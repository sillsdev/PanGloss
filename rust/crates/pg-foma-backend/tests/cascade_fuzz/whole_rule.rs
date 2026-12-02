//! HC single-rule synthesis against the W6 joint nets, by apply-down: set PG_W6_WHOLE_RULE_FULL=1 for the full run, PG_W6_WHOLE_RULE_XML=<grammar.xml> for one grammar.

use pg_foma::cascade_intersect::phon;
use pg_foma::cascade_parts::CascadeParts;
use pg_grammar::chardef::{CharDefId, CharDefKind};
use pg_grammar::model::{Grammar, PhonRuleDef, RewriteRuleDef};
use pg_rules::rewrite::synthesize;
use pg_shape::{NodeKind, Shape, ShapeBuilder, NO_CHAR_DEF};

#[derive(Clone)]
enum BlockNode {
    Segment { lanes: Vec<u64>, cd: u32 },
    Boundary(CharDefId),
}
fn shape_of(g: &Grammar, focus: &[BlockNode]) -> Shape {
    let wide = g.phon_features.len() + 1;
    let pad = |lanes: &[u64]| {
        let mut v = lanes.to_vec();
        v.resize(wide, 15);
        v
    };
    let mut b = ShapeBuilder::with_features(wide as u32);
    for node in focus {
        match node {
            BlockNode::Boundary(cd) => {
                b.push_boundary_with_lanes(cd.0, &pad(g.char_tables[0].get(*cd).feature_lanes()))
            }
            BlockNode::Segment { lanes, cd } => b.push_segment_with_lanes(*cd, &pad(lanes)),
        }
    }
    b.finish()
}

fn full() -> bool {
    std::env::var_os("PG_W6_WHOLE_RULE_FULL").is_some()
}
/// The longest string tried.
fn max_len() -> u32 {
    if full() {
        4
    } else {
        3
    }
}
/// Strings per rule: all of them up to this many, a sample of this many above it.
fn limit() -> u64 {
    if full() {
        1_000_000
    } else {
        2_000
    }
}
fn sample() -> u64 {
    if full() {
        100_000
    } else {
        2_000
    }
}
const SEED: u64 = 0x5eed_0002;
/// Concrete completions tried per any-value lane combination of one row.
const COMPLETIONS: usize = 24;
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}
struct Element {
    node: BlockNode,
}
fn lane_values(mask: u64) -> Vec<u64> {
    let mut values = vec![mask];
    for bit in 0..64 {
        let one = 1u64 << bit;
        if mask & one != 0 {
            values.push(one);
            if mask & !one != 0 {
                values.push(mask & !one);
            }
        }
    }
    values
}
fn elements(g: &Grammar, rows: &[(CharDefId, Vec<u64>)]) -> Vec<Element> {
    let mut out = Vec::new();
    let mut rng = Rng(SEED);
    for (id, row) in rows {
        let zero: Vec<usize> = (0..row.len()).filter(|&l| row[l] == 0).collect();
        let mut variants: Vec<Vec<u64>> = vec![row.clone()];
        for &lane in &zero {
            let values = lane_values(
                g.phon_features
                    .mask(pg_grammar::featsys::FlatIndex(lane as u32)),
            );
            let mut next = Vec::new();
            for base in &variants {
                for value in &values {
                    let mut r = base.clone();
                    r[lane] = *value;
                    next.push(r);
                }
            }
            variants = next;
        }
        while variants.len() > COMPLETIONS {
            let drop = (rng.next() as usize) % variants.len();
            variants.swap_remove(drop);
        }
        let attested = (id.0 as usize) < g.char_tables[0].len();
        for lanes in variants {
            if attested && lanes == *row {
                out.push(Element {
                    node: BlockNode::Segment {
                        lanes: lanes.clone(),
                        cd: id.0,
                    },
                });
            }
            // Without features only a char-def identifies a segment: a node with none matches every literal, so it says nothing about its token.
            if !(attested && g.phon_features.is_empty()) {
                out.push(Element {
                    node: BlockNode::Segment {
                        lanes,
                        cd: NO_CHAR_DEF,
                    },
                });
            }
        }
    }
    for id in g.char_tables[0]
        .iter()
        .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
        .map(|(id, _)| id)
        .collect::<Vec<_>>()
    {
        out.push(Element {
            node: BlockNode::Boundary(id),
        });
    }
    out
}

#[derive(Default)]
struct Tally {
    grammars: usize,
    refused: Vec<String>,
    nets: std::collections::BTreeMap<String, (u64, u64, u64)>,
    net_misses: Vec<String>,
}
struct NetCtx<'a> {
    label: &'a str,
    g: &'a Grammar,
    parts: &'a CascadeParts,
}

impl NetCtx<'_> {
    fn width(&self) -> usize {
        self.g.phon_features.len()
    }

    /// The closure tokens for a node: its char-def if it has one, else every row covering its lanes.
    fn tokens(&self, node: &BlockNode) -> Vec<char> {
        let table = &self.g.char_tables[0];
        match node {
            BlockNode::Boundary(cd) => vec![self.parts.token(*cd)],
            BlockNode::Segment { cd, .. } if (*cd as usize) < table.len() => {
                vec![self.parts.token(CharDefId(*cd))]
            }
            BlockNode::Segment { lanes, .. } => {
                let w = self.width();
                let covering: Vec<(CharDefId, bool)> = self
                    .parts
                    .rows()
                    .iter()
                    .filter(|(_, row)| {
                        row.len() >= w
                            && row
                                .iter()
                                .zip(lanes)
                                .take(w)
                                .all(|(r, l)| *r == 0 || r == l)
                    })
                    .map(|(id, row)| (*id, row.iter().zip(lanes).take(w).all(|(r, l)| r == l)))
                    .collect();
                let exact: Vec<char> = covering
                    .iter()
                    .filter(|(_, e)| *e)
                    .map(|(id, _)| self.parts.token(*id))
                    .collect();
                if exact.is_empty() {
                    covering
                        .iter()
                        .map(|(id, _)| self.parts.token(*id))
                        .collect()
                } else {
                    exact
                }
            }
        }
    }
}

static APPLY_PANICS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn record_panic(
    label: &str,
    rule: &RewriteRuleDef,
    _net: &foma::types::Fsm,
    up_input: &str,
    down_input: &str,
) {
    APPLY_PANICS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    println!("W6R foma-panic: {label} rule {} apply-up of {up_input:?} (case input {down_input:?}) UNCHECKED", rule.xml_id);
}
/// HC's synthesis and the net on `string`: `Ok(applied)` when related, `Err` on a miss, `None` with no token.
fn net_check(
    ctx: &NetCtx,
    rule: &RewriteRuleDef,
    net: &foma::types::Fsm,
    handle: &mut foma::types::ApplyHandle,
    string: &[BlockNode],
) -> Option<Result<bool, String>> {
    let input: Vec<Vec<char>> = string.iter().map(|n| ctx.tokens(n)).collect();
    if input.iter().any(|t| t.is_empty()) {
        return None;
    }
    let texts: Vec<String> = {
        // Every input token choice, capped at 8.
        let mut acc: Vec<String> = vec![String::new()];
        for t in &input {
            let mut next = Vec::new();
            for a in &acc {
                for c in t.iter().take(2) {
                    let mut x = a.clone();
                    x.push(*c);
                    next.push(x);
                }
            }
            acc = next;
            if acc.len() > 8 {
                acc.truncate(8);
            }
        }
        acc
    };
    let shape = shape_of(ctx.g, string);
    let result = synthesize(ctx.g, rule, &shape);
    let applied = !result.is_empty();
    let hcs: Vec<Vec<Vec<char>>> = if result.is_empty() {
        vec![input.clone()]
    } else {
        result
            .iter()
            .map(|out| {
                out.interior()
                    .map(|(j, kind, cd, _)| {
                        let node = if kind == NodeKind::Boundary {
                            BlockNode::Boundary(CharDefId(cd))
                        } else {
                            BlockNode::Segment {
                                lanes: out.node_lanes(j).to_vec(),
                                cd,
                            }
                        };
                        ctx.tokens(&node)
                    })
                    .collect()
            })
            .collect()
    };
    for hc in &hcs {
        if let Err(e) = check_one(ctx, rule, net, handle, &texts, hc, applied)? {
            return Some(Err(e));
        }
    }
    Some(Ok(applied))
}

/// One HC output against the net: apply-down from every input spelling first, then apply-up from the output.
fn check_one(
    ctx: &NetCtx,
    rule: &RewriteRuleDef,
    net: &foma::types::Fsm,
    handle: &mut foma::types::ApplyHandle,
    texts: &[String],
    hc: &[Vec<char>],
    applied: bool,
) -> Option<Result<bool, String>> {
    if hc.iter().any(|t| t.is_empty()) {
        return Some(Err(format!(
            "HC image of {:?} has no token in the net's closure",
            texts[0]
        )));
    }
    // Every output spelling HC may be read as (cap 64).
    let mut outs: Vec<String> = vec![String::new()];
    for set in hc {
        let mut next = Vec::new();
        for o in &outs {
            for c in set.iter().take(4) {
                let mut x = o.clone();
                x.push(*c);
                next.push(x);
            }
        }
        outs = next;
        if outs.len() > 64 {
            outs.truncate(64);
        }
    }
    // A featureless node covers every row; the conformance end-to-end test backstops a wrong-target miss there.
    let is_hc = |o: &str| {
        let mut n = 0;
        for (c, set) in o.chars().zip(hc) {
            if !set.contains(&c) {
                return false;
            }
            n += 1;
        }
        n == hc.len() && o.chars().count() == hc.len()
    };
    for t in texts {
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut n = 0;
            for o in handle.down(t) {
                n += 1;
                if is_hc(&o) {
                    return true;
                }
                if n > 200000 {
                    break;
                }
            }
            false
        }));
        if let Ok(true) = found {
            DOWN_RESCUES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Some(Ok(applied));
        }
    }
    for out in &outs {
        let mut n = 0;
        // foma 0.4.2's apply-up can overflow `ipos` on some nets; that is counted, not hidden.
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for inp in handle.up(out) {
                n += 1;
                if texts.contains(&inp) {
                    return true;
                }
                if n > 20000 {
                    break;
                }
            }
            false
        }));
        match found {
            Ok(true) => return Some(Ok(applied)),
            Ok(false) => {}
            Err(_) => {
                record_panic(ctx.label, rule, net, out, &texts[0]);
                return None;
            }
        }
    }
    Some(Err(format!(
        "HC output {:?} for input {:?} (applied={applied}) is not related by the net",
        outs[0], texts[0]
    )))
}
static DOWN_RESCUES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn whole_rule(g: &Grammar, label: &str, tally: &mut Tally) {
    if g.char_tables.len() != 1 {
        return;
    }
    let nets = match phon::compile_nets(g, u64::MAX) {
        Ok(Some(n)) => n,
        Ok(None) => return,
        Err(e) => {
            tally.refused.push(format!("{label}: {}", e.text()));
            return;
        }
    };
    tally.grammars += 1;
    let parts: &CascadeParts = nets.parts();
    let elems = elements(g, parts.rows());
    let ctx = NetCtx { label, g, parts };
    let only = std::env::var("PG_W6_WHOLE_RULE_RULE").ok();
    for part in &parts.rules {
        let Some(rule) = g.prules.iter().find_map(|r| match r {
            PhonRuleDef::Rewrite(r) if r.xml_id == part.rule => Some(r),
            _ => None,
        }) else {
            continue;
        };
        if only.as_deref().is_some_and(|o| o != rule.xml_id) {
            continue;
        }
        let is_deletion =
            !rule.lhs.nodes.is_empty() && rule.subrules.iter().any(|sub| sub.rhs.nodes.is_empty());
        match std::env::var("PG_W6_WHOLE_RULE_KIND").as_deref() {
            Ok("deletion") if !is_deletion => continue,
            Ok("other") if is_deletion => continue,
            _ => {}
        }
        let mut handle = foma::apply::apply_init(&part.net);
        let e = elems.len() as u64;
        let total: u64 = (1..=max_len())
            .map(|l| e.saturating_pow(l))
            .fold(0u64, |a, b| a.saturating_add(b));
        let exhaustive = total <= limit();
        let cases = if exhaustive { total } else { sample() };
        let mut rng = Rng(SEED ^ (rule.xml_id.len() as u64) ^ 0xabcd);
        let (mut ran, mut hit, mut skipped) = (0u64, 0u64, 0u64);
        let mut misses = Vec::new();
        for case in 0..cases {
            let mut idxs: Vec<usize> = Vec::new();
            if exhaustive {
                let mut c = case;
                let mut len = 1u32;
                while c >= e.pow(len) {
                    c -= e.pow(len);
                    len += 1;
                }
                for _ in 0..len {
                    idxs.push((c % e) as usize);
                    c /= e;
                }
            } else {
                let len = 1 + rng.next() % u64::from(max_len());
                for _ in 0..len {
                    idxs.push((rng.next() % e) as usize);
                }
            }
            if std::env::var_os("PG_W6_WHOLE_RULE_TARGETED").is_some() {
                idxs = targeted(g, rule, &elems, &mut rng).unwrap_or(idxs);
            }
            let string: Vec<BlockNode> = idxs.iter().map(|&i| elems[i].node.clone()).collect();
            match net_check(&ctx, rule, &part.net, &mut handle, &string) {
                None => skipped += 1,
                Some(Ok(a)) => {
                    ran += 1;
                    hit += u64::from(a);
                }
                Some(Err(m)) => {
                    ran += 1;
                    misses.push(format!(
                        "{label} whole-rule rule {} ({}): {m}",
                        rule.xml_id,
                        if is_deletion { "deletion" } else { "other" }
                    ));
                    if misses.len() > 5 {
                        break;
                    }
                }
            }
        }
        println!("W6R {label} rule {} del={is_deletion} exhaustive={exhaustive} ran={ran} applied={hit} skipped={skipped} misses={}", rule.xml_id, misses.len());
        let stat = tally
            .nets
            .entry(if is_deletion { "deletion" } else { "other" }.to_owned())
            .or_default();
        stat.0 += ran;
        stat.1 += hit;
        stat.2 += skipped;
        tally.net_misses.extend(misses);
    }
}

#[test]
fn w6_nets_contain_single_rule_synthesis() {
    let mut tally = Tally::default();
    let filter = std::env::var("PG_W6_WHOLE_RULE_GRAMMAR").ok();
    if let Ok(path) = std::env::var("PG_W6_WHOLE_RULE_XML") {
        let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let g = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{path}: {e}"));
        whole_rule(&g, &path, &mut tally);
        println!(
            "W6R xml grammars={} refused={:?} misses={} panics={} down_rescues={} nets={:?}",
            tally.grammars,
            tally.refused,
            tally.net_misses.len(),
            APPLY_PANICS.load(std::sync::atomic::Ordering::Relaxed),
            DOWN_RESCUES.load(std::sync::atomic::Ordering::Relaxed),
            tally.nets
        );
        for m in &tally.net_misses {
            println!("W6R net-miss {m}");
        }
        assert_eq!(tally.grammars, 1, "{path}: refused={:?}", tally.refused);
        let applied: u64 = tally.nets.values().map(|n| n.1).sum();
        assert!(
            applied > 0,
            "{path}: no rule applied; use PG_W6_WHOLE_RULE_TARGETED"
        );
        assert!(
            tally.net_misses.is_empty(),
            "{} misses",
            tally.net_misses.len()
        );
        return;
    }
    for f in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        let label = f.label();
        if filter.as_deref().is_some_and(|x| !label.contains(x)) {
            continue;
        }
        let xml = f.load_grammar_xml();
        let Ok(g) = pg_grammar::load(&xml) else {
            continue;
        };
        whole_rule(&g, &label, &mut tally);
    }
    for (k, (ran, hit, skipped)) in &tally.nets {
        println!("W6R net {k}: strings={ran} applied={hit} no_token_skipped={skipped}");
    }
    println!(
        "W6R grammars={} refused={} misses={} panics={} down_rescues={}",
        tally.grammars,
        tally.refused.len(),
        tally.net_misses.len(),
        APPLY_PANICS.load(std::sync::atomic::Ordering::Relaxed),
        DOWN_RESCUES.load(std::sync::atomic::Ordering::Relaxed)
    );
    for r in &tally.refused {
        println!("W6R refused {r}");
    }
    for m in &tally.net_misses {
        println!("W6R net-miss {m}");
    }
    if std::env::var_os("PG_W6_WHOLE_RULE_GRAMMAR").is_none() {
        for kind in ["deletion", "other"] {
            let (ran, hit, _) = tally.nets.get(kind).copied().unwrap_or_default();
            assert!(
                ran > 0 && hit > 0,
                "{kind}: ran {ran}, applied {hit}: vacuous"
            );
        }
    }
    // Apply-up can overflow inside foma; none is expected, so any panic leaves a case unchecked.
    assert_eq!(APPLY_PANICS.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert!(
        tally.net_misses.is_empty(),
        "{} misses",
        tally.net_misses.len()
    );
}

/// A string built from the rule's own environment and focus nodes, so the rule can apply.
fn targeted(
    g: &Grammar,
    rule: &RewriteRuleDef,
    elems: &[Element],
    rng: &mut Rng,
) -> Option<Vec<usize>> {
    use pg_grammar::model::PatternNode;
    let table = &g.char_tables[0];
    let sub = &rule.subrules[(rng.next() as usize) % rule.subrules.len()];
    let mut nodes: Vec<&PatternNode> = Vec::new();
    if let Some(l) = &sub.left_env {
        nodes.extend(l.nodes.iter());
    }
    let reps = 1 + (rng.next() % 2) as usize;
    for _ in 0..reps {
        nodes.extend(rule.lhs.nodes.iter());
    }
    if let Some(r) = &sub.right_env {
        nodes.extend(r.nodes.iter());
    }
    let mut out = Vec::new();
    if rng.next().is_multiple_of(2) {
        out.push((rng.next() as usize) % elems.len());
    }
    for node in nodes {
        let cands: Vec<usize> = match node {
            PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary => elems
                .iter()
                .enumerate()
                .filter(|(_, e)| matches!(e.node, BlockNode::Boundary(b) if b == *id))
                .map(|(i, _)| i)
                .collect(),
            PatternNode::CharDef(_) | PatternNode::Context(_) => {
                let lanes = pg_rules::rewrite::node_full_lanes(g, table, node);
                elems
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| match &e.node {
                        BlockNode::Segment { lanes: l, cd } => {
                            if let PatternNode::CharDef(id) = node {
                                if (*cd as usize) < table.len() {
                                    return *cd == id.0;
                                }
                            }
                            l.iter().zip(&lanes).all(|(a, b)| *a == 0 || a & b != 0)
                        }
                        _ => false,
                    })
                    .map(|(i, _)| i)
                    .collect()
            }
            PatternNode::Anchor(_) => continue,
            _ => return None,
        };
        if cands.is_empty() {
            return None;
        }
        out.push(cands[(rng.next() as usize) % cands.len()]);
    }
    if rng.next().is_multiple_of(2) {
        out.push((rng.next() as usize) % elems.len());
    }
    Some(out)
}
