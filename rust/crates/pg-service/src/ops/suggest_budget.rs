//! Deterministic integer-only stage work budget for `suggest`.

/// Number of ordered search stages accounted by `SuggestWorkBudget`.
pub(crate) const STAGE_COUNT: usize = 6;

/// Ordered search stages for `suggest`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SuggestStage {
    Tier0 = 0,
    WordSplit = 1,
    Edit1 = 2,
    StructuredD2 = 3,
    Edit2 = 4,
    RootNgram = 5,
}

impl SuggestStage {
    /// All stages in execution order.
    pub(crate) const ALL: [SuggestStage; STAGE_COUNT] = [
        SuggestStage::Tier0,
        SuggestStage::WordSplit,
        SuggestStage::Edit1,
        SuggestStage::StructuredD2,
        SuggestStage::Edit2,
        SuggestStage::RootNgram,
    ];

    /// Reserve-allocation priority order when the total limit is smaller than the sum of raw reserves.
    const RESERVE_PRIORITY: [SuggestStage; STAGE_COUNT] = [
        SuggestStage::WordSplit,
        SuggestStage::Edit1,
        SuggestStage::StructuredD2,
        SuggestStage::RootNgram,
        SuggestStage::Tier0,
        SuggestStage::Edit2,
    ];

    /// Index into fixed-size per-stage arrays.
    const fn index(self) -> usize {
        self as usize
    }
}

/// Bitmask naming which search stages are active for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageMask([bool; STAGE_COUNT]);

impl StageMask {
    /// Computes active stages from request bounds and root n-gram availability.
    pub(crate) const fn for_request(
        max_edits: u64,
        requested_max_edits: u64,
        has_root_ngram: bool,
    ) -> Self {
        Self([
            true,
            max_edits >= 1,
            max_edits >= 1,
            requested_max_edits >= 2,
            max_edits >= 2,
            requested_max_edits >= 2 && has_root_ngram,
        ])
    }

    /// Returns whether `stage` is active.
    pub(crate) const fn contains(self, stage: SuggestStage) -> bool {
        self.0[stage.index()]
    }

    /// Returns whether any active stage runs strictly after `stage`.
    fn has_later_active(self, stage: SuggestStage) -> bool {
        let mut i = stage.index() + 1;
        while i < STAGE_COUNT {
            if self.0[i] {
                return true;
            }
            i += 1;
        }
        false
    }
}

/// Integer unit costs, optional Tier-0 cap, and per-stage minimum reserves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BudgetConfig {
    /// Maximum total units across all stages; `None` is unbounded.
    pub(crate) total_limit: Option<u64>,
    /// Units charged per grammar parse verification.
    pub(crate) parse_unit_cost: u64,
    /// Units charged per screen probe.
    pub(crate) screen_unit_cost: u64,
    /// Optional cap on Tier-0 unit spend while a later stage is active.
    pub(crate) tier0_cap: Option<u64>,
    /// Raw minimum unit reserves per stage before clamping to `total_limit`.
    pub(crate) reserves: [u64; STAGE_COUNT],
}

impl BudgetConfig {
    /// Parse-only accounting matching exact `maxCandidates` semantics (screens cost 0, parses cost 1, zero reserves).
    pub(crate) const fn parse_only(total_limit: Option<u64>) -> Self {
        Self {
            total_limit,
            parse_unit_cost: 1,
            screen_unit_cost: 0,
            tier0_cap: None,
            reserves: [0; STAGE_COUNT],
        }
    }

