//! Sound surface witness for supplied compounding non-heads (`Im_{H∘Phon∘Repr}(Σ* · S_nh · Σ*)`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use pg_cascade::screen::{
    Ball, BallOutcome, Screen, ScreenCaps, Screened, StringsStop, SurfaceBallStop, SurfaceBuildCaps,
};
use pg_cascade::{
    BuildMeter, CascadeLayers, Input, Interrupt, NfaBuilder, Output, ReduceCaps, ScreenLayers,
    SUPPLIED_TOP_MAX_BYTES,
};
use pg_grammar::chardef::CharDefKind;
use pg_grammar::model::Grammar;
use pg_parse::SuppliedRoot;

/// Maximum serialized bytes allowed for a witness `Screen`'s `SurfaceNfa`.
const WITNESS_SURFACE_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum distinct source strata built as separate witness screens before failing closed.
const MAX_WITNESS_STRATA: usize = 4;

/// Failure mode when building a [`NonHeadWitness`].
pub(crate) enum WitnessBuildError {
    Fallback,
    Interrupted,
}

/// Failure mode when intersecting an edit ball with a [`NonHeadWitness`].
pub(crate) enum WitnessBallError {
    Stopped,
    Capped,
}

/// Over-approximating surface acceptor covering every derivation using a supplied non-head root.
pub(crate) struct NonHeadWitness {
    screens: Vec<Mutex<Screen>>,
}

impl std::fmt::Debug for NonHeadWitness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NonHeadWitness")
            .field("strata", &self.screens.len())
            .finish_non_exhaustive()
    }
}

fn layer_stratum(name: &str) -> Option<usize> {
    if let Some(rest) = name.strip_prefix("H ") {
        rest.split(['.', ' ']).next()?.parse::<usize>().ok()
    } else if let Some(rest) = name.strip_prefix("Phon ") {
        rest.rsplit_once(" (stratum ")?
            .1
            .strip_suffix(')')?
            .parse::<usize>()
            .ok()
    } else {
        None
    }
}

impl NonHeadWitness {
    /// Builds one `Im_{H∘Phon∘Repr}(Σ* · nh_roots · Σ*)` screen per distinct root stratum.
    pub(crate) fn build(
        g: &Grammar,
        universe: u32,
        nh_roots: &[&SuppliedRoot],
        analyzer: &CascadeLayers,
        interrupt: &Interrupt,
    ) -> Result<Arc<Self>, WitnessBuildError> {
        if interrupt.why().is_some() {
            return Err(WitnessBuildError::Interrupted);
        }
        if g.char_tables.len() != 1 || nh_roots.is_empty() || analyzer.layers.len() < 2 {
            return Err(WitnessBuildError::Fallback);
        }
        let table = &g.char_tables[0];
        let boundaries: BTreeSet<u32> = table
            .iter()
            .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
            .map(|(id, _)| id.0)
            .collect();
        // Keep every post-`Lex` layer that can alter or spell interior tokens, tagged with its stratum.
        let mut stack: Vec<(Option<usize>, pg_cascade::NfaLayer)> =
            Vec::with_capacity(analyzer.layers.len());
        let mut saw_repr = false;
        for (idx, (layer, name)) in analyzer
            .layers
            .iter()
            .zip(analyzer.names.iter())
            .enumerate()
            .skip(1)
        {
            if name.starts_with("Zone ") {
                continue;
            }
            let stratum = if name == "Repr" {
                if idx + 1 != analyzer.layers.len() {
                    return Err(WitnessBuildError::Fallback);
                }
                saw_repr = true;
                None
            } else {
                Some(layer_stratum(name).ok_or(WitnessBuildError::Fallback)?)
            };
            if layer.universe() != universe {
                return Err(WitnessBuildError::Fallback);
            }
            stack.push((stratum, layer.clone()));
        }
        if !saw_repr {
            return Err(WitnessBuildError::Fallback);
        }

        let mut by_stratum: BTreeMap<usize, Vec<&SuppliedRoot>> = BTreeMap::new();
        for &root in nh_roots {
            by_stratum
                .entry(root.stratum.0 as usize)
                .or_default()
                .push(root);
        }
        if by_stratum.len() > MAX_WITNESS_STRATA {
            return Err(WitnessBuildError::Fallback);
        }

        let step_limit = BuildMeter::default_limits().limits().1;
        let mut screens = Vec::with_capacity(by_stratum.len());
        for (root_stratum, roots) in by_stratum {
            if interrupt.why().is_some() {
                return Err(WitnessBuildError::Interrupted);
            }
            let mut meter = BuildMeter::new(SUPPLIED_TOP_MAX_BYTES, step_limit);
            let mut b = NfaBuilder::new("NonHeadWitnessTop", universe, &mut meter);
            let start = b
                .add_state(false)
                .map_err(|_| WitnessBuildError::Fallback)?;
            let end = b.add_state(true).map_err(|_| WitnessBuildError::Fallback)?;
            b.set_start(start);
            for tok in 0..universe {
                b.add_arc(start, Input::Eps, Output::Tok(tok), start, &[], 0, 0)
                    .map_err(|_| WitnessBuildError::Fallback)?;
                b.add_arc(end, Input::Eps, Output::Tok(tok), end, &[], 0, 0)
                    .map_err(|_| WitnessBuildError::Fallback)?;
            }
            let mut children: HashMap<(u32, u32), u32> = HashMap::new();
            for root in roots {
                let shape = pg_grammar::segment::segment(table, &root.lexical_spelling)
                    .map_err(|_| WitnessBuildError::Fallback)?;
                let mut at = start;
                for (_, _, cd, _) in shape.interior() {
                    if cd >= universe {
                        return Err(WitnessBuildError::Fallback);
                    }
                    let next = match children.get(&(at, cd)) {
                        Some(&n) => n,
                        None => {
                            let n = b
                                .add_state(false)
                                .map_err(|_| WitnessBuildError::Fallback)?;
                            b.add_arc(at, Input::Eps, Output::Tok(cd), n, &[], 0, 0)
                                .map_err(|_| WitnessBuildError::Fallback)?;
                            if boundaries.contains(&cd) {
                                b.add_arc(at, Input::Eps, Output::Eps, n, &[], 0, 0)
                                    .map_err(|_| WitnessBuildError::Fallback)?;
                            }
                            children.insert((at, cd), n);
                            n
                        }
                    };
                    at = next;
                }
                b.add_arc(at, Input::Eps, Output::Eps, end, &[], 0, 0)
                    .map_err(|_| WitnessBuildError::Fallback)?;
            }
            let top = b.finish();
            let mut layers = Vec::with_capacity(1 + stack.len());
            layers.push(top);
            for (layer_stratum, layer) in &stack {
                // Roots entering at `root_stratum` skip earlier strata's `H`/`Phon` layers.
                if layer_stratum.is_none_or(|si| si >= root_stratum) {
                    layers.push(layer.clone());
                }
            }
            let reduced = ScreenLayers::build(&layers, ReduceCaps::default());
            let mut screen = Screen::new(&reduced.refs(), ScreenCaps::default());
            if screen.refusal().is_some() {
                return Err(WitnessBuildError::Fallback);
            }
            if interrupt.why().is_some() {
                return Err(WitnessBuildError::Interrupted);
            }
            let _ = screen.add_coreach(&mut BuildMeter::default_limits());
            if interrupt.why().is_some() {
                return Err(WitnessBuildError::Interrupted);
            }
            let surface_caps = SurfaceBuildCaps {
                max_bytes: WITNESS_SURFACE_MAX_BYTES,
                ..SurfaceBuildCaps::default()
            };
            let _ = screen.add_surface_nfa(surface_caps, interrupt);
            if interrupt.why().is_some() {
                return Err(WitnessBuildError::Interrupted);
            }
            screens.push(Mutex::new(screen));
        }
        Ok(Arc::new(Self { screens }))
    }

