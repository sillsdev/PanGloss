//! Which official entries an active supplied override hides.

use crate::{EntryAuthority, ValidationState};

/// The authored ids of the official entries that an active override of `entries` replaces.
pub fn active_override_ids(entries: &[crate::SuppliedEntry]) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| matches!(entry.state, ValidationState::Active))
        .filter_map(|entry| match &entry.authority {
            EntryAuthority::SuppliedOverride {
                official_entry_id, ..
            } => Some(official_entry_id.clone()),
            EntryAuthority::Supplied => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
