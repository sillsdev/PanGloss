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

/// Compiled Tier-1 surface acceptor for `extra ∘ Z`, bound to the exact lower-layer stack it was built from.
#[derive(Clone)]
pub struct ExtraSurface {
    pub(super) nfa: Arc<super::surface_acceptor::SurfaceNfa>,
    tables: Arc<Vec<Arc<Table>>>,
    ids: Arc<Vec<usize>>,
    extra_table: Arc<Table>,
}

impl ExtraSurface {
    /// Serialized payload size in bytes of the compiled acceptor.
    pub fn serialized_bytes(&self) -> u64 {
        self.nfa.serialized_bytes()
    }

    /// Whether this acceptor was built from `screen`'s lower layers and `extra_table`.
    pub(super) fn matches(&self, screen: &Screen, extra_table: &Arc<Table>) -> bool {
        Arc::ptr_eq(&self.tables, &screen.tables)
            && Arc::ptr_eq(&self.ids, &screen.ids)
            && Arc::ptr_eq(&self.extra_table, extra_table)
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
        s.overlay_surface = None;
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
        s.overlay_surface = None;
        s
    }

    /// Builds a Tier-1 [`ExtraSurface`] for `extra ∘ Z` against this screen's lower layers (`Ok(None)` when ineligible or over `caps`).
    pub fn build_extra_surface_nfa(
        &self,
        extra: &ExtraTop,
        caps: super::SurfaceBuildCaps,
        interrupt: &crate::Interrupt,
    ) -> Result<Option<ExtraSurface>, crate::InterruptReason> {
        if self.refusal.is_some()
            || self.guess_top.is_some()
            || !self.marks.is_empty()
            || self.extra_top.is_some()
            || self.extra_mark.is_some()
            || extra.universe != self.universe
        {
            return Ok(None);
        }
        let Some((&_first, tail)) = self.ids.split_first() else {
            return Ok(None);
        };
        let built = super::surface_acceptor::SurfaceNfa::build_from_top(
            &extra.table,
            &self.tables,
            tail,
            self.universe,
            caps,
            interrupt,
        )?;
        Ok(built.map(|nfa| ExtraSurface {
            nfa: Arc::new(nfa),
            tables: Arc::clone(&self.tables),
            ids: Arc::clone(&self.ids),
            extra_table: Arc::clone(&extra.table),
        }))
    }

    /// Whether `surface` was compiled for this screen's lower layers and `extra`.
    pub fn extra_surface_matches(&self, extra: &ExtraTop, surface: &ExtraSurface) -> bool {
        surface.matches(self, &extra.table)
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
        self.overlay_surface = None;
        Ok(())
    }

    /// Attaches `extra` and its matching Tier-1 [`ExtraSurface`] as `(Lex ∪ extra) ∘ Z` in place.
    pub fn set_union_top_with_surface(
        &mut self,
        extra: ExtraTop,
        surface: ExtraSurface,
    ) -> Result<(), ScreenReason> {
        if self.guess_top.is_some() {
            return Err(ScreenReason::SuppliedRoots);
        }
        if extra.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        if !surface.matches(self, &extra.table) {
            return Err(ScreenReason::SuppliedRoots);
        }
        self.top_mode = TopMode::Union(extra);
        self.overlay_surface = Some(surface);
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
        self.overlay_surface = None;
        Ok(())
    }

    /// Attaches `top` and its matching Tier-1 [`ExtraSurface`] as `top ∘ Z` in place.
    pub fn set_replaced_top_with_surface(
        &mut self,
        top: ExtraTop,
        surface: ExtraSurface,
    ) -> Result<(), ScreenReason> {
        if self.guess_top.is_some() {
            return Err(ScreenReason::SuppliedRoots);
        }
        if top.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        if !surface.matches(self, &top.table) {
            return Err(ScreenReason::SuppliedRoots);
        }
        self.top_mode = TopMode::Replace(top);
        self.overlay_surface = Some(surface);
        Ok(())
    }

    /// Keeps `guess` as `(Lex ∪ guess) ∘ Z` for good: a reset returns to it, and a supplied or replaced top is refused.
    pub fn set_guess_top(&mut self, guess: ExtraTop) -> Result<(), ScreenReason> {
        if guess.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        self.top_mode = TopMode::Union(guess.clone());
        self.overlay_surface = None;
        self.guess_top = Some(guess);
        Ok(())
    }

    /// A screen sharing the lower layers `Z` without any attached `guess_top`, for non-guessing callers.
    pub fn fork_without_guess_top(&self) -> Screen {
        let mut s = self.fork();
        s.guess_top = None;
        s.top_mode = TopMode::Base;
        s.overlay_surface = None;
        s
    }

    /// Restores the screen's resting top: `Lex`, or `Lex ∪ guess` when a guess top is set (preserving `self.coreach` for `Lex`).
    pub fn reset_top(&mut self) {
        self.top_mode = self.guess_top.clone().map_or(TopMode::Base, TopMode::Union);
        self.overlay_surface = None;
    }

    /// Alphabet size of this screen.
    pub fn universe(&self) -> usize {
        self.universe
    }

    /// Accounted bytes of base layer tables plus any attached [`ExtraTop`] and [`ExtraSurface`].
    pub(super) fn held_bytes(&self) -> u64 {
        self.stats
            .table_bytes
            .saturating_add(self.top_mode.extra_bytes())
            .saturating_add(
                self.overlay_surface
                    .as_ref()
                    .map_or(0, ExtraSurface::serialized_bytes),
            )
    }
}
