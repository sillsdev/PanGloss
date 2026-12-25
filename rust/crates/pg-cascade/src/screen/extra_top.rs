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
        if s.refusal.is_none() && extra.universe != s.universe {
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
        if s.refusal.is_none() && top.universe != s.universe {
            s.refusal = Some(ScreenReason::AlphabetMismatch);
        } else {
            s.top_mode = TopMode::Replace(top);
        }
        s
    }

    /// Attaches `extra` as `(Lex ∪ extra) ∘ Z` in place, reusing this screen's scratch buffers.
    pub fn set_union_top(&mut self, extra: ExtraTop) -> Result<(), ScreenReason> {
        if extra.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        self.top_mode = TopMode::Union(extra);
        Ok(())
    }

    /// Attaches `top` as `top ∘ Z` in place, reusing scratch buffers; `self.coreach` is ignored.
    pub fn set_replaced_top(&mut self, top: ExtraTop) -> Result<(), ScreenReason> {
        if top.universe != self.universe {
            return Err(ScreenReason::AlphabetMismatch);
        }
        self.top_mode = TopMode::Replace(top);
        Ok(())
    }

    /// Restores `TopMode::Base` (preserving `self.coreach` for `Lex`).
    pub fn reset_top(&mut self) {
        self.top_mode = TopMode::Base;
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
