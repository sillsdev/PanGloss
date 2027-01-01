//! The guessed-root overlay: every string over the alphabet as a head root, kept as the screen's resting union top while roots are guessed.

use pg_cascade::ExtraTop;
use pg_grammar::model::Grammar;

/// Refusal code reported when guessing roots on a pattern-root grammar cannot use an overlay or stage.
pub(super) const PATTERN_ROOT_REFUSAL: &str = "construct.pattern-root-allomorph";

/// Whether any root allomorph is a lexical pattern, the only shape HC guesses from.
pub(super) fn has_pattern_root(g: &Grammar) -> bool {
    g.entries
        .iter()
        .any(|e| e.allomorphs.iter().any(|a| a.is_pattern))
}

/// `Σ*` over the `universe` tokens as a bounded [`ExtraTop`], or `None` when it does not fit.
pub(super) fn guess_top(universe: usize) -> Option<ExtraTop> {
    ExtraTop::sigma_star(universe)
}
