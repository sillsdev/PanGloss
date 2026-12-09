//! Rule roles, allomorph lookup and the surface text variants of insert actions and allomorph shapes.

use super::*;

/// `OutputAction::Modify`/`InsertContext` carry no concrete text; checked independently of `classify_affix` since an RHS can contain one and still classify as plain Prefix/Suffix.
pub(super) fn has_unemittable_action(rhs: &[OutputAction]) -> bool {
    rhs.iter().any(|a| {
        matches!(
            a,
            OutputAction::Modify(_, _) | OutputAction::InsertContext(_)
        )
    })
}

/// Carries EVERY `InsertSegments` action's `text`/`shape` pair in document order, not just the first — a rule's RHS can legitimately contain more than one, and dropping the rest loses inserted material.
pub(super) enum InsertText<'a> {
    /// A pure zero/null morph: no `InsertSegments` action at all, whether or not the RHS also `Copy`s an input part.
    None,
    /// One `InsertSegments` action's literal text and already-segmented `Shape` per occurrence, in RHS document order — safe to concatenate since only `Role::None`/`Prefix`/`Suffix` ever reach this variant, so no occurrence interleaves with a `Copy`.
    Text { texts: Vec<&'a str> },
}

/// Every `InsertSegments` action's underlying text/shape in `rhs`, in document order — not just the first; see `InsertText::Text` for why concatenation order is always sound here.
pub(super) fn insert_action_texts(rhs: &[OutputAction]) -> InsertText<'_> {
    let mut texts = Vec::new();
    for a in rhs {
        if let OutputAction::InsertSegments { shape, .. } = a {
            texts.push(shape.text.as_str());
        }
    }
    if texts.is_empty() {
        InsertText::None
    } else {
        InsertText::Text { texts }
    }
}

/// `pub(crate)`: `crate::peel::ReduplicationPeeler` reuses this too. Its `redup_rules` and
/// `suffix_surfaces` (see its own `new`) are built only from `AffixProcess`/`Realizational`
/// allomorphs, so a Compounding rule id never reaches this function from that caller either.
pub fn allomorphs_of(g: &Grammar, mid: MRuleId) -> &[AffixAllomorphDef] {
    match &g.mrules[mid.0 as usize] {
        MorphRuleDef::AffixProcess(def) => &def.allomorphs,
        MorphRuleDef::Realizational(def) => &def.allomorphs,
        MorphRuleDef::Compounding(_) => &[],
    }
}

/// `trie.rs::required_category`: the requirement FS a rule imposes (empty `FsId(0)` where C# would say null).
pub(super) fn required_category(g: &Grammar, mid: MRuleId) -> FsId {
    match &g.mrules[mid.0 as usize] {
        MorphRuleDef::AffixProcess(def) => def.required_syn_fs,
        MorphRuleDef::Realizational(def) => def.required_syn_fs,
        MorphRuleDef::Compounding(_) => FsId(0),
    }
}

/// `trie.rs::rule_op`: a rule's primary role, from its FIRST allomorph.
pub fn rule_role(g: &Grammar, mid: MRuleId) -> Role {
    allomorphs_of(g, mid)
        .first()
        .map(|a| classify_affix(&a.rhs))
        .unwrap_or(Role::None)
}

/// Projects a non-final-stratum root into the final character table through phonological rules.
/// A segment is its feature bundle and a table only spells it for one stratum, so the root reaches the surface spelled by whichever final-table segment carries the same bundle (hc.dll `CharacterDefinitionTable.GetMatchingStrReps`).
pub(crate) fn cross_table_root_surface(
    g: &Grammar,
    stratum_table: &CharDefTable,
    text: &str,
    cache: &RuleCache,
) -> Option<String> {
    if std::ptr::eq(stratum_table, surface_table(g)) {
        return None;
    }
    let feat_shape = pg_rules::shape_feat::segment_with_features(g, stratum_table, text).ok()?;
    probe_surface(g, surface_table(g), &feat_shape, cache).filter(|s| !s.is_empty())
}

/// The final table's own spelling of an inner-stratum root's bundles, before any rule runs, when it differs from the root's text: the respelling proper, as distinct from a root both tables spell alike (whatever a later rule then does to it).
pub(crate) fn cross_table_respelling(
    g: &Grammar,
    stratum_table: &CharDefTable,
    text: &str,
) -> Option<String> {
    if std::ptr::eq(stratum_table, surface_table(g)) {
        return None;
    }
    let feat_shape = pg_rules::shape_feat::segment_with_features(g, stratum_table, text).ok()?;
    pg_rules::surface_probe::render_shape(surface_table(g), &feat_shape)
        .filter(|s| !s.is_empty() && s != text)
}

