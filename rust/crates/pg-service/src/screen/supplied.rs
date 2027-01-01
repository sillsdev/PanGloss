//! Pure-Rust root-only overlay layer (`S`) for plain `screen` with supplied roots (#1582, #1698).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use super::nh_witness::{NonHeadWitness, WitnessBuildError};
use pg_cascade::screen::Screen;
use pg_cascade::{
    BuildMeter, ExtraTop, Input, NfaBuilder, NfaLayer, Output, ReduceCaps, Tag,
    SUPPLIED_TOP_MAX_BYTES,
};
#[cfg(not(target_arch = "wasm32"))]
use pg_foma::cascade_intersect::query::{
    SuppliedQueryEntry, SuppliedQueryState, SuppliedRealization,
};
use pg_grammar::model::{CompoundingRuleDef, Grammar, MRuleId, MorphRuleDef, StratumId};
use pg_lexicon::LexiconSnapshot;
#[cfg(not(target_arch = "wasm32"))]
use pg_lexicon::{EntryAuthority, ValidationState};
use pg_parse::SuppliedRoot;

/// Failure mode when compiling a snapshot's supplied overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompileSuppliedErr {
    /// Permanent fallback for this `(revision, universe)` (wildcards, caps, unsupported shape).
    Fallback,
    /// Interrupted or non-blocking cache miss; callers must not cache permanent fallback.
    Transient,
}

/// Compiled, bounded overlay table for one `(slot_idx, lexicon_revision, universe)`.
pub(crate) struct SuppliedTop {
    extra_top: ExtraTop,
    #[cfg(not(target_arch = "wasm32"))]
    raw: NfaLayer,
    #[cfg(not(target_arch = "wasm32"))]
    query_entries: Vec<SuppliedQueryEntry>,
    #[cfg(not(target_arch = "wasm32"))]
    nh_witness: Option<Arc<NonHeadWitness>>,
    /// Lazily compiled Tier-1 acceptor for `extra_top ∘ Z` (`None` = unbuilt, `Some(None)` = ineligible/over cap).
    extra_surface: std::sync::Mutex<Option<Option<pg_cascade::ExtraSurface>>>,
    /// Single-flight guard so concurrent requests do not duplicate `build_extra_surface_nfa`.
    extra_surface_build_lock: std::sync::Mutex<()>,
}

impl SuppliedTop {
    pub(crate) fn extra_top(&self) -> &ExtraTop {
        &self.extra_top
    }

