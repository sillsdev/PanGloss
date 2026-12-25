//! Pure-Rust root-only overlay layer (`S`) for plain `screen` with supplied roots (#1582, #1698).

use std::collections::HashMap;
use std::sync::Arc;

use pg_cascade::screen::Screen;
use pg_cascade::{
    BuildMeter, ExtraTop, Input, NfaBuilder, Output, ReduceCaps, SUPPLIED_TOP_MAX_BYTES,
};
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};
use pg_lexicon::LexiconSnapshot;
use pg_parse::SuppliedRoot;

/// Compiled, bounded overlay table for one `(slot_idx, lexicon_revision, universe)`.
pub(crate) struct SuppliedTop {
    extra_top: ExtraTop,
}

impl SuppliedTop {
    pub(crate) fn extra_top(&self) -> &ExtraTop {
        &self.extra_top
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

/// How plain `screen` should handle supplied roots for one request.
#[derive(Clone, Default)]
pub(crate) enum SuppliedOverlay {
    /// No active supplied roots (official entries only, or suppressions only in `Lex`).
    #[default]
    None,
    /// Safe root-only overlay layer `S` built within [`SUPPLIED_TOP_MAX_BYTES`].
    Ready(Arc<SuppliedTop>),
    /// Overlay ineligible or over [`SUPPLIED_TOP_MAX_BYTES`]; keep `undecided(lexicon.supplied-roots)`.
    Fallback,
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
            SuppliedOverlay::Ready(top) => match screen.set_union_top(top.extra_top().clone()) {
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
            },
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

/// Exact HC non-head admission check: true if any root can be a non-head of a compounding rule in `g`.
pub(crate) fn non_head_admits_any(g: &Grammar, roots: &[&SuppliedRoot]) -> bool {
    if roots.is_empty() {
        return false;
    }
    let rules: Vec<_> = g
        .mrules
        .iter()
        .enumerate()
        .filter_map(|(ri, r)| match r {
            MorphRuleDef::Compounding(rule) => Some((rule, strata_listing(g, MRuleId(ri as u32)))),
            _ => None,
        })
        .collect();
    if rules.is_empty() {
        return false;
    }
    for root in roots {
        for (rule, strata) in &rules {
            // A rule listed in no stratum is checked conservatively across all strata.
            let stratum_ok =
                strata.is_empty() || strata.iter().any(|&s| root.stratum.0 as usize <= s);
            if stratum_ok
                && pg_featstruct::is_unifiable(
                    g.fs_interner.get(rule.non_head_required_syn_fs),
                    &root.syn_fs,
                )
                && rule
                    .non_head_prod_restrictions_mpr
                    .compound_match(&root.mpr)
            {
                return true;
            }
        }
    }
    false
}

/// Builds a bounded root-only [`SuppliedTop`] over `g`'s single char table (`None` if ineligible or over cap).
pub(crate) fn build_supplied_top<'a>(
    g: &Grammar,
    universe: u32,
    roots: impl IntoIterator<Item = &'a SuppliedRoot>,
) -> Option<SuppliedTop> {
    if g.char_tables.len() != 1 {
        return None;
    }
    let roots: Vec<&SuppliedRoot> = roots.into_iter().collect();
    if roots.is_empty() || non_head_admits_any(g, &roots) {
        return None;
    }
    let table = &g.char_tables[0];
    let step_limit = BuildMeter::default_limits().limits().1;
    let mut meter = BuildMeter::new(SUPPLIED_TOP_MAX_BYTES, step_limit);
    let mut b = NfaBuilder::new("SuppliedTop", universe, &mut meter);
    let start = b.add_state(false).ok()?;
    b.set_start(start);
    let end = b.add_state(true).ok()?;
    let mut children: HashMap<(u32, u32), u32> = HashMap::new();
    for root in roots {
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
        b.add_arc(at, Input::Eps, Output::Eps, end, &[], 0, 0)
            .ok()?;
    }
    let raw = b.finish();
    let reduced = raw.reduced(ReduceCaps::default());
    let extra_top = ExtraTop::read(&reduced, SUPPLIED_TOP_MAX_BYTES).ok()?;
    Some(SuppliedTop { extra_top })
}

/// Compiles a cacheable [`SuppliedTop`]: `Ok(None)` if suppressions only, `Err(())` to fall back.
pub(crate) fn compile_snapshot_top(
    g: &Grammar,
    universe: u32,
    snapshot: &LexiconSnapshot,
) -> Result<Option<Arc<SuppliedTop>>, ()> {
    if snapshot.overlay().has_wildcards() {
        return Err(());
    }
    let active = snapshot.active_roots();
    if active.is_empty() {
        return Ok(None);
    }
    build_supplied_top(g, universe, active.values())
        .map(|top| Some(Arc::new(top)))
        .ok_or(())
}
