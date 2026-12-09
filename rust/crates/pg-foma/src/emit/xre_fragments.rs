//! Pattern and node regex fragments and xre text escaping.

use super::*;

/// Every char-def-set member's representations for a `[ClassName]` natural-class `Shape` node — the emission-side rendering of the same member set `pg_parse::root_trie`'s trie edges consult for matching.
pub(super) fn class_node_representations(
    table: &CharDefTable,
    cd_set: EffectiveCdSet<'_>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (id, cd) in table.iter() {
        if cd.kind() != CharDefKind::Segment {
            continue;
        }
        let member = match cd_set {
            EffectiveCdSet::Singleton(s) => s == id.0,
            EffectiveCdSet::Unrestricted => true,
            EffectiveCdSet::Members(b) => b.contains(id.0),
        };
        if member {
            out.extend(cd.representations_nfd().iter().cloned());
        }
    }
    out
}

/// One interior shape node's own alternatives before either flag is applied -- shared by `node_alternatives` and the pattern-route regex builder so neither re-derives what a node's segment/class means.
pub(super) fn node_base_alternatives(
    table: &CharDefTable,
    shape: &Shape,
    i: usize,
    char_def: u32,
) -> Vec<String> {
    let mut reps: Vec<String> = if char_def != pg_shape::NO_CHAR_DEF {
        table
            .get(CharDefId(char_def))
            .representations_nfd()
            .to_vec()
    } else {
        class_node_representations(table, shape.node_cd_set(i))
    };
    if reps.is_empty() {
        // Defensive: neither case occurs in practice, but treat as silent epsilon rather than dropping the whole allomorph.
        reps.push(String::new());
    }
    reps
}

/// One interior shape node's alternatives, shared by [`pattern_variants`] and `root_variant_census` (`test-support` only) so the census cannot drift from the emitter it measures.
pub(super) fn node_alternatives(
    table: &CharDefTable,
    shape: &Shape,
    i: usize,
    char_def: u32,
    flags: pg_shape::NodeFlags,
) -> Vec<String> {
    let mut reps = node_base_alternatives(table, shape, i, char_def);
    if flags.is_iterative() {
        let base = reps.clone();
        let mut repeated = base.clone();
        for _ in 0..PATTERN_ITER_CAP {
            let mut next = Vec::with_capacity(repeated.len() * base.len());
            for prev in &repeated {
                for r in &base {
                    next.push(format!("{prev}{r}"));
                }
            }
            reps.extend(next.iter().cloned());
            repeated = next;
        }
    }
    if flags.is_optional() {
        reps.push(String::new());
    }
    reps.sort_unstable();
    reps.dedup();
    reps
}

/// Every concrete surface spelling a lexical PATTERN root allomorph (`RootAllomorphDef::is_pattern`
/// — module doc "Not emittable as literal lexc" v1) CAN realize as, computed directly from the
/// allomorph's own already-parsed `Shape` (built once at grammar load by
/// `pg_grammar::segment::segment_with_patterns`) rather than re-parsing the authored text's bracket
/// syntax a second time — the `Shape` already carries exactly what the pattern means: a
/// `[ClassName]` reference is a `NO_CHAR_DEF` node whose char-def-set is the class's real member set
/// (`class_node_representations`); `([ClassName])`/`[ClassName]*` set the node's
/// `OPTIONAL`/`ITERATIVE` flags (`pg_shape::NodeFlags`).
///
/// Walks the interior nodes left to right, taking the CARTESIAN PRODUCT of each node's own
/// alternatives (mirroring `surface_variants`'s representation-variant product, same
/// [`REP_VARIANT_BYTE_BUDGET`]): a concrete `Segment` node contributes its own char-def's
/// representations (`Boundary`-kind nodes are dropped, exactly like `surface_variants`/module doc
/// "Surface spelling"); an abstract class-reference node contributes the union of every member's
/// representations. An `OPTIONAL` node (from `(...)` or a Kleene star) ADDITIONALLY contributes the
/// empty string (the "absent" branch) — upward-safe by construction, since the pattern really does
/// allow that branch (`pg_parse::root_trie`'s own doc notes the ENGINE's trie does NOT honor this
/// flag on a matched node — a documented, intentional divergence from that matching-side quirk;
/// this emitter's job is only to make every candidate the PATTERN's own semantics allow
/// *proposable*, never fewer). An `ITERATIVE` node (Kleene star) further repeats its own
/// alternatives 1..=`PATTERN_ITER_CAP` extra times on top of that — an explicit, bounded
/// under-approximation of the star's true unbounded repetition (never triggered by the reference
/// grammars or the conformance suite's own pattern fixture, whose only patterns are
/// `[Vowel]`/`([Vowel])`, module doc).
///
/// Returns `(variants, limit)` exactly like `surface_variants`.
pub(crate) fn pattern_variants(table: &CharDefTable, shape: &Shape) -> (Vec<String>, VariantLimit) {
    let mut variants: Vec<String> = vec![String::new()];
    let mut exhausted = None;
    let mut unbounded = false;
    for (i, kind, char_def, flags) in shape.interior() {
        if exhausted.is_some() {
            break;
        }
        if kind == NodeKind::Boundary {
            continue; // dropped, same convention as `surface_variants`.
        }
        // A star's language is infinite, so no budget enumerates it: representability, not size.
        unbounded |= flags.is_iterative();
        let reps = node_alternatives(table, shape, i, char_def, flags);

        let mut next = Vec::with_capacity(variants.len().saturating_mul(reps.len().max(1)));
        let mut grown = 0usize;
        'grow: for v in &variants {
            for r in &reps {
                let joined = format!("{v}{r}");
                grown = grown.saturating_add(joined.len());
                if grown > REP_VARIANT_BYTE_BUDGET {
                    exhausted = Some(grown);
                    break 'grow;
                }
                next.push(joined);
            }
        }
        variants = next;
    }
    variants.sort_unstable();
    variants.dedup();
    let limit = if unbounded {
        VariantLimit::Unbounded
    } else if let Some(bytes) = exhausted {
        VariantLimit::BytesExhausted { bytes }
    } else {
        VariantLimit::Complete {
            warn: variants.len() > REP_VARIANT_WARN_THRESHOLD,
        }
    };
    (variants, limit)
}

