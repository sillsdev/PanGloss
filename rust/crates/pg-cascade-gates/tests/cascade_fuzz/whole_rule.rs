//! HC single-rule synthesis against the W6 joint nets, by apply-down: PANGLOSS_FUZZ_SCALE=full (the merge queue) runs every shard, otherwise two of the sixteen; set PG_W6_WHOLE_RULE_FULL=1 for the full run, PG_W6_WHOLE_RULE_XML=<grammar.xml> for one grammar.

use pg_foma::cascade_intersect::phon;
use pg_foma::cascade_parts::CascadeParts;
use pg_grammar::chardef::{CharDefId, CharDefKind};
use pg_grammar::model::{Grammar, PhonRuleDef, RewriteRuleDef};
use pg_rules::rewrite::synthesis::synthesize;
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

#[derive(Clone, Copy, Default, PartialEq)]
enum Plant {
    #[default]
    None,
    Empty,
    OneSiteLess,
}

#[derive(Default)]
struct Tally {
    grammars: usize,
    refused: Vec<String>,
    nets: std::collections::BTreeMap<String, (u64, u64, u64)>,
    net_misses: Vec<String>,
    /// HC-changed strings the site net of a rule with a sites layer was asked about.
    site_checked: u64,
    /// The planted defect on every site net.
    plant: Plant,
}
struct NetCtx<'a> {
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

/// HC's synthesis and the net on `string`: `Ok(applied)` when related, `Err` on a miss, `None` with no token. A string HC changes must also be an input where the site net changes something.
fn net_check(
    ctx: &NetCtx,
    rule: &RewriteRuleDef,
    net: &foma::types::Fsm,
    site: Option<&foma::types::Fsm>,
    site_checked: &mut u64,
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
        if let Err(e) = check_one(net, &texts, hc, applied)? {
            return Some(Err(e));
        }
    }
    if let Some(site) = site {
        for hc in hcs.iter().filter(|h| **h != input) {
            *site_checked += 1;
            if check_one(site, &texts, hc, true)?.is_err() {
                return Some(Err(format!(
                    "HC changes {:?} but the site net does not relate it to HC's output",
                    texts[0]
                )));
            }
        }
    }
    Some(Ok(applied))
}

/// One HC output against the net, decided exactly: some input spelling composed with the net and the HC output language is non-empty.
fn check_one(
    net: &foma::types::Fsm,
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
    // A featureless node covers every row; the conformance end-to-end test backstops a wrong-target miss there.
    let opts = foma::options::FomaOptions::default();
    let quote = |c: char| format!("\"{c}\"");
    let image = if hc.is_empty() {
        "0".to_owned()
    } else {
        let sets: Vec<String> = hc
            .iter()
            .map(|set| {
                let alts: Vec<String> = set.iter().map(|c| quote(*c)).collect();
                format!("[{}]", alts.join(" | "))
            })
            .collect();
        format!("[{}]", sets.join(" "))
    };
    let mut netc = net.clone();
    for t in texts {
        let input = if t.is_empty() {
            "0".to_owned()
        } else {
            let body: Vec<String> = t.chars().map(quote).collect();
            format!("[{}]", body.join(" "))
        };
        let a = foma::regex::fsm_parse_regex(&opts, &input, None, None).unwrap();
        let b = foma::regex::fsm_parse_regex(&opts, &image, None, None).unwrap();
        let n = foma::structures::fsm_copy(&mut netc);
        let c = foma::constructions::fsm_compose(&opts, a, n);
        let mut d = foma::constructions::fsm_compose(&opts, c, b);
        if !foma::structures::fsm_isempty(&opts, &mut d) {
            return Some(Ok(applied));
        }
    }
    let out: String = hc.iter().map(|set| set[0]).collect();
    Some(Err(format!(
        "HC output {out:?} for input {:?} (applied={applied}) is not related by the net",
        texts[0]
    )))
}