    /// Weighted accounting with caller-specified parse and screen unit costs; callers tune ratios from benchmarks.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn with_screen_weight(
        total_limit: Option<u64>,
        parse_unit_cost: u64,
        screen_unit_cost: u64,
    ) -> Self {
        Self {
            total_limit,
            parse_unit_cost,
            screen_unit_cost,
            tier0_cap: None,
            reserves: [0; STAGE_COUNT],
        }
    }

    /// Default anytime placeholder configuration; ratio and reserve constants are untuned until measured.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn default_anytime(total_limit: Option<u64>) -> Self {
        // Untuned placeholder ratios: WordSplit covers 2 * MAX_WORD_CHARS; Edit1/StructuredD2/RootNgram reserves are placeholders.
        Self {
            total_limit,
            parse_unit_cost: 1,
            screen_unit_cost: 1,
            tier0_cap: Some(64),
            reserves: [0, 128, 256, 64, 0, 64],
        }
    }
}

/// Outcome of attempting to charge units against a stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChargeOutcome {
    /// Units were charged and the stage may proceed.
    Allowed,
    /// This stage hit its cap or reserve boundary, but reserved downstream stages still have room.
    StageExhausted(SuggestStage),
    /// The overall request budget is exhausted.
    BudgetExhausted,
}

/// Immutable accounting snapshot of a `SuggestWorkBudget`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct SuggestBudgetSnapshot {
    pub(crate) total_spent: u64,
    pub(crate) spent_parses: u64,
    pub(crate) spent_screens: u64,
    pub(crate) stage_units: [u64; STAGE_COUNT],
    pub(crate) exhausted_stages: [bool; STAGE_COUNT],
    pub(crate) effective_reserves: [u64; STAGE_COUNT],
}

/// Deterministic integer-only per-stage work budget with forward-flowing unused reserves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SuggestWorkBudget {
    config: BudgetConfig,
    active: StageMask,
    effective_reserves: [u64; STAGE_COUNT],
    spent_units: [u64; STAGE_COUNT],
    spent_parses: u64,
    spent_screens: u64,
    total_spent: u64,
    exhausted_stages: [bool; STAGE_COUNT],
}

fn normalize_reserves(
    total_limit: Option<u64>,
    active: StageMask,
    raw: [u64; STAGE_COUNT],
) -> [u64; STAGE_COUNT] {
    let mut eff = [0u64; STAGE_COUNT];
    let Some(mut remaining) = total_limit else {
        for stage in SuggestStage::ALL {
            if active.contains(stage) {
                eff[stage.index()] = raw[stage.index()];
            }
        }
        return eff;
    };
    for stage in SuggestStage::RESERVE_PRIORITY {
        if !active.contains(stage) {
            continue;
        }
        let granted = raw[stage.index()].min(remaining);
        eff[stage.index()] = granted;
        remaining = remaining.saturating_sub(granted);
    }
    eff
}

impl SuggestWorkBudget {
    /// Creates a budget for `config` and `active`, normalizing reserves deterministically within `total_limit`.
    pub(crate) fn new(config: BudgetConfig, active: StageMask) -> Self {
        let effective_reserves = normalize_reserves(config.total_limit, active, config.reserves);
        Self {
            config,
            active,
            effective_reserves,
            spent_units: [0; STAGE_COUNT],
            spent_parses: 0,
            spent_screens: 0,
            total_spent: 0,
            exhausted_stages: [false; STAGE_COUNT],
        }
    }

    /// Creates an unbounded budget with all stages active.
    pub(crate) fn unbounded() -> Self {
        Self::new(
            BudgetConfig::parse_only(None),
            StageMask::for_request(2, 2, true),
        )
    }

