//! The one rule for which unit may replace which in a single-letter edit. The string candidates of `suggest` and the ball screen both call it, so they cannot disagree about a candidate (a disagreement makes the screen drop a right answer).

/// Whether a unit `to` may replace a unit `from` as one substitution. `same_unit` is true when they are the same unit. `same_letter` is true when they have the same bare letter (equal once combining marks are removed). A unit that carries its own mark (`to_carries_mark`: one the grammar's forms attest) may replace a letter of its own bare letter, so adding a pulli is one edit; any other unit must change the bare letter, because the diacritic tier already restores a listed mark.
pub fn may_replace(same_unit: bool, to_carries_mark: bool, same_letter: bool) -> bool {
    !same_unit && (to_carries_mark || !same_letter)
}