    /// True if `tokens` may be produced with a supplied non-head; fails closed on undecided.
    pub(crate) fn may_match(&self, tokens: &[u32], mem_bytes: Option<u64>) -> bool {
        for mutex in &self.screens {
            let mut screen = mutex.lock().unwrap_or_else(PoisonError::into_inner);
            screen.begin_run(mem_bytes);
            if !matches!(screen.screen(tokens), Screened::No) {
                return true;
            }
        }
        false
    }

    /// True if `tokens` may match, enforcing `mem_bytes`, `max_steps`, and `stop` (`None` when stopped).
    pub(crate) fn may_match_with_stop(
        &self,
        tokens: &[u32],
        mem_bytes: Option<u64>,
        max_steps: u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Option<bool> {
        for mutex in &self.screens {
            let mut screen = mutex.lock().unwrap_or_else(PoisonError::into_inner);
            screen.begin_run(mem_bytes);
            let screened = screen.screen_with_stop(tokens, max_steps, stop)?;
            if !matches!(screened, Screened::No) {
                return Some(true);
            }
        }
        Some(false)
    }

    /// Forks uncontended per-thread handles sharing the immutable witness tables.
    pub(crate) fn fork(&self) -> Vec<Screen> {
        self.screens
            .iter()
            .map(|m| m.lock().unwrap_or_else(PoisonError::into_inner).fork())
            .collect()
    }

    /// Enumerates every token string in `ball` that this witness may accept.
    pub(crate) fn ball_strings(
        &self,
        ball: &Ball,
        max_survivors: usize,
        max_tokens: usize,
        mem_bytes: Option<u64>,
        stop_now: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<Vec<u32>>, WitnessBallError> {
        let mut all = Vec::new();
        for mutex in &self.screens {
            let mut screen = mutex.lock().unwrap_or_else(PoisonError::into_inner);
            screen.begin_run(mem_bytes);
            let strings = if let Some((res, _phase)) = screen
                .surface_survivors_stoppable_with_phase(ball, max_survivors, max_tokens, stop_now)
            {
                res.map_err(|e| match e {
                    SurfaceBallStop::Stopped => WitnessBallError::Stopped,
                    SurfaceBallStop::StepCap
                    | SurfaceBallStop::ByteCap
                    | SurfaceBallStop::Capped => WitnessBallError::Capped,
                })?
            } else {
                let mut stop = |_steps: u64| stop_now();
                let (outcome, _) = screen.screen_ball_with_phase(ball, &mut stop);
                match outcome {
                    BallOutcome::Stopped => return Err(WitnessBallError::Stopped),
                    BallOutcome::Undecided(_) => return Err(WitnessBallError::Capped),
                    BallOutcome::Survivors(s) => s
                        .strings_stoppable(max_survivors, max_tokens, stop_now)
                        .map_err(|e| match e {
                            StringsStop::Stopped => WitnessBallError::Stopped,
                            StringsStop::Capped => WitnessBallError::Capped,
                        })?,
                }
            };
            all.extend(strings);
            if all.len() > max_survivors {
                return Err(WitnessBallError::Capped);
            }
        }
        Ok(all)
    }

    /// True if `tokens` may match using caller-owned forked witness screens, honoring `mem_bytes`.
    pub(crate) fn may_match_on(
        screens: &mut [Screen],
        tokens: &[u32],
        mem_bytes: Option<u64>,
    ) -> bool {
        screens.iter_mut().any(|screen| {
            screen.begin_run(mem_bytes);
            !matches!(screen.screen(tokens), Screened::No)
        })
    }
}
