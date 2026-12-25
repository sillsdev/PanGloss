//! Incremental `VerdictCache` survival across whole-entry supplied-lexicon changes (#1698).

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, PoisonError};

use pg_grammar::model::Grammar;
use pg_lexicon::{
    active_override_ids, EntryAuthority, LexiconSnapshot, ReconciliationReport, SuppliedEntry,
    ValidationState,
};
use pg_parse::{AnalysisProvenance, SuppliedRoot};

use crate::session::Session;
use crate::verdict::WordVerdict;

/// Diff classification between two consecutive [`LexiconSnapshot`]s.
enum DiffPlan<'a> {
    /// No active entry changed (e.g. `Inactive`/`Superseded` or `date_*`-only edit).
    NoActiveChange,
    /// Only safe whole non-override `Active` additions and/or removals occurred.
    Incremental {
        removed_ids: HashSet<&'a str>,
        added_roots: Vec<&'a SuppliedRoot>,
        all_new_active: Vec<&'a SuppliedRoot>,
    },
    /// Any soundness precondition failed; clear the slot to fall back cleanly.
    BailOut,
}

fn lock_verdicts(session: &Session) -> std::sync::MutexGuard<'_, crate::verdict::VerdictCache> {
    session
        .overlay
        .verdicts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Applies the verdict-cache invalidation plan for an atomic `old -> new` lexicon transition.
pub(crate) fn apply_lexicon_diff(
    session: &Session,
    slot_idx: usize,
    old: &LexiconSnapshot,
    new: &LexiconSnapshot,
    report: &ReconciliationReport,
) {
    if !report.changed {
        return;
    }
    let old_rev = old.revision();
    let new_rev = new.revision();

    // Fast path: if the slot has nothing cached or already moved past `new_rev`, do no diff work.
    {
        let mut verdicts = lock_verdicts(session);
        match verdicts.revision_of(slot_idx) {
            None => return,
            Some(cached) if cached != old_rev => {
                if cached.number() < new_rev.number() {
                    verdicts.clear_slot(slot_idx);
                }
                return;
            }
            Some(_) => {}
        }
    }

    let grammar = session.grammar_of(slot_idx);
    let (removed_ids, added_roots, all_new_active) = match classify_diff(grammar, old, new) {
        DiffPlan::BailOut => {
            lock_verdicts(session).clear_slot_if_older_than(slot_idx, new_rev);
            return;
        }
        DiffPlan::NoActiveChange => {
            lock_verdicts(session).advance_revision(
                slot_idx,
                old_rev,
                new_rev,
                |_, _| true,
                |_| true,
            );
            return;
        }
        DiffPlan::Incremental {
            removed_ids,
            added_roots,
            all_new_active,
        } => (removed_ids, added_roots, all_new_active),
    };

    // Phase 1: under brief `verdicts` lock, handle pure removals in place or snapshot keys needing add-screen.
    let keys = {
        let mut verdicts = lock_verdicts(session);
        match verdicts.revision_of(slot_idx) {
            None => return,
            Some(cached) if cached != old_rev => {
                if cached.number() < new_rev.number() {
                    verdicts.clear_slot(slot_idx);
                }
                return;
            }
            Some(_) => {}
        }
        if added_roots.is_empty() {
            verdicts.advance_revision(
                slot_idx,
                old_rev,
                new_rev,
                |_, verdict| !verdict.stopped() && !references_removed_id(verdict, &removed_ids),
                |_| true,
            );
            return;
        }
        match verdicts.snapshot_keys_for_screen(slot_idx, old_rev, |verdict| {
            references_removed_id(verdict, &removed_ids)
        }) {
            Some(keys) => keys,
            None => return,
        }
    };

    // Phase 2: build `S_added` and screen on a forked `Screen` with NO `verdicts` or `Screen` locks held.
    let keep_set: HashSet<Arc<str>> = if keys.is_empty() {
        HashSet::new()
    } else {
        let Some(kept) = screen_added_roots(
            session,
            slot_idx,
            grammar,
            &added_roots,
            &all_new_active,
            &keys,
        ) else {
            lock_verdicts(session).clear_slot_if_older_than(slot_idx, new_rev);
            return;
        };
        kept
    };

    // Phase 3: apply allowlist and re-stamp surviving verdicts if `revisions[slot]` is still `old_rev`.
    lock_verdicts(session).advance_revision(
        slot_idx,
        old_rev,
        new_rev,
        |word, verdict| {
            !verdict.stopped()
                && !references_removed_id(verdict, &removed_ids)
                && keep_set.contains(word)
        },
        |word| keep_set.contains(word),
    );
}

fn screen_added_roots(
    session: &Session,
    slot_idx: usize,
    grammar: &Grammar,
    added_roots: &[&SuppliedRoot],
    all_new_active: &[&SuppliedRoot],
    keys: &[Arc<str>],
) -> Option<HashSet<Arc<str>>> {
    if !session.screen_enabled() {
        return None;
    }
    // Passive check: never triggers a synchronous screen build on `Phase::Idle`.
    let screen_session = session.grammars[slot_idx].screens.built()?;
    if screen_session.refusal().is_some() {
        return None;
    }
    let universe = screen_session.universe()?;
    let extra_top =
        crate::screen::build_added_extra_top(grammar, universe, added_roots, all_new_active)?;
    let keep = screen_session.screen_replace_words(extra_top, keys)?;
    Some(
        keys.iter()
            .zip(keep)
            .filter(|&(_, ok)| ok)
            .map(|(word, _)| Arc::clone(word))
            .collect(),
    )
}