/// Re-encode a shape into final-table tokens, expanding foreign-table NFD representation variants.
pub(crate) fn underlying_shape_variants(
    alphabet: &SegAlphabet<'_>,
    origin_table: &CharDefTable,
    shape: &Shape,
) -> Vec<String> {
    if std::ptr::eq(origin_table, alphabet.table()) {
        return vec![alphabet.encode_shape(shape)];
    }

    let mut variants = vec![String::new()];
    for (_, _, raw_cd, _) in shape.interior() {
        let source = origin_table.get(CharDefId(raw_cd));
        let mut tokens: Vec<char> = source
            .representations_nfd()
            .iter()
            .filter_map(|spelling| alphabet.table().lookup_nfd(spelling))
            .map(|cd| alphabet.token(cd))
            .collect();
        tokens.sort_unstable();
        tokens.dedup();
        if tokens.is_empty() {
            return Vec::new();
        }

        let mut next = Vec::with_capacity(variants.len() * tokens.len());
        for prefix in &variants {
            for token in &tokens {
                let mut encoded = prefix.clone();
                encoded.push(*token);
                next.push(encoded);
            }
        }
        variants = next;
    }
    variants
}

/// Surface spellings for one literal-only action slice, preserving each action's source table.
pub(super) fn surface_insert_action_variants(
    g: &Grammar,
    actions: &[OutputAction],
) -> Option<Vec<String>> {
    if actions.is_empty() {
        return None;
    }
    let mut variants = vec![String::new()];
    for action in actions {
        let OutputAction::InsertSegments { table, shape } = action else {
            return None;
        };
        let (pieces, limit) = surface_variants(g.char_tables.get(table.0 as usize)?, &shape.text)?;
        // Bails on an INCOMPLETE set only; a complete set is usable however large, since this caller needs every spelling or none.
        if limit.drops_spellings() || pieces.is_empty() {
            return None;
        }
        let mut next = Vec::with_capacity(variants.len().saturating_mul(pieces.len()));
        let mut grown = 0usize;
        for prefix in &variants {
            for piece in &pieces {
                let joined = format!("{prefix}{piece}");
                grown = grown.saturating_add(joined.len());
                if grown > REP_VARIANT_BYTE_BUDGET {
                    return None;
                }
                next.push(joined);
            }
        }
        variants = next;
    }
    variants.sort_unstable();
    variants.dedup();
    Some(variants)
}

/// Surface-spelled halves of a one-copy literal circumfix.
pub(super) fn circumfix_surface_texts(
    g: &Grammar,
    allomorph: &AffixAllomorphDef,
) -> Option<Vec<(String, String)>> {
    if allomorph.lhs.len() != 1 {
        return None;
    }
    let rhs = allomorph.rhs.as_slice();
    let mut copies = rhs.iter().enumerate().filter_map(|(index, action)| {
        matches!(action, OutputAction::Copy(PartRef::Input(0))).then_some(index)
    });
    let copy = copies.next()?;
    if copies.next().is_some() || copy == 0 || copy == rhs.len() - 1 {
        return None;
    }
    let prefixes = surface_insert_action_variants(g, &rhs[..copy])?;
    let suffixes = surface_insert_action_variants(g, &rhs[copy + 1..])?;
    let mut pairs = Vec::with_capacity(prefixes.len().saturating_mul(suffixes.len()));
    for prefix in prefixes {
        for suffix in &suffixes {
            pairs.push((prefix.clone(), suffix.clone()));
        }
    }
    Some(pairs)
}

/// Every accepted spelling of `text` with its OWN FIRST SEGMENT removed (module doc, "Junction-
/// aware affix/root emission"): re-run `surface_variants`'s greedy segmentation, skip past any
/// leading `Boundary`-kind matches (structural, already dropped from ordinary output — a root
/// should never actually start with one, but this stays defensive), consume exactly one
/// `Segment`-kind match (possibly multi-CHARACTER, e.g. `"ny"`/`"ng"`/`"kh"`/`"sy"` are each ONE
/// segment), then return `surface_variants` of everything after it. `None` when `text` is
/// entirely boundaries (or empty) — nothing to strip — or fails to segment at all.
pub(crate) fn stripped_variants(
    table: &CharDefTable,
    text: &str,
) -> Option<(Vec<String>, VariantLimit)> {
    let normalized = pg_grammar::nfd::nfd(text);
    let chars: Vec<char> = normalized.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let mut matched: Option<(usize, CharDefKind)> = None;
        for j in (1..=(chars.len() - i)).rev() {
            let candidate: String = chars[i..i + j].iter().collect();
            if let Some(cd_id) = table.lookup_nfd(&candidate) {
                matched = Some((j, table.get(cd_id).kind()));
                break;
            }
        }
        let (j, kind) = matched?;
        i += j;
        if kind == CharDefKind::Segment {
            let remainder: String = chars[i..].iter().collect();
            return surface_variants(table, &remainder);
        }
        // Boundary-kind: not a real segment to strip -- keep scanning for the first one.
    }
    None // nothing but boundaries, or empty text: no segment to strip.
}
