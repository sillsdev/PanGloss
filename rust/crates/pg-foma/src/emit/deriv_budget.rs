//! Derivation- and compound-chain depth budgets and their environment overrides.

/// Floor for a derivation layer chain's depth (the actual depth is the rule count routed to that
/// side, but never less than trie's `deriv_depth = 2` — staying >= trie's language is the
/// baseline recall guarantee; see the module doc's derivation-layer section for why rule count,
/// not 2, is the engine-faithful bound).
pub const DERIV_DEPTH_MIN: usize = 2;

/// Largest derivation chain (levels) the emitter will unroll; deeper refuses with a typed reason.
pub(super) const DEFAULT_DERIV_CHAIN_DEPTH_BUDGET: usize = 200;

/// `HC_DERIV_CHAIN_DEPTH_BUDGET` overrides `DEFAULT_DERIV_CHAIN_DEPTH_BUDGET`.
pub(super) fn deriv_chain_depth_budget() -> Result<usize, String> {
    parse_deriv_chain_budget(std::env::var("HC_DERIV_CHAIN_DEPTH_BUDGET").ok().as_deref())
}

/// The budget for an env value (`None` = unset); a malformed value is an error, never a silent default.
pub fn parse_deriv_chain_budget(raw: Option<&str>) -> Result<usize, String> {
    let Some(v) = raw else {
        return Ok(DEFAULT_DERIV_CHAIN_DEPTH_BUDGET);
    };
    v.trim()
        .parse()
        .map_err(|_| format!("HC_DERIV_CHAIN_DEPTH_BUDGET={v:?} is not a non-negative integer"))
}

/// Shared configuration resolver for the legacy compound emitter entry point.
pub(super) fn compound_chain_depth_budget() -> usize {
    let mut bounds = crate::construction::ConstructionBounds::default();
    bounds.resolve_depths_from_env();
    bounds.compound_depth.expect("resolved compound depth")
}