fn classify_diff<'a>(
    grammar: &Grammar,
    old: &'a LexiconSnapshot,
    new: &'a LexiconSnapshot,
) -> DiffPlan<'a> {
    if old.gloss_language() != new.gloss_language() {
        return DiffPlan::BailOut;
    }
    if old.overlay().has_wildcards() || new.overlay().has_wildcards() {
        return DiffPlan::BailOut;
    }
    // Compare only SignatureIds present in both snapshots; adding/removing a fresh class mapping is normal.
    for (id, old_sig) in old.mappings() {
        if let Some(new_sig) = new.mappings().get(id) {
            if old_sig != new_sig {
                return DiffPlan::BailOut;
            }
        }
    }
    if active_override_ids(old.entries()) != active_override_ids(new.entries()) {
        return DiffPlan::BailOut;
    }
    if overrides_changed(old.entries(), new.entries()) {
        return DiffPlan::BailOut;
    }

    let old_active = active_entry_map(old.entries());
    let new_active = active_entry_map(new.entries());
    let mut removed_ids = HashSet::new();
    let mut added_ids = HashSet::new();

    for (&id, &old_entry) in &old_active {
        match new_active.get(id) {
            Some(&new_entry) => {
                // Diff full semantic fields including `gloss` (omitted from `active_content_hash`).
                if !entry_semantically_equal(old_entry, new_entry) {
                    return DiffPlan::BailOut;
                }
            }
            None => {
                if matches!(old_entry.authority, EntryAuthority::SuppliedOverride { .. }) {
                    return DiffPlan::BailOut;
                }
                removed_ids.insert(id);
            }
        }
    }
    for (&id, &new_entry) in &new_active {
        if !old_active.contains_key(id) {
            if matches!(new_entry.authority, EntryAuthority::SuppliedOverride { .. }) {
                return DiffPlan::BailOut;
            }
            added_ids.insert(id);
        }
    }

    if removed_ids.is_empty() && added_ids.is_empty() {
        return DiffPlan::NoActiveChange;
    }
    if grammar_blocks_incremental(grammar) {
        return DiffPlan::BailOut;
    }

    let all_new_active: Vec<&SuppliedRoot> = new.active_roots().values().collect();
    let added_roots: Vec<&SuppliedRoot> = if added_ids.is_empty() {
        Vec::new()
    } else {
        let roots: Vec<&SuppliedRoot> = all_new_active
            .iter()
            .copied()
            .filter(|root| added_ids.contains(root.entry_id.as_str()))
            .collect();
        if roots.is_empty() {
            return DiffPlan::BailOut;
        }
        roots
    };

    DiffPlan::Incremental {
        removed_ids,
        added_roots,
        all_new_active,
    }
}

fn active_entry_map(entries: &[SuppliedEntry]) -> BTreeMap<&str, &SuppliedEntry> {
    entries
        .iter()
        .filter(|entry| matches!(entry.state, ValidationState::Active))
        .map(|entry| (entry.id.as_str(), entry))
        .collect()
}

fn entry_semantically_equal(a: &SuppliedEntry, b: &SuppliedEntry) -> bool {
    a.stem == b.stem
        && a.gloss == b.gloss
        && a.signatures == b.signatures
        && a.authority == b.authority
}

fn overrides_changed(old_entries: &[SuppliedEntry], new_entries: &[SuppliedEntry]) -> bool {
    let old_ov: BTreeMap<&str, &SuppliedEntry> = old_entries
        .iter()
        .filter(|e| matches!(e.authority, EntryAuthority::SuppliedOverride { .. }))
        .map(|e| (e.id.as_str(), e))
        .collect();
    let new_ov: BTreeMap<&str, &SuppliedEntry> = new_entries
        .iter()
        .filter(|e| matches!(e.authority, EntryAuthority::SuppliedOverride { .. }))
        .map(|e| (e.id.as_str(), e))
        .collect();
    if old_ov.len() != new_ov.len() {
        return true;
    }
    for (id, old_entry) in old_ov {
        let Some(new_entry) = new_ov.get(id) else {
            return true;
        };
        if old_entry.state != new_entry.state || !entry_semantically_equal(old_entry, new_entry) {
            return true;
        }
    }
    false
}

fn grammar_blocks_incremental(grammar: &Grammar) -> bool {
    !grammar.families.is_empty()
        || grammar
            .morphemes
            .iter()
            .any(|m| !m.co_occurrence.is_empty())
        || grammar
            .entries
            .iter()
            .flat_map(|e| &e.allomorphs)
            .any(|a| !a.co_occurrence.is_empty())
        || grammar
            .mrules
            .iter()
            .filter_map(|r| r.affix_allomorphs())
            .flatten()
            .any(|a| !a.co_occurrence.is_empty())
}

/// True if any analysis in `verdict` references an entry in `removed_ids`, including compound non-heads in `morpheme_roots`.
fn references_removed_id(verdict: &WordVerdict, removed_ids: &HashSet<&str>) -> bool {
    if removed_ids.is_empty() {
        return false;
    }
    verdict.structured.iter().any(|analysis| {
        let prov_hit = match &analysis.provenance {
            AnalysisProvenance::Supplied { entry_id }
            | AnalysisProvenance::SuppliedOverride { entry_id, .. } => {
                removed_ids.contains(entry_id.as_str())
            }
            AnalysisProvenance::Grammar | AnalysisProvenance::Guessed => false,
        };
        if prov_hit {
            return true;
        }
        if analysis
            .supplied_root
            .as_ref()
            .is_some_and(|root| removed_ids.contains(root.entry_id.as_str()))
        {
            return true;
        }
        analysis
            .morpheme_roots
            .iter()
            .flatten()
            .any(|root| removed_ids.contains(root.entry_id.as_str()))
    })
}

#[cfg(test)]
#[path = "verdict_invalidation_tests.rs"]
mod tests;