/// The site net with the planted defect applied: nothing, an empty language, or the first changing string's spelling cut out of the net.
fn plant_site(net: &foma::types::Fsm, plant: Plant) -> foma::types::Fsm {
    let opts = foma::options::FomaOptions::default();
    let n = net.clone();
    match plant {
        Plant::None => n,
        Plant::Empty => foma::structures::fsm_empty_set(),
        Plant::OneSiteLess => {
            // Cut every input containing one real token (skipping erased @PG_ markers): the sites behind that token are lost.
            let Some(sym) = n
                .sigma
                .iter()
                .find(|x| x.number >= 3 && !x.symbol.starts_with("@PG_"))
                .map(|x| x.symbol.clone())
            else {
                return foma::structures::fsm_empty_set();
            };
            let cut =
                foma::regex::fsm_parse_regex(&opts, &format!("~[?* \"{sym}\" ?*]"), None, None)
                    .unwrap();
            foma::constructions::fsm_compose(&opts, cut, n)
        }
    }
}

fn whole_rule(g: &Grammar, label: &str, shard: Option<usize>, tally: &mut Tally) {
    if g.char_tables.len() != 1 {
        return;
    }
    let nets = match phon::compile_nets(
        g,
        u64::MAX,
        phon::OpCaps::NONE,
        &pg_cascade::Interrupt::never(),
    ) {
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
    let ctx = NetCtx { g, parts };
    let only = std::env::var("PG_W6_WHOLE_RULE_RULE").ok();
    for (k, part) in parts.rules.iter().enumerate() {
        let site = nets.site_net(k).map(|n| plant_site(n, tally.plant));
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
            if shard.is_some_and(|k| case as usize % SHARDS != k) {
                continue;
            }
            let string: Vec<BlockNode> = idxs.iter().map(|&i| elems[i].node.clone()).collect();
            match net_check(
                &ctx,
                rule,
                &part.net,
                site.as_ref(),
                &mut tally.site_checked,
                &string,
            ) {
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

const SHARDS: usize = 16;
/// Grammars whose strings dominate the run, so their strings are dealt out across every shard.
const SPREAD: &[&str] = &[
    "nullable-disagree-bounded-ltr-left",
    "deletion-cells-affix",
    "simultaneous-subrule-genuine-overlap",
];

/// Runs the grammars owned by `shard` plus its share of the spread grammars; a single-grammar env run is unsharded.
fn whole_rule_shard(shard: usize) {
    let mut tally = Tally::default();
    let filter = std::env::var("PG_W6_WHOLE_RULE_GRAMMAR").ok();
    if let Ok(path) = std::env::var("PG_W6_WHOLE_RULE_XML") {
        let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let g = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{path}: {e}"));
        whole_rule(&g, &path, None, &mut tally);
        println!(
            "W6R xml grammars={} refused={:?} misses={} nets={:?}",
            tally.grammars,
            tally.refused,
            tally.net_misses.len(),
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
    let single = filter.is_some();
    // PANGLOSS_FUZZ_SCALE: a small run covers two of the sixteen shards (a neighbouring pair, so the two heavy shards 4 and 12 fall in different runs), the commit rotating which.
    if !single && !super::cascade_fuzz::fuzz_scale().runs_item(shard / 2) {
        println!("W6R shard {shard}: skipped at the small fuzz scale");
        return;
    }
    for (i, f) in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
            .into_iter()
            .enumerate()
    {
        let label = f.label();
        if filter.as_deref().is_some_and(|x| !label.contains(x)) {
            continue;
        }
        // A grammar goes whole to one shard; a spread grammar's strings go to every shard.
        let strings = if single {
            None
        } else if SPREAD.iter().any(|s| label.contains(s)) {
            Some(shard)
        } else if i % SHARDS == shard {
            None
        } else {
            continue;
        };
        let xml = f.load_grammar_xml();
        let Ok(g) = pg_grammar::load(&xml) else {
            continue;
        };
        whole_rule(&g, &label, strings, &mut tally);
    }
    for (k, (ran, hit, skipped)) in &tally.nets {
        println!("W6R net {k}: strings={ran} applied={hit} no_token_skipped={skipped}");
    }
    println!("W6R site-checked={}", tally.site_checked);
    println!(
        "W6R grammars={} refused={} misses={}",
        tally.grammars,
        tally.refused.len(),
        tally.net_misses.len(),
    );
    for r in &tally.refused {
        println!("W6R refused {r}");
    }
    for m in &tally.net_misses {
        println!("W6R net-miss {m}");
    }
    if !single {
        assert!(tally.grammars > 0, "shard {shard}: no grammar admitted");
        let (ran, hit) = tally
            .nets
            .values()
            .fold((0, 0), |a, n| (a.0 + n.0, a.1 + n.1));
        assert!(
            ran > 0 && hit > 0,
            "shard {shard}: ran {ran}, applied {hit}: vacuous"
        );
    }
    assert!(
        tally.net_misses.is_empty(),
        "{} misses",
        tally.net_misses.len()
    );
}

/// Every shard checks aggregate non-vacuity; this checks each rule kind applies, stopping at the first fixtures that prove both.
#[test]
fn w6_whole_rule_each_kind_applies() {
    let mut tally = Tally::default();
    let applies = |t: &Tally, k: &str| t.nets.get(k).is_some_and(|n| n.0 > 0 && n.1 > 0);
    for f in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        let label = f.label();
        if SPREAD.iter().any(|s| label.contains(s)) {
            continue;
        }
        if let Ok(g) = pg_grammar::load(&f.load_grammar_xml()) {
            whole_rule(&g, &label, None, &mut tally);
        }
        if applies(&tally, "deletion") && applies(&tally, "other") {
            break;
        }
    }
    for kind in ["deletion", "other"] {
        let (ran, hit, _) = tally.nets.get(kind).copied().unwrap_or_default();
        assert!(
            ran > 0 && hit > 0,
            "{kind}: ran {ran}, applied {hit}: vacuous"
        );
    }
    assert!(
        tally.net_misses.is_empty(),
        "{} misses",
        tally.net_misses.len()
    );
}

/// HC-changed (string, output) pairs the site check must see over every fixture but the spread grammar: measured 3799, so the floor is calibrated and must be re-measured on a fixture change. Every shard runs the same check too.
const SITE_FLOOR: u64 = 2000;

fn run_site_fixtures(plant: Plant, stop: impl Fn(&Tally) -> bool) -> Tally {
    let mut tally = Tally {
        plant,
        ..Tally::default()
    };
    for f in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        let label = f.label();
        if SPREAD.iter().any(|s| label.contains(s)) {
            continue;
        }
        if let Ok(g) = pg_grammar::load(&f.load_grammar_xml()) {
            whole_rule(&g, &label, None, &mut tally);
        }
        if stop(&tally) {
            break;
        }
    }
    tally
}

/// Every fixture's site nets contain HC's output wherever HC changes a short string, and the check is not vacuous (#781).
#[test]
fn w6_site_nets_contain_hc_output_for_every_fixture() {
    let tally = run_site_fixtures(Plant::None, |_| false);
    println!("W6R site-checked={}", tally.site_checked);
    assert!(
        tally.site_checked >= SITE_FLOOR,
        "site containment saw {} HC-changed strings, under the floor {SITE_FLOOR}",
        tally.site_checked
    );
    assert!(
        tally.net_misses.is_empty(),
        "{:?}",
        &tally.net_misses[..tally.net_misses.len().min(5)]
    );
}

/// A site net that is empty, or that lost the sites behind one symbol, must turn the check red.
#[test]
fn w6_site_check_goes_red_on_empty_and_narrowed_site_nets() {
    for plant in [Plant::Empty, Plant::OneSiteLess] {
        let tally = run_site_fixtures(plant, |t| !t.net_misses.is_empty());
        assert!(
            tally
                .net_misses
                .iter()
                .any(|m| m.contains("site net does not relate")),
            "{} checks, no site miss",
            tally.site_checked
        );
    }
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard0() {
    whole_rule_shard(0);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard1() {
    whole_rule_shard(1);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard2() {
    whole_rule_shard(2);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard3() {
    whole_rule_shard(3);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard4() {
    whole_rule_shard(4);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard5() {
    whole_rule_shard(5);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard6() {
    whole_rule_shard(6);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard7() {
    whole_rule_shard(7);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard8() {
    whole_rule_shard(8);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard9() {
    whole_rule_shard(9);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard10() {
    whole_rule_shard(10);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard11() {
    whole_rule_shard(11);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard12() {
    whole_rule_shard(12);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard13() {
    whole_rule_shard(13);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard14() {
    whole_rule_shard(14);
}

#[test]
fn w6_nets_contain_single_rule_synthesis_shard15() {
    whole_rule_shard(15);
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
                let lanes = pg_rules::rewrite::mut_shape::node_full_lanes(g, table, node);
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