    /// Cached Tier-1 overlay acceptor state (`None` when not yet attempted).
    pub(crate) fn cached_extra_surface(&self) -> Option<Option<pg_cascade::ExtraSurface>> {
        self.extra_surface
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Stores the result of attempting to build this overlay's Tier-1 acceptor.
    pub(crate) fn set_extra_surface(&self, surface: Option<pg_cascade::ExtraSurface>) {
        *self
            .extra_surface
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(surface);
    }

    /// Serializes lazy `ExtraSurface` construction for this overlay revision.
    pub(crate) fn extra_surface_build_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.extra_surface_build_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn raw(&self) -> &NfaLayer {
        &self.raw
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn query_entries(&self) -> &[SuppliedQueryEntry] {
        &self.query_entries
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn nh_witness(&self) -> Option<&Arc<NonHeadWitness>> {
        self.nh_witness.as_ref()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn bytes(&self) -> u64 {
        self.extra_top.bytes()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn state_count(&self) -> usize {
        self.extra_top.state_count()
    }
}

impl std::fmt::Debug for SuppliedTop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SuppliedTop").finish_non_exhaustive()
    }
}

/// How `screen` should handle supplied roots for one request.
#[derive(Clone, Debug, Default)]
pub(crate) enum SuppliedOverlay {
    /// No active supplied roots (official entries only, or suppressions only in `Lex`).
    #[default]
    None,
    /// Safe root-only overlay layer `S` built within [`SUPPLIED_TOP_MAX_BYTES`].
    Ready(Arc<SuppliedTop>),
    /// Overlay ineligible or over [`SUPPLIED_TOP_MAX_BYTES`]; keep `undecided(lexicon.supplied-roots)`.
    Fallback,
}

impl SuppliedOverlay {
    /// Whether a screen with either overlay attached writes the same top layer.
    pub(crate) fn same_top(&self, other: &SuppliedOverlay) -> bool {
        match (self, other) {
            (SuppliedOverlay::None, SuppliedOverlay::None) => true,
            (SuppliedOverlay::Ready(a), SuppliedOverlay::Ready(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn extra_raw(&self) -> Option<&NfaLayer> {
        match self {
            SuppliedOverlay::Ready(top) => Some(top.raw()),
            SuppliedOverlay::None | SuppliedOverlay::Fallback => None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn nh_witness(&self) -> Option<&Arc<NonHeadWitness>> {
        match self {
            SuppliedOverlay::Ready(top) => top.nh_witness(),
            SuppliedOverlay::None | SuppliedOverlay::Fallback => None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_nh_witness(&self) -> bool {
        self.nh_witness().is_some()
    }
}

/// RAII guard restoring `TopMode::Base` on a locked `Screen` after reuse of its `Scratch`.
pub(crate) struct TopGuard<'a> {
    screen: Option<&'a mut Screen>,
}

impl<'a> TopGuard<'a> {
    pub(crate) fn attach(
        screen: Option<&'a mut Screen>,
        overlay: &SuppliedOverlay,
    ) -> (Self, bool) {
        let Some(screen) = screen else {
            return (
                Self { screen: None },
                matches!(overlay, SuppliedOverlay::Fallback),
            );
        };
        match overlay {
            SuppliedOverlay::None => {
                screen.reset_top();
                (
                    Self {
                        screen: Some(screen),
                    },
                    false,
                )
            }
            SuppliedOverlay::Ready(top) => {
                let attached = match top
                    .cached_extra_surface()
                    .flatten()
                    .filter(|es| screen.extra_surface_matches(top.extra_top(), es))
                {
                    Some(surface) => {
                        screen.set_union_top_with_surface(top.extra_top().clone(), surface)
                    }
                    None => screen.set_union_top(top.extra_top().clone()),
                };
                match attached {
                    Ok(()) => (
                        Self {
                            screen: Some(screen),
                        },
                        false,
                    ),
                    Err(_) => {
                        screen.reset_top();
                        (
                            Self {
                                screen: Some(screen),
                            },
                            true,
                        )
                    }
                }
            }
            SuppliedOverlay::Fallback => {
                screen.reset_top();
                (
                    Self {
                        screen: Some(screen),
                    },
                    true,
                )
            }
        }
    }

    pub(crate) fn screen_mut(&mut self) -> Option<&mut Screen> {
        self.screen.as_deref_mut()
    }

    pub(crate) fn screen_ref(&self) -> Option<&Screen> {
        self.screen.as_deref()
    }
}

impl Drop for TopGuard<'_> {
    fn drop(&mut self) {
        if let Some(screen) = self.screen.as_mut() {
            screen.reset_top();
        }
    }
}

/// Every stratum holding `id` in its rules or template slots, mirroring `pg-foma`'s `strata_listing`.
fn strata_listing(g: &Grammar, id: MRuleId) -> Vec<usize> {
    g.strata
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.mrules.contains(&id)
                || s.templates.iter().any(|&t| {
                    g.templates[t.0 as usize]
                        .slots
                        .iter()
                        .any(|slot| slot.rules.contains(&id))
                })
        })
        .map(|(i, _)| i)
        .collect()
}

struct CompoundingNonHeadRule<'a> {
    rule: &'a CompoundingRuleDef,
    /// Empty when listed in no stratum; `None` closure means flagged rule is admitted conservatively.
    strata: Vec<(usize, Option<Vec<pg_featstruct::FeatureStruct>>)>,
}

impl<'a> CompoundingNonHeadRule<'a> {
    fn collect(g: &'a Grammar) -> Vec<Self> {
        g.mrules
            .iter()
            .enumerate()
            .filter_map(|(ri, r)| match r {
                MorphRuleDef::Compounding(rule) => {
                    let flagged = rule.inflect_before_compounding || rule.derive_before_compounding;
                    let strata = strata_listing(g, MRuleId(ri as u32))
                        .into_iter()
                        .map(|si| {
                            let closure = flagged.then(|| {
                                pg_rules::morph::affixed_non_head::non_head_syn_closure(
                                    g,
                                    rule,
                                    StratumId(si as u8),
                                )
                            });
                            (si, closure.flatten())
                        })
                        .collect();
                    Some(Self { rule, strata })
                }
                _ => None,
            })
            .collect()
    }

    fn admits(&self, g: &Grammar, root: &SuppliedRoot) -> bool {
        let flagged = self.rule.inflect_before_compounding || self.rule.derive_before_compounding;
        // Before-compounding affixes can change MPR features too, so leave MPR wide when flagged.
        if !flagged
            && !self
                .rule
                .non_head_prod_restrictions_mpr
                .compound_match(&root.mpr)
        {
            return false;
        }
        if self.strata.is_empty() {
            return flagged
                || pg_featstruct::is_unifiable(
                    g.fs_interner.get(self.rule.non_head_required_syn_fs),
                    &root.syn_fs,
                );
        }
        for (si, closure) in &self.strata {
            if root.stratum.0 as usize > *si {
                continue;
            }
            let syn_ok = if flagged {
                closure.as_ref().is_none_or(|states| {
                    states
                        .iter()
                        .any(|syn| pg_featstruct::is_unifiable(syn, &root.syn_fs))
                })
            } else {
                pg_featstruct::is_unifiable(
                    g.fs_interner.get(self.rule.non_head_required_syn_fs),
                    &root.syn_fs,
                )
            };
            if syn_ok {
                return true;
            }
        }
        false
    }
}

/// Exact HC non-head admission check: true if any root can be a non-head of a compounding rule in `g`.
pub(crate) fn non_head_admits_any(g: &Grammar, roots: &[&SuppliedRoot]) -> bool {
    if roots.is_empty() {
        return false;
    }
    let rules = CompoundingNonHeadRule::collect(g);
    if rules.is_empty() {
        return false;
    }
    roots
        .iter()
        .any(|root| rules.iter().any(|rule| rule.admits(g, root)))
}

/// Builds a bounded root-only [`SuppliedTop`] over `g`'s single char table (`None` if ineligible or over cap).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_supplied_top<'a>(
    g: &Grammar,
    universe: u32,
    roots: impl IntoIterator<Item = &'a SuppliedRoot>,
) -> Option<SuppliedTop> {
    let tagged: Vec<(&SuppliedRoot, Option<Tag>)> = roots.into_iter().map(|r| (r, None)).collect();
    let (_raw, extra_top) = build_supplied_top_tagged(g, universe, &tagged)?;
    Some(SuppliedTop {
        extra_top,
        #[cfg(not(target_arch = "wasm32"))]
        raw: _raw,
        #[cfg(not(target_arch = "wasm32"))]
        query_entries: Vec::new(),
        #[cfg(not(target_arch = "wasm32"))]
        nh_witness: None,
        extra_surface: std::sync::Mutex::new(None),
        extra_surface_build_lock: std::sync::Mutex::new(()),
    })
}

/// Builds an untagged [`ExtraTop`] for `added` roots only, checking `non_head_admits_any` over all `all_new_active` roots (#1698).
pub(crate) fn build_added_extra_top(
    g: &Grammar,
    universe: u32,
    added: &[&SuppliedRoot],
    all_new_active: &[&SuppliedRoot],
) -> Option<ExtraTop> {
    if g.char_tables.len() != 1 || added.is_empty() || non_head_admits_any(g, all_new_active) {
        return None;
    }
    let tagged: Vec<(&SuppliedRoot, Option<Tag>)> = added.iter().map(|r| (*r, None)).collect();
    let (_raw, extra_top) = build_extra_top_arcs(g, universe, &tagged)?;
    Some(extra_top)
}

fn build_supplied_top_tagged(
    g: &Grammar,
    universe: u32,
    roots: &[(&SuppliedRoot, Option<Tag>)],
) -> Option<(NfaLayer, ExtraTop)> {
    if g.char_tables.len() != 1 {
        return None;
    }
    if roots.is_empty() {
        return None;
    }
    let plain_roots: Vec<&SuppliedRoot> = roots.iter().map(|(r, _)| *r).collect();
    if non_head_admits_any(g, &plain_roots) {
        return None;
    }
    build_extra_top_arcs(g, universe, roots)
}

fn build_extra_top_arcs(
    g: &Grammar,
    universe: u32,
    roots: &[(&SuppliedRoot, Option<Tag>)],
) -> Option<(NfaLayer, ExtraTop)> {
    let table = &g.char_tables[0];
    let step_limit = BuildMeter::default_limits().limits().1;
    let mut meter = BuildMeter::new(SUPPLIED_TOP_MAX_BYTES, step_limit);
    let mut b = NfaBuilder::new("SuppliedTop", universe, &mut meter);
    let start = b.add_state(false).ok()?;
    b.set_start(start);
    let end = b.add_state(true).ok()?;
    let mut children: HashMap<(u32, u32), u32> = HashMap::new();
    for (root, tag) in roots {
        let shape = pg_grammar::segment::segment(table, &root.lexical_spelling).ok()?;
        let mut at = start;
        for (_, _, cd, _) in shape.interior() {
            if cd >= universe {
                return None;
            }
            at = match children.get(&(at, cd)) {
                Some(&next) => next,
                None => {
                    let next = b.add_state(false).ok()?;
                    b.add_arc(at, Input::Eps, Output::Tok(cd), next, &[], 0, 0)
                        .ok()?;
                    children.insert((at, cd), next);
                    next
                }
            };
        }
        let tags: &[Tag] = match tag {
            Some(t) => std::slice::from_ref(t),
            None => &[],
        };
        b.add_arc(at, Input::Eps, Output::Eps, end, tags, 0, 0)
            .ok()?;
    }
    let raw = b.finish();
    let reduced = raw.reduced(ReduceCaps::default());
    let extra_top = ExtraTop::read(&reduced, SUPPLIED_TOP_MAX_BYTES).ok()?;
    Some((raw, extra_top))
}

#[cfg(not(target_arch = "wasm32"))]
fn build_query_entries_with_tags(
    snapshot: &LexiconSnapshot,
    by_entry: &BTreeMap<&str, Vec<&SuppliedRoot>>,
    entry_tags: &HashMap<&str, Tag>,
) -> Vec<SuppliedQueryEntry> {
    let mut out = Vec::with_capacity(snapshot.entries().len());
    for entry in snapshot.entries() {
        let id = entry.id.as_str().to_string();
        let state = match &entry.state {
            ValidationState::Active => {
                let Some(&tag) = entry_tags.get(entry.id.as_str()) else {
                    continue;
                };
                let overrides_official_id = match &entry.authority {
                    EntryAuthority::Supplied => None,
                    EntryAuthority::SuppliedOverride {
                        official_entry_id, ..
                    } => Some(official_entry_id.clone()),
                };
                let realizations = by_entry
                    .get(entry.id.as_str())
                    .map(|roots| {
                        roots
                            .iter()
                            .map(|r| SuppliedRealization {
                                stratum: r.stratum.0 as u32,
                                syn_fs: r.syn_fs.clone(),
                                mpr: r.mpr.clone(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                SuppliedQueryState::Active {
                    tag,
                    overrides_official_id,
                    realizations,
                }
            }
            ValidationState::Superseded { official_entry_id } => SuppliedQueryState::Superseded {
                official_entry_id: official_entry_id.clone(),
            },
            ValidationState::Inactive { .. } => SuppliedQueryState::Inactive,
        };
        out.push(SuppliedQueryEntry { id, state });
    }
    out
}

/// Builds query metadata for a snapshot without compiling `S` (`None` if active entries overflow `Tag::ID_BITS`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn build_query_entries(
    g: &Grammar,
    snapshot: &LexiconSnapshot,
) -> Option<Vec<SuppliedQueryEntry>> {
    let active = snapshot.active_roots();
    let mut by_entry: BTreeMap<&str, Vec<&SuppliedRoot>> = BTreeMap::new();
    for root in active.values() {
        by_entry
            .entry(root.entry_id.as_str())
            .or_default()
            .push(root);
    }
    let base = g.entries.len() as u64;
    if base.saturating_add(by_entry.len() as u64) >= (1u64 << Tag::ID_BITS) {
        return None;
    }
    let mut entry_tags: HashMap<&str, Tag> = HashMap::with_capacity(by_entry.len());
    for (k, &entry_id) in by_entry.keys().enumerate() {
        entry_tags.insert(entry_id, Tag::root((base + k as u64) as u32));
    }
    Some(build_query_entries_with_tags(
        snapshot,
        &by_entry,
        &entry_tags,
    ))
}

/// Compiles a cacheable [`SuppliedTop`]: `Ok(None)` if suppressions only.
pub(crate) fn compile_snapshot_top_with_witness<'a>(
    g: &Grammar,
    universe: u32,
    snapshot: &LexiconSnapshot,
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))] load_analyzer: impl FnOnce() -> Result<
        &'a pg_cascade::CascadeLayers,
        CompileSuppliedErr,
    >,
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))] interrupt: &pg_cascade::Interrupt,
) -> Result<Option<Arc<SuppliedTop>>, CompileSuppliedErr> {
    if snapshot.overlay().has_wildcards() || g.char_tables.len() != 1 {
        return Err(CompileSuppliedErr::Fallback);
    }
    let active = snapshot.active_roots();
    if active.is_empty() {
        return Ok(None);
    }
    let mut by_entry: BTreeMap<&str, Vec<&SuppliedRoot>> = BTreeMap::new();
    for root in active.values() {
        by_entry
            .entry(root.entry_id.as_str())
            .or_default()
            .push(root);
    }
    let base = g.entries.len() as u64;
    if base.saturating_add(by_entry.len() as u64) >= (1u64 << Tag::ID_BITS) {
        return Err(CompileSuppliedErr::Fallback);
    }
    let nh_rules = CompoundingNonHeadRule::collect(g);
    let mut entry_tags: HashMap<&str, Tag> = HashMap::with_capacity(by_entry.len());
    let mut tagged_roots: Vec<(&SuppliedRoot, Option<Tag>)> = Vec::with_capacity(active.len());
    let mut nh_roots: Vec<&SuppliedRoot> = Vec::new();
    for (k, (entry_id, roots)) in by_entry.iter().enumerate() {
        let tag = Tag::root((base + k as u64) as u32);
        entry_tags.insert(*entry_id, tag);
        for root in roots {
            if nh_rules.iter().any(|rule| rule.admits(g, root)) {
                nh_roots.push(*root);
            }
            tagged_roots.push((*root, Some(tag)));
        }
    }
    let (_raw, extra_top) =
        build_extra_top_arcs(g, universe, &tagged_roots).ok_or(CompileSuppliedErr::Fallback)?;
    #[cfg(target_arch = "wasm32")]
    if !nh_roots.is_empty() {
        return Err(CompileSuppliedErr::Fallback);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let nh_witness = if nh_roots.is_empty() {
        None
    } else {
        let analyzer = load_analyzer()?;
        Some(
            NonHeadWitness::build(g, universe, &nh_roots, analyzer, interrupt).map_err(
                |e| match e {
                    WitnessBuildError::Fallback => CompileSuppliedErr::Fallback,
                    WitnessBuildError::Interrupted => CompileSuppliedErr::Transient,
                },
            )?,
        )
    };
    #[cfg(not(target_arch = "wasm32"))]
    let query_entries = build_query_entries_with_tags(snapshot, &by_entry, &entry_tags);
    Ok(Some(Arc::new(SuppliedTop {
        extra_top,
        #[cfg(not(target_arch = "wasm32"))]
        raw: _raw,
        #[cfg(not(target_arch = "wasm32"))]
        query_entries,
        #[cfg(not(target_arch = "wasm32"))]
        nh_witness,
        extra_surface: std::sync::Mutex::new(None),
        extra_surface_build_lock: std::sync::Mutex::new(()),
    })))
}