    /// Creates a parse-only budget matching exact `maxCandidates` semantics.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn parse_only(max_candidates: Option<u64>) -> Self {
        Self::new(
            BudgetConfig::parse_only(max_candidates),
            StageMask::for_request(2, 2, true),
        )
    }

    /// Total units remaining across the whole request (`u64::MAX` when unbounded).
    pub(crate) fn remaining_total(&self) -> u64 {
        match self.config.total_limit {
            Some(limit) => limit.saturating_sub(self.total_spent),
            None => u64::MAX,
        }
    }

    /// Sum of unused reserves held by active stages strictly after `stage`.
    fn future_reserve(&self, stage: SuggestStage) -> u64 {
        let mut reserve = 0u64;
        for later in &SuggestStage::ALL[stage.index() + 1..] {
            if self.active.contains(*later) {
                let held = self.effective_reserves[later.index()]
                    .saturating_sub(self.spent_units[later.index()]);
                reserve = reserve.saturating_add(held);
            }
        }
        reserve
    }

    /// Units currently available to `stage`, preserving reserves of later active stages and any Tier-0 cap.
    pub(crate) fn remaining_for(&self, stage: SuggestStage) -> u64 {
        let mut pool = match self.config.total_limit {
            Some(limit) => limit
                .saturating_sub(self.total_spent)
                .saturating_sub(self.future_reserve(stage)),
            None => u64::MAX,
        };
        if stage == SuggestStage::Tier0 && self.active.has_later_active(stage) {
            if let Some(cap) = self.config.tier0_cap {
                pool = pool.min(cap.saturating_sub(self.spent_units[stage.index()]));
            }
        }
        pool
    }

    /// Charges `count` grammar parses to `stage`.
    pub(crate) fn try_charge_parse(&mut self, stage: SuggestStage, count: u64) -> ChargeOutcome {
        let units = count.saturating_mul(self.config.parse_unit_cost);
        let outcome = self.try_charge_units(stage, units);
        if outcome == ChargeOutcome::Allowed {
            self.spent_parses = self.spent_parses.saturating_add(count);
        }
        outcome
    }

    /// Charges `count` screen probes to `stage`.
    pub(crate) fn try_charge_screen(&mut self, stage: SuggestStage, count: u64) -> ChargeOutcome {
        let units = count.saturating_mul(self.config.screen_unit_cost);
        let outcome = self.try_charge_units(stage, units);
        if outcome == ChargeOutcome::Allowed {
            self.spent_screens = self.spent_screens.saturating_add(count);
        }
        outcome
    }

    /// Charges `units` directly to `stage` without floating-point or wall-clock reads.
    fn try_charge_units(&mut self, stage: SuggestStage, units: u64) -> ChargeOutcome {
        if units == 0 {
            return ChargeOutcome::Allowed;
        }
        if units <= self.remaining_for(stage) {
            self.spent_units[stage.index()] = self.spent_units[stage.index()].saturating_add(units);
            self.total_spent = self.total_spent.saturating_add(units);
            return ChargeOutcome::Allowed;
        }
        self.exhausted_stages[stage.index()] = true;
        let future = self.future_reserve(stage);
        let overall_done = self.config.total_limit.is_some_and(|limit| {
            self.total_spent >= limit || (self.remaining_total() < units && future == 0)
        });
        if overall_done {
            ChargeOutcome::BudgetExhausted
        } else {
            ChargeOutcome::StageExhausted(stage)
        }
    }

    /// Deactivates `stage` and clears its effective reserve so unused capacity releases immediately.
    pub(crate) fn deactivate(&mut self, stage: SuggestStage) {
        self.active.0[stage.index()] = false;
        self.effective_reserves[stage.index()] = 0;
    }

    /// Captures the current accounting totals and per-stage state.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn snapshot(&self) -> SuggestBudgetSnapshot {
        SuggestBudgetSnapshot {
            total_spent: self.total_spent,
            spent_parses: self.spent_parses,
            spent_screens: self.spent_screens,
            stage_units: self.spent_units,
            exhausted_stages: self.exhausted_stages,
            effective_reserves: self.effective_reserves,
        }
    }

    /// Returns whether any stage hit its limit.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn any_exhausted(&self) -> bool {
        self.exhausted_stages.iter().any(|&flag| flag)
    }

    /// Returns whether `stage` hit its limit.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn stage_exhausted(&self, stage: SuggestStage) -> bool {
        self.exhausted_stages[stage.index()]
    }
}

#[cfg(test)]
#[path = "suggest_budget_tests.rs"]
mod tests;
