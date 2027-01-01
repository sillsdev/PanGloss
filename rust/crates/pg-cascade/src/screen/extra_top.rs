//! Overlay top layers (`ExtraTop`, `TopMode`) for supplied roots (#1582) and `#1698`.

use std::sync::Arc;

use super::table::Table;
use super::{Screen, ScreenReason};
use crate::layer::Layer;

/// Maximum accounted bytes for an [`ExtraTop`] overlay layer (#1582, #1698).
pub const SUPPLIED_TOP_MAX_BYTES: u64 = 1 << 20;

/// A small read-only overlay top layer (`S`) sharing the lower layers `Z` of a [`Screen`].
#[derive(Clone)]
pub struct ExtraTop {
    pub(super) table: Arc<Table>,
    universe: usize,
    bytes: u64,
}

impl ExtraTop {
    /// `Σ*` over `universe` tokens as an untagged top, or `None` when it does not fit [`SUPPLIED_TOP_MAX_BYTES`].
    pub fn sigma_star(universe: usize) -> Option<Self> {
        use crate::{BuildMeter, Input, NfaBuilder, Output, ReduceCaps};
        let universe = u32::try_from(universe).ok()?;
        let step_limit = BuildMeter::default_limits().limits().1;
        let mut meter = BuildMeter::new(SUPPLIED_TOP_MAX_BYTES, step_limit);
        let mut b = NfaBuilder::new("SigmaStar", universe, &mut meter);
        let at = b.add_state(true).ok()?;
        b.set_start(at);
        for token in 0..universe {
            b.add_arc(at, Input::Eps, Output::Tok(token), at, &[], 0, 0)
                .ok()?;
        }
        let finished = b.finish();
        let reduced = finished.reduced(ReduceCaps::default());
        Self::read(&reduced, SUPPLIED_TOP_MAX_BYTES).ok()
    }

    /// Reads `layer` into a reduced table bounded by `max_bytes` (e.g. [`SUPPLIED_TOP_MAX_BYTES`]).
    pub fn read(layer: &dyn Layer, max_bytes: u64) -> Result<Self, ScreenReason> {
        if !layer.is_eager() {
            return Err(ScreenReason::LazyLayer);
        }
        if layer.has_edits() {
            return Err(ScreenReason::EditLayer);
        }
        let table = Table::read(layer, max_bytes)?;
        let bytes = table.bytes();
        if bytes > max_bytes {
            return Err(ScreenReason::ByteCap);
        }
        Ok(ExtraTop {
            table: Arc::new(table),
            universe: layer.universe() as usize,
            bytes,
        })
    }

    /// Accounted bytes of this overlay table.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Alphabet size of this overlay table.
    pub fn universe(&self) -> usize {
        self.universe
    }

    /// Number of states in this overlay table.
    pub fn state_count(&self) -> usize {
        self.table.finals.len()
    }
}

/// Which top layer(s) the screen tests against the lower layers `Z`.
#[derive(Clone, Default)]
pub(super) enum TopMode {
    #[default]
    Base,
    /// `(Lex ∪ S) ∘ Z` (#1582).
    Union(ExtraTop),
    /// `S ∘ Z` (#1698).
    Replace(ExtraTop),
}

impl TopMode {
    pub(super) fn is_base(&self) -> bool {
        matches!(self, TopMode::Base)
    }

    pub(super) fn extra_bytes(&self) -> u64 {
        match self {
            TopMode::Base => 0,
            TopMode::Union(s) | TopMode::Replace(s) => s.bytes(),
        }
    }
}

impl Screen {
    /// A screen sharing the lower layers `Z` with `Lex ∪ extra` at the top (#1582).
    pub fn with_extra_top(&self, extra: ExtraTop) -> Screen {
        let mut s = self.fork();
        if s.refusal.is_none() && s.guess_top.is_some() {
            s.refusal = Some(ScreenReason::SuppliedRoots);
        } else if s.refusal.is_none() && extra.universe != s.universe {
            s.refusal = Some(ScreenReason::AlphabetMismatch);
        } else {
            s.top_mode = TopMode::Union(extra);
        }
        s
    }

    /// Shares lower layers `Z` with `top` replacing `Lex` (#1698); disables `CoReach`.
    pub fn with_replaced_top(&self, top: ExtraTop) -> Screen {
        let mut s = self.fork();
        s.coreach = Arc::new(None);
        if s.refusal.is_none() && s.guess_top.is_some() {
            s.refusal = Some(ScreenReason::SuppliedRoots);
        } else if s.refusal.is_none() && top.universe != s.universe {
            s.refusal = Some(ScreenReason::AlphabetMismatch);
        } else {
            s.top_mode = TopMode::Replace(top);
        }
        s
    }

    /// Attaches `extra` as `(Lex ∪ extra) ∘ Z` in place, reusing this screen's scratch buffers.
    pub fn set_union_top(&mut self, extra: ExtraTop) -> Result<(), ScreenReason> {
        if self.guess_top.is_some() {
            return Err(ScreenReason::SuppliedRoots);
        }
        if extra.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        self.top_mode = TopMode::Union(extra);
        Ok(())
    }

    /// Attaches `top` as `top ∘ Z` in place, reusing scratch buffers; `self.coreach` is ignored.
    pub fn set_replaced_top(&mut self, top: ExtraTop) -> Result<(), ScreenReason> {
        if self.guess_top.is_some() {
            return Err(ScreenReason::SuppliedRoots);
        }
        if top.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        self.top_mode = TopMode::Replace(top);
        Ok(())
    }

    /// Keeps `guess` as `(Lex ∪ guess) ∘ Z` for good: a reset returns to it, and a supplied or replaced top is refused.
    pub fn set_guess_top(&mut self, guess: ExtraTop) -> Result<(), ScreenReason> {
        if guess.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        self.top_mode = TopMode::Union(guess.clone());
        self.guess_top = Some(guess);
        Ok(())
    }

    /// A screen sharing the lower layers `Z` without any attached `guess_top`, for non-guessing callers.
    pub fn fork_without_guess_top(&self) -> Screen {
        let mut s = self.fork();
        s.guess_top = None;
        s.top_mode = TopMode::Base;
        s
    }

    /// Restores the screen's resting top: `Lex`, or `Lex ∪ guess` when a guess top is set (preserving `self.coreach` for `Lex`).
    pub fn reset_top(&mut self) {
        self.top_mode = self.guess_top.clone().map_or(TopMode::Base, TopMode::Union);
    }

    /// Alphabet size of this screen.
    pub fn universe(&self) -> usize {
        self.universe
    }

    /// Accounted bytes of base layer tables plus any attached [`ExtraTop`].
    pub(super) fn held_bytes(&self) -> u64 {
        self.stats
            .table_bytes
            .saturating_add(self.top_mode.extra_bytes())
    }
}