/// Escapes literal text for a foma XRE `< regex >` lexc entry body, mirroring `nfst_xre`'s own reserved-character set (a wider set than `escape_lexc_text`'s plain-entry escaping).
pub(super) fn escape_xre_text(s: &str) -> String {
    fn needs_escape(c: char) -> bool {
        matches!(
            c,
            '-' | ' '
                | '\t'
                | '\r'
                | '\n'
                | '|'
                | '<'
                | '>'
                | '%'
                | '!'
                | ','
                | '.'
                | '^'
                | ':'
                | '"'
                | ';'
                | '@'
                | '0'
                | '~'
                | '\\'
                | '&'
                | '?'
                | '$'
                | '+'
                | '*'
                | '/'
                | '_'
                | '('
                | ')'
                | '{'
                | '}'
                | ']'
                | '['
                | '#'
                | '`'
                | '\''
                | '='
        )
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if needs_escape(c) {
            out.push('%');
        }
        out.push(c);
    }
    out
}

/// One shape node's own XRE fragment (identity plane): a bracketed union of `node_base_alternatives`, `*`-starred when iterative or `(...)`-optional when merely optional, genuinely unbounded rather than `PATTERN_ITER_CAP`-truncated.
pub(super) fn node_regex_fragment(
    table: &CharDefTable,
    shape: &Shape,
    i: usize,
    char_def: u32,
    flags: pg_shape::NodeFlags,
) -> String {
    let reps = node_base_alternatives(table, shape, i, char_def);
    let escaped: Vec<String> = reps
        .iter()
        .map(|r| {
            if r.is_empty() {
                "0".to_string()
            } else {
                escape_xre_text(r)
            }
        })
        .collect();
    let union = if escaped.len() == 1 {
        escaped.into_iter().next().unwrap()
    } else {
        format!("[{}]", escaped.join("|"))
    };
    if flags.is_iterative() {
        format!("{union}*")
    } else if flags.is_optional() {
        format!("({union})")
    } else {
        union
    }
}

/// The pattern route's bracketed concatenation of every non-`Boundary` interior node's own `node_regex_fragment`, in shape order.
pub(super) fn pattern_shape_regex_body(table: &CharDefTable, shape: &Shape) -> String {
    let mut nodes = Vec::new();
    for (i, kind, char_def, flags) in shape.interior() {
        if kind == NodeKind::Boundary {
            continue;
        }
        nodes.push(node_regex_fragment(table, shape, i, char_def, flags));
    }
    if nodes.is_empty() {
        "[0]".to_string()
    } else {
        format!("[{}]", nodes.join(" "))
    }
}

/// Writes one pattern root's regex-routed entry (`TAG:0 0:body`, lexc's `< regex >` syntax) -- one physical line for the shape's whole language, replacing one `write_tag_entry` line per spelling; `body` must already be bracketed (foma XRE's `:` binds tighter than concatenation).
pub(super) fn write_pattern_root_entry(
    out: &mut String,
    tag_lexc: &str,
    body: &str,
    continuation: &str,
    counts: &mut EmitCounts,
) {
    out.push_str("< ");
    out.push_str(tag_lexc);
    out.push_str(":0 0:");
    out.push_str(body);
    out.push_str(" > ");
    out.push_str(continuation);
    out.push_str(" ;\n");
    counts.lexc_lines += 1;
}
