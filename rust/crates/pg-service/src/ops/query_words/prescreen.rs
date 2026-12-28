//! Script-inventory prescreening for `queryWords`: drops letterless tokens and words wholly
//! outside the slot's script inventory while keeping mixed-script and look-alike words.

use crate::script::Inventory;

/// Returns `true` when `word` should be reported as `ignored` (`reason: "script.outside"`).
///
/// - A word with no alphabetic letters (digits, punctuation, underscores) is always outside.
/// - When the grammar's script inventory is empty (unknown scripts), every lettered word is kept.
/// - Otherwise, delegates to [`Inventory::analyse`]'s `wholly_other_script()`: mixed-script words
///   and pure look-alike words have `wholly_other_script() == false` and are kept so they are
///   never silently hidden.
pub(crate) fn is_outside_script(inventory: &Inventory, word: &str) -> bool {
    if !word.chars().any(char::is_alphabetic) {
        return true;
    }
    if inventory.is_empty() {
        return false;
    }
    inventory.analyse(word).wholly_other_script()
}
