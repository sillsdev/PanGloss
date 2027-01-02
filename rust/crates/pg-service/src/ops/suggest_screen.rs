//! Whether the candidate screen backs a `suggest` or `classify` similarity search, answered at once.

use pg_cascade::screen::CompiledScreenCost;
use serde::Serialize;
use web_time::Duration;

use crate::bounds::Bounds;
use crate::candidates::Alphabet;
use crate::session::Session;

/// Whether the candidate screen backed the search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ScreenState {
    /// The grammar screen backed the search.
    Used,
    /// The session's background build is not done; this answer did not wait for it, and a later one finds it.
    Building,
    /// This build cannot build a screen (the browser build).
    Absent,
    /// The grammar's layers are beyond the screen, or the build overran its limit; never retried.
    Refused,
    /// The screen builds, but screening one candidate costs about as much as parsing it, so the search leaves it off.
    TooCostly,
    /// The lexicon holds supplied roots that the screen's root-only overlay cannot hold.
    RootsSupplied,
    /// The build thread panicked or could not start.
    Failed,
}

/// Distinct reduced table bytes allowed before Tier-2 `screen_state_of` returns `TooCostly`.
const MAX_SCREEN_TABLE_BYTES: u64 = 16 * 1024 * 1024;
/// A Tier-1 `SurfaceNfa` may be this many times `MAX_SCREEN_TABLE_BYTES`; it is screened by one walk, not a layered search.
const SURFACE_NFA_BYTES_FACTOR: u64 = 3;
/// Maximum compiled layers before Tier-2 `screen_state_of` returns `TooCostly`.
const MAX_SCREEN_LAYERS: usize = 128;
/// Estimated Tier-2 per-state cost ceiling (in table states) replaced by Tier-1 when `surface_nfa_bytes` fits.
const MAX_TIER2_SCREEN_STATES: usize = 65_536;
/// Per-candidate screen step cap during `suggest` / `classify` so slow screens fall through to parsing instead of stalling.
pub(super) const SUGGEST_SCREEN_MAX_STEPS: u64 = 250_000;

/// Deterministic compiled-screen cost check: Tier-1 `SurfaceNfa` stays eligible only when active and within bounds.
fn cost_exceeds_bounds(
    cost: CompiledScreenCost,
    max_table_bytes: u64,
    extra_surface_bytes: Option<u64>,
) -> bool {
    if let Some(extra_bytes) = extra_surface_bytes {
        if let Some(surface_bytes) = cost.surface_nfa_bytes {
            return surface_bytes.saturating_add(extra_bytes)
                > max_table_bytes.saturating_mul(SURFACE_NFA_BYTES_FACTOR);
        }
    }
    cost.table_bytes > max_table_bytes
        || cost.max_table_states > MAX_TIER2_SCREEN_STATES
        || cost.layers > MAX_SCREEN_LAYERS
}

/// Returns `true` when the built reduced screen exceeds the deterministic search cost gate, so `suggest`/`classify` leave it off.
pub(super) fn costs_more_than_it_saves(
    screen: &crate::screen::ScreenSession,
    extra_surface_bytes: Option<u64>,
) -> bool {
    #[cfg(test)]
    let max_table_bytes = screen
        .search_table_bytes_limit_for_test()
        .unwrap_or(MAX_SCREEN_TABLE_BYTES);
    #[cfg(not(test))]
    let max_table_bytes = MAX_SCREEN_TABLE_BYTES;
    screen
        .compiled_cost()
        .is_some_and(|cost| cost_exceeds_bounds(cost, max_table_bytes, extra_surface_bytes))
}

/// Resolves the supplied-root overlay for `slot_idx` against `screen`, building lazily with `interrupt`.
fn supplied_overlay_for(
    session: &Session,
    slot_idx: usize,
    screen: &crate::screen::ScreenSession,
    interrupt: &pg_cascade::Interrupt,
) -> Result<crate::screen::SuppliedOverlay, crate::screen::CompileSuppliedErr> {
    let snapshot = session.lexicon_snapshot_of(slot_idx);
    if snapshot.is_none() {
        return Ok(crate::screen::SuppliedOverlay::None);
    }
    match screen.universe() {
        Some(universe) => session.overlay.supplied_overlay_of(
            slot_idx,
            screen.grammar(),
            universe,
            snapshot.as_deref(),
            || {
                #[cfg(not(target_arch = "wasm32"))]
                return screen
                    .ensure_analyzer(interrupt)
                    .map(std::sync::Arc::as_ref)
                    .map_err(|e| match e {
                        crate::screen::EnsureAnalyzerError::Interrupted => {
                            crate::screen::CompileSuppliedErr::Transient
                        }
                        crate::screen::EnsureAnalyzerError::Refused(_) => {
                            crate::screen::CompileSuppliedErr::Fallback
                        }
                    });
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = interrupt;
                    Err(crate::screen::CompileSuppliedErr::Fallback)
                }
            },
            interrupt,
        ),
        None => Ok(crate::screen::SuppliedOverlay::Fallback),
    }
}

/// Non-blocking overlay lookup: reads cached state or builds root-only `SuppliedTop`; never builds analyzer or witness.
fn supplied_overlay_non_blocking(
    session: &Session,
    slot_idx: usize,
    screen: &crate::screen::ScreenSession,
) -> Result<crate::screen::SuppliedOverlay, crate::screen::CompileSuppliedErr> {
    let snapshot = session.lexicon_snapshot_of(slot_idx);
    if snapshot.is_none() {
        return Ok(crate::screen::SuppliedOverlay::None);
    }
    match screen.universe() {
        Some(universe) => session.overlay.supplied_overlay_of(
            slot_idx,
            screen.grammar(),
            universe,
            snapshot.as_deref(),
            || Err(crate::screen::CompileSuppliedErr::Transient),
            &pg_cascade::Interrupt::never(),
        ),
        None => Ok(crate::screen::SuppliedOverlay::Fallback),
    }
}

/// True when `screen` needs a Tier-1 `ExtraSurface` build (Tier-2 exceeds bounds while base Tier-1 fits).
fn needs_extra_surface_build(screen: &crate::screen::ScreenSession) -> bool {
    costs_more_than_it_saves(screen, None)
        && screen.has_surface_nfa()
        && !costs_more_than_it_saves(screen, Some(0))
}

fn screen_state_with(
    screen: &crate::screen::ScreenSession,
    supplied: Result<crate::screen::SuppliedOverlay, crate::screen::CompileSuppliedErr>,
) -> ScreenState {
    let Ok(supplied) = supplied else {
        return ScreenState::Building;
    };
    let extra_surface_bytes = match &supplied {
        crate::screen::SuppliedOverlay::None => Some(0),
        crate::screen::SuppliedOverlay::Fallback => None,
        crate::screen::SuppliedOverlay::Ready(top) => match top.cached_extra_surface() {
            Some(Some(es)) if screen.extra_surface_matches(top.extra_top(), &es) => {
                Some(es.serialized_bytes())
            }
            Some(_) => None,
            None => {
                if !costs_more_than_it_saves(screen, None) {
                    return ScreenState::Used;
                }
                if screen.has_surface_nfa() && !costs_more_than_it_saves(screen, Some(0)) {
                    return ScreenState::Building;
                }
                return ScreenState::TooCostly;
            }
        },
    };
    if costs_more_than_it_saves(screen, extra_surface_bytes) {
        return ScreenState::TooCostly;
    }
    match supplied {
        crate::screen::SuppliedOverlay::None | crate::screen::SuppliedOverlay::Ready(_) => {
            ScreenState::Used
        }
        crate::screen::SuppliedOverlay::Fallback => ScreenState::RootsSupplied,
    }
}

/// The screen's state for `slot_idx` at once without triggering analyzer or witness builds.
#[cfg(test)]
pub(super) fn screen_state_of(session: &Session, slot_idx: usize) -> ScreenState {
    if !session.has_screen_source_of(slot_idx) {
        return ScreenState::Absent;
    }
    match session.screen_now_of(slot_idx) {
        Ok(Some(screen)) if screen.refusal().is_some() => ScreenState::Refused,
        Ok(Some(screen)) => {
            let supplied = supplied_overlay_non_blocking(session, slot_idx, screen);
            screen_state_with(screen, supplied)
        }
        Ok(None) | Err(crate::screen::ScreenWaitError::Interrupted(_)) => ScreenState::Building,
        Err(crate::screen::ScreenWaitError::BuildFailed(_)) => ScreenState::Failed,
    }
}

/// Like [`screen_state_of`], building a supplied non-head witness interruptibly when the base screen is already ready.
pub(super) fn screen_state_for_request(
    session: &Session,
    slot_idx: usize,
    interrupt: &pg_cascade::Interrupt,
) -> ScreenState {
    if !session.has_screen_source_of(slot_idx) {
        return ScreenState::Absent;
    }
    match session.screen_now_of(slot_idx) {
        Ok(Some(screen)) if screen.refusal().is_some() => ScreenState::Refused,
        Ok(Some(screen)) => {
            let supplied = supplied_overlay_for(session, slot_idx, screen, interrupt);
            if let Ok(crate::screen::SuppliedOverlay::Ready(top)) = &supplied {
                if top.cached_extra_surface().is_none()
                    && needs_extra_surface_build(screen)
                    && screen.ensure_extra_surface(top, interrupt).is_err()
                {
                    return ScreenState::Building;
                }
            }
            screen_state_with(screen, supplied)
        }
        Ok(None) | Err(crate::screen::ScreenWaitError::Interrupted(_)) => ScreenState::Building,
        Err(crate::screen::ScreenWaitError::BuildFailed(_)) => ScreenState::Failed,
    }
}

/// Runs the ball filter for `edits` around `word` against a ready screen; `None` if the screen cannot be read or supplied roots are beyond `SuppliedTop`.
pub(super) fn ball_filter_for_words(
    session: &Session,
    slot_idx: usize,
    word: &str,
    edits: u8,
    alphabet: &Alphabet,
    bounds: &Bounds,
    budget: Duration,
) -> Option<crate::screen::Ball> {
    ball_filter_with_detail_for_words(session, slot_idx, word, edits, alphabet, bounds, budget)
        .map(|(ball, _)| ball)
}

/// Runs the costed ball screen using `Ball::best_first_strings` on Tier-2 survivors when applicable.
#[allow(clippy::too_many_arguments)]
pub(super) fn ball_costed_with_detail_for_words(
    session: &Session,
    slot_idx: usize,
    word: &str,
    edits: u8,
    alphabet: &Alphabet,
    bounds: &Bounds,
    budget: Duration,
    request: &super::suggest_ball_cost::BestFirstBallRequest<'_>,
) -> Option<(
    crate::screen::CostedBallOutcome,
    Option<crate::screen::BallDetail>,
)> {
    let interrupt = bounds.interrupt_within(budget);
    let screen = session.screen_of(slot_idx, &interrupt).ok()?;
    let supplied = match supplied_overlay_for(session, slot_idx, screen, &interrupt) {
        Ok(s) => s,
        Err(crate::screen::CompileSuppliedErr::Transient) => {
            return Some((crate::screen::CostedBallOutcome::Stopped, None));
        }
        Err(crate::screen::CompileSuppliedErr::Fallback) => {
            unreachable!("overlay returns Ok(Fallback)")
        }
    };
    if matches!(supplied, crate::screen::SuppliedOverlay::Fallback) {
        return None;
    }
    if let crate::screen::SuppliedOverlay::Ready(top) = &supplied {
        if top.cached_extra_surface().is_none() && needs_extra_surface_build(screen) {
            if let Err(crate::screen::CompileSuppliedErr::Transient) =
                screen.ensure_extra_surface(top, &interrupt)
            {
                return Some((crate::screen::CostedBallOutcome::Stopped, None));
            }
        }
    }
    Some(screen.ball_costed_with_detail(word, edits, alphabet, bounds, budget, &supplied, request))
}

/// Runs `ball_filter_for_words` and also returns phase/cap detail when capped or time-stopped.
pub(super) fn ball_filter_with_detail_for_words(
    session: &Session,
    slot_idx: usize,
    word: &str,
    edits: u8,
    alphabet: &Alphabet,
    bounds: &Bounds,
    budget: Duration,
) -> Option<(crate::screen::Ball, Option<crate::screen::BallDetail>)> {
    let interrupt = bounds.interrupt_within(budget);
    let screen = session.screen_of(slot_idx, &interrupt).ok()?;
    let supplied = match supplied_overlay_for(session, slot_idx, screen, &interrupt) {
        Ok(s) => s,
        Err(crate::screen::CompileSuppliedErr::Transient) => {
            return Some((crate::screen::Ball::Stopped, None));
        }
        Err(crate::screen::CompileSuppliedErr::Fallback) => {
            unreachable!("overlay returns Ok(Fallback)")
        }
    };
    if matches!(supplied, crate::screen::SuppliedOverlay::Fallback) {
        return None;
    }
    if let crate::screen::SuppliedOverlay::Ready(top) = &supplied {
        if top.cached_extra_surface().is_none() && needs_extra_surface_build(screen) {
            if let Err(crate::screen::CompileSuppliedErr::Transient) =
                screen.ensure_extra_surface(top, &interrupt)
            {
                return Some((crate::screen::Ball::Stopped, None));
            }
        }
    }
    Some(screen.ball_filter_with_detail(word, edits, alphabet, bounds, budget, &supplied))
}

/// Marks each NFD word in `words` that the ball filter proves unparsable; `None` if the screen cannot be read or the supplied roots changed since the ball run.
pub(super) fn ball_excludes_words<'a>(
    session: &Session,
    slot_idx: usize,
    ball: &crate::screen::BallFilter,
    words: impl Iterator<Item = &'a str>,
) -> Option<Vec<bool>> {
    let screen = session.screen_now_of(slot_idx).ok()??;
    let supplied = supplied_overlay_non_blocking(session, slot_idx, screen).ok()?;
    if !ball.screened_under(&supplied) {
        return None;
    }
    Some(words.map(|w| screen.ball_excludes(ball, w)).collect())
}

/// Screens a slice of NFD candidate strings; `true` means proven unparsable (`Verdict::No`).
pub(super) fn screen_rejects_words<'a>(
    session: &Session,
    slot_idx: usize,
    bounds: &Bounds,
    words: impl Iterator<Item = &'a str>,
    len: usize,
    interrupted: impl Fn() -> bool + Sync,
) -> Vec<bool> {
    screen_rejects_words_with_max_steps(
        session,
        slot_idx,
        bounds,
        words,
        len,
        SUGGEST_SCREEN_MAX_STEPS,
        interrupted,
    )
}

/// Like `screen_rejects_words` with an explicit per-candidate `max_steps` cap.
pub(super) fn screen_rejects_words_with_max_steps<'a>(
    session: &Session,
    slot_idx: usize,
    bounds: &Bounds,
    words: impl Iterator<Item = &'a str>,
    len: usize,
    max_steps: u64,
    interrupted: impl Fn() -> bool + Sync,
) -> Vec<bool> {
    use crate::screen::Word;
    let entries: Vec<Word> = words
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: w.to_string(),
            count: 1,
        })
        .collect();
    let mut rejected = vec![false; len];
    let interrupt = bounds.interrupt();
    let Ok(screen) = session.screen_of(slot_idx, &interrupt) else {
        return rejected;
    };
    let Ok(supplied) = supplied_overlay_for(session, slot_idx, screen, &interrupt) else {
        return rejected;
    };
    if let crate::screen::SuppliedOverlay::Ready(top) = &supplied {
        if top.cached_extra_surface().is_none()
            && needs_extra_surface_build(screen)
            && screen.ensure_extra_surface(top, &interrupt).is_err()
        {
            return rejected;
        }
    }
    let _stopped = screen.screen_rejects_over(
        &entries,
        &supplied,
        bounds.mem_bytes().map(|b| b as u64),
        max_steps,
        interrupted,
        |index| {
            rejected[index] = true;
        },
    );
    rejected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml_with_subrules(count: usize) -> String {
        let subrule = "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment=\"sb\" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule>";
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Many</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions><PhonologicalRule id="pr"><Name>r</Name>
<PhoneticInput><PhoneticSequence><Segment segment="sa" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>{}</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
            subrule.repeat(count)
        )
    }

    #[test]
    fn a_widened_high_subrule_grammar_uses_the_screen_and_cost_gate_trips_too_costly() {
        for count in [64usize, 65, 97] {
            let session =
                Session::open_hc_xml(&xml_with_subrules(count), pg_parse::EngineConfig::cli())
                    .expect("the fixture grammar opens");
            let screen = session
                .screen_of(0, &pg_cascade::Interrupt::never())
                .expect("the screen builds");
            assert!(screen.refusal().is_none(), "{:?}", screen.refusal());
            assert_eq!(
                screen_state_of(&session, 0),
                ScreenState::Used,
                "{count} subrules"
            );
        }
        // Lowering the compiled table-byte gate trips `TooCostly` deterministically.
        let session = Session::open_hc_xml(&xml_with_subrules(1), pg_parse::EngineConfig::cli())
            .expect("the fixture grammar opens");
        let screen = session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .expect("the screen builds");
        let cost = screen.compiled_cost().expect("compiled cost");
        let bytes = cost.surface_nfa_bytes.unwrap_or(cost.table_bytes);
        assert!(bytes > 0);
        let limit = if cost.surface_nfa_bytes.is_some() {
            bytes.div_ceil(SURFACE_NFA_BYTES_FACTOR)
        } else {
            bytes
        };
        screen.set_search_table_bytes_limit_for_test(limit - 1);
        assert_eq!(screen_state_of(&session, 0), ScreenState::TooCostly);
        screen.set_search_table_bytes_limit_for_test(limit);
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
    }

    #[test]
    fn a_97_subrule_gemination_grammar_gets_used_and_ball_filter_works() {
        let lefts = ['a', 'e', 'i', 'o', 'u', 'y'];
        let rights = [
            'b', 'c', 'd', 'f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'p', 'q', 'r', 's', 't', 'v',
        ];
        let segs: String = "aeiouybcdfghjklmnpqrstvxz"
            .chars()
            .map(|c| {
                format!(
                    r#"<SegmentDefinition id="s_{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#
                )
            })
            .collect();
        let mut subrules = String::new();
        let mut count = 0usize;
        'outer: for &r in &rights {
            for &l in &lefts {
                if count == 97 {
                    break 'outer;
                }
                subrules.push_str(&format!(
                    r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_{r}" /></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="s_{l}" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="s_{r}" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule>"#
                ));
                count += 1;
            }
        }
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Gem97</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
{segs}
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions><PhonologicalRule id="pr" multipleApplicationOrder="simultaneous"><Name>r</Name>
<PhoneticInput><PhoneticSequence /></PhoneticInput>
<PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="pr" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
        );
        let session = Session::open_hc_xml(&xml, pg_parse::EngineConfig::cli())
            .expect("the 97-subrule gemination grammar opens");
        let screen = session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .expect("the screen builds");
        assert!(screen.refusal().is_none(), "{:?}", screen.refusal());
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
        let cancel = crate::CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let crate::screen::Ball::Filter(ball) = ball_filter_for_words(
            &session,
            0,
            "ab",
            1,
            session.alphabet_of(0),
            &bounds,
            Duration::from_secs(5),
        )
        .expect("ball filter runs") else {
            panic!("expected Ball::Filter on widened 97-subrule gemination grammar");
        };
        let words = ["ab", "abb", "azb"];
        let excluded = ball_excludes_words(&session, 0, &ball, words.iter().copied())
            .expect("ball excludes runs");
        assert_eq!(excluded, vec![false, false, true]);
    }

    #[test]
    fn compiled_cost_gate_checks_bytes_states_and_layers() {
        let ok = CompiledScreenCost {
            layers: MAX_SCREEN_LAYERS,
            table_bytes: MAX_SCREEN_TABLE_BYTES,
            max_table_states: MAX_TIER2_SCREEN_STATES,
            surface_nfa_bytes: None,
        };
        assert!(!cost_exceeds_bounds(ok, MAX_SCREEN_TABLE_BYTES, Some(0)));
        assert!(cost_exceeds_bounds(
            CompiledScreenCost {
                table_bytes: MAX_SCREEN_TABLE_BYTES + 1,
                ..ok
            },
            MAX_SCREEN_TABLE_BYTES,
            Some(0)
        ));
        assert!(cost_exceeds_bounds(
            CompiledScreenCost {
                max_table_states: MAX_TIER2_SCREEN_STATES + 1,
                ..ok
            },
            MAX_SCREEN_TABLE_BYTES,
            Some(0)
        ));
        assert!(cost_exceeds_bounds(
            CompiledScreenCost {
                layers: MAX_SCREEN_LAYERS + 1,
                ..ok
            },
            MAX_SCREEN_TABLE_BYTES,
            Some(0)
        ));
        // Tier-1 SurfaceNfa stays eligible when base + extra overlay acceptor fit the Tier-1 bound.
        let tier1_ok = CompiledScreenCost {
            layers: MAX_SCREEN_LAYERS + 10,
            table_bytes: MAX_SCREEN_TABLE_BYTES * 2,
            max_table_states: MAX_TIER2_SCREEN_STATES * 2,
            surface_nfa_bytes: Some(MAX_SCREEN_TABLE_BYTES * SURFACE_NFA_BYTES_FACTOR),
        };
        assert!(!cost_exceeds_bounds(
            tier1_ok,
            MAX_SCREEN_TABLE_BYTES,
            Some(0)
        ));
        assert!(cost_exceeds_bounds(
            tier1_ok,
            MAX_SCREEN_TABLE_BYTES,
            Some(1)
        ));
        assert!(cost_exceeds_bounds(tier1_ok, MAX_SCREEN_TABLE_BYTES, None));
        assert!(cost_exceeds_bounds(
            CompiledScreenCost {
                surface_nfa_bytes: Some(MAX_SCREEN_TABLE_BYTES * SURFACE_NFA_BYTES_FACTOR + 1),
                ..tier1_ok
            },
            MAX_SCREEN_TABLE_BYTES,
            Some(0)
        ));
    }

    #[test]
    fn supplied_roots_keep_too_costly_precedence() {
        let session = Session::open_hc_xml(&xml_with_subrules(65), pg_parse::EngineConfig::cli())
            .expect("the fixture grammar opens");
        let screen = session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .expect("the screen builds");
        let lexicon = session.lexicon().expect("grammar takes stems");
        let sig = lexicon.catalog().signatures()[0].id.clone();
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "b".into(),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: None,
            })
            .expect("stem adds");
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
        screen.set_search_table_bytes_limit_for_test(1);
        assert_eq!(screen_state_of(&session, 0), ScreenState::TooCostly);
    }

    #[test]
    fn non_compounding_supplied_roots_use_supplied_top_in_the_ball() {
        let session =
            Session::open_hc_xml(&xml_with_subrules(1), pg_parse::EngineConfig::cli()).unwrap();
        session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .unwrap();
        let lexicon = session.lexicon().unwrap();
        let sig = lexicon.catalog().signatures()[0].id.clone();
        // `xml_with_subrules` rewrites `a -> b`, so official `a` surfaces as `b` and supplied `bb` stays distinct.
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "bb".into(),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: None,
            })
            .unwrap();

        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
        let cancel = crate::CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let candidates = ["b", "bb", "bbb"];
        let rejected = screen_rejects_words(
            &session,
            0,
            &bounds,
            candidates.iter().copied(),
            candidates.len(),
            || false,
        );
        assert_eq!(rejected, vec![false, false, true]);

        // The edit-2 ball screens under `Lex ∪ S` and excludes exactly what the candidate screen does.
        for edits in [1, 2] {
            let crate::screen::Ball::Filter(ball) = ball_filter_for_words(
                &session,
                0,
                "b",
                edits,
                session.alphabet_of(0),
                &bounds,
                Duration::from_secs(5),
            )
            .expect("the ball runs under the supplied overlay") else {
                panic!("a tiny grammar's ball is decided");
            };
            let in_reach = &candidates[..if edits == 1 { 2 } else { 3 }];
            assert_eq!(
                ball_excludes_words(&session, 0, &ball, in_reach.iter().copied()),
                Some(rejected[..in_reach.len()].to_vec()),
                "edits {edits}"
            );
            assert!(
                ball.words().any(|w| w == "bb"),
                "the supplied stem survives"
            );
        }

        // A filter is not applied once the roots it screened under have changed.
        let cancel = crate::CancelToken::new();
        let crate::screen::Ball::Filter(stale) = ball_filter_for_words(
            &session,
            0,
            "b",
            2,
            session.alphabet_of(0),
            &Bounds::unbounded(&cancel),
            Duration::from_secs(5),
        )
        .unwrap() else {
            panic!("a tiny grammar's ball is decided");
        };
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "bbb".into(),
                gloss: String::new(),
                signatures: vec![lexicon.catalog().signatures()[0].id.clone()],
                expected_revision: None,
            })
            .unwrap();
        assert_eq!(
            ball_excludes_words(&session, 0, &stale, candidates.iter().copied()),
            None
        );
    }

    #[test]
    fn compounding_non_head_supplied_root_uses_witness() {
        const COMPOUND_XML: &str = include_str!(
            "../../../pg-conformance-fixtures/tests/data/edge-cases/compound-first-member-after-optional-starts/grammar.xml"
        );
        let session = Session::open_hc_xml(
            COMPOUND_XML,
            pg_parse::EngineConfig::cli().with_guess(Some(false)),
        )
        .unwrap();
        session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .unwrap();
        let lexicon = session.lexicon().unwrap();
        let sigs = lexicon.catalog().signatures();
        let with_mpr = sigs.iter().find(|s| !s.mpr.is_empty()).unwrap();
        let without_mpr = sigs.iter().find(|s| s.mpr.is_empty()).unwrap();

        let ask = |word: &str, max_edits: u64| {
            let line = serde_json::json!({
                "id": "s",
                "op": "suggest",
                "word": word,
                "maxEdits": max_edits,
            });
            let response = crate::handle(
                &session,
                crate::Request::from_value(line).unwrap(),
                &crate::CallCtx {
                    cancel: &crate::CancelToken::new(),
                    marks: None,
                },
            );
            serde_json::to_value(response).unwrap()
        };
        let words = |answer: &serde_json::Value| -> Vec<String> {
            answer["results"][0]["suggestions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["word"].as_str().unwrap().to_string())
                .collect()
        };

        // A root without `mprOk` cannot be a compound non-head, so screening stays `Used` at edit 2.
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "bat".into(),
                gloss: String::new(),
                signatures: vec![without_mpr.id.clone()],
                expected_revision: None,
            })
            .unwrap();
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
        let safe_supplied = ask("bbb", 2);
        assert_eq!(safe_supplied["screen"], "used", "{safe_supplied}");
        assert_eq!(safe_supplied["maxEditsApplied"], 2, "{safe_supplied}");
        assert!(
            words(&safe_supplied).iter().any(|w| w == "bat"),
            "{safe_supplied}"
        );
        let safe_existing = ask("kpp", 2);
        assert_eq!(safe_existing["screen"], "used", "{safe_existing}");
        assert_eq!(safe_existing["maxEditsApplied"], 2, "{safe_existing}");
        assert!(
            words(&safe_existing).iter().any(|w| w == "kan"),
            "{safe_existing}"
        );
        let cancel = crate::CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let probe = ["bat", "kanta", "ppppp"];
        let rejected = screen_rejects_words(
            &session,
            0,
            &bounds,
            probe.iter().copied(),
            probe.len(),
            || false,
        );
        assert_eq!(rejected, vec![false, false, true]);

        // Adding an `mprOk` root requires a witness: non-blocking state reports `Building` until the request warms it.
        let unsafe_id = lexicon
            .add(pg_lexicon::AddRequest {
                stem: "ban".into(),
                gloss: String::new(),
                signatures: vec![with_mpr.id.clone()],
                expected_revision: None,
            })
            .unwrap()
            .value
            .id;
        assert_eq!(screen_state_of(&session, 0), ScreenState::Building);
        let witnessed_answer = ask("bantp", 2);
        assert_eq!(witnessed_answer["screen"], "used", "{witnessed_answer}");
        assert_eq!(witnessed_answer["maxEditsApplied"], 2, "{witnessed_answer}");
        assert!(
            words(&witnessed_answer).iter().any(|w| w == "banta"),
            "{witnessed_answer}"
        );
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
        // Compound words using `ban` stay accepted/undecided while unrelated words are rejected.
        let wit_probe = ["banta", "bat", "ppppp"];
        let wit_rejected = screen_rejects_words(
            &session,
            0,
            &bounds,
            wit_probe.iter().copied(),
            wit_probe.len(),
            || false,
        );
        assert_eq!(wit_rejected, vec![false, false, true]);
        // The edit-2 ball keeps compound words containing `ban` and excludes unrelated non-words (explicit lowercase alphabet avoids `X` -> `x` outside char table).
        let ball_alpha = Alphabet::new(["a", "b", "i", "k", "n", "p", "t"]);
        let crate::screen::Ball::Filter(wit_ball) = ball_filter_for_words(
            &session,
            0,
            "banta",
            2,
            &ball_alpha,
            &bounds,
            Duration::from_secs(5),
        )
        .expect("witnessed ball runs") else {
            panic!("expected Ball::Filter with non-head witness");
        };
        assert_eq!(
            ball_excludes_words(
                &session,
                0,
                &wit_ball,
                ["banta", "banita", "ppppp"].iter().copied()
            ),
            Some(vec![false, false, true])
        );

        // Removing the `mprOk` root restores `SuppliedTop` screening.
        let mut doc = lexicon.export_document();
        doc.entries.retain(|e| e.id != unsafe_id);
        lexicon.import_document(doc).unwrap();
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);
    }

    #[test]
    fn screen_rejects_words_falls_back_conservatively_on_step_cap_and_interrupt() {
        let session =
            Session::open_hc_xml(&xml_with_subrules(1), pg_parse::EngineConfig::cli()).unwrap();
        session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .unwrap();
        let cancel = crate::CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let words = ["b", "bbb"];

        // Normal suggest cap rejects the unparsable candidate and keeps the valid one.
        let normal = screen_rejects_words_with_max_steps(
            &session,
            0,
            &bounds,
            words.iter().copied(),
            words.len(),
            SUGGEST_SCREEN_MAX_STEPS,
            || false,
        );
        assert_eq!(normal, vec![false, true]);

        // A 1-step cap forces `Undecided(StepCap)` and never falsely rejects `"bbb"`.
        let capped = screen_rejects_words_with_max_steps(
            &session,
            0,
            &bounds,
            words.iter().copied(),
            words.len(),
            1,
            || false,
        );
        assert_eq!(capped, vec![false, false]);

        // An immediate cooperative interrupt skips screening and never falsely rejects.
        let stopped = screen_rejects_words(
            &session,
            0,
            &bounds,
            words.iter().copied(),
            words.len(),
            || true,
        );
        assert_eq!(stopped, vec![false, false]);

        // An interrupt firing mid-batch leaves unscreened trailing candidates `false`.
        let batch = ["bbb", "bbb", "bbb", "bbb"];
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let partial = screen_rejects_words(
            &session,
            0,
            &bounds,
            batch.iter().copied(),
            batch.len(),
            || polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 3,
        );
        assert!(partial[0], "{partial:?}");
        assert!(!partial[3], "{partial:?}");
    }

    #[test]
    fn tier1_only_grammar_keeps_max_edits_2_and_ball_with_supplied_stems() {
        let segs: String = "abdefghijklmn"
            .chars()
            .map(|c| {
                format!(
                    r#"<SegmentDefinition id="s_{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#
                )
            })
            .collect();
        let pairs = [
            ('f', 'g'),
            ('g', 'h'),
            ('h', 'i'),
            ('i', 'j'),
            ('j', 'k'),
            ('k', 'l'),
            ('l', 'm'),
            ('m', 'n'),
        ];
        let mut rules = String::from(
            r#"<PhonologicalRule id="pr"><Name>r</Name><PhoneticInput><PhoneticSequence><Segment segment="s_a" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_b" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        );
        let mut rule_ids = vec!["pr".to_string()];
        for (i, (from, to)) in pairs.iter().enumerate() {
            let id = format!("r{i}");
            rules.push_str(&format!(
                r#"<PhonologicalRule id="{id}"><Name>{id}</Name><PhoneticInput><PhoneticSequence><Segment segment="s_{from}" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="s_{to}" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#
            ));
            rule_ids.push(id);
        }
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Tier1Only</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>{segs}</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="{}" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries><LexicalEntry id="le" partOfSpeech="posN"><Allomorphs><Allomorph id="al"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>A</MorphemeId><Gloss>a</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
            rule_ids.join(" ")
        );
        let session = Session::open_hc_xml(&xml, pg_parse::EngineConfig::cli()).unwrap();
        let screen = session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .unwrap();
        let cost = screen.compiled_cost().expect("compiled cost");
        let base_surface = cost.surface_nfa_bytes.expect("tier-1 SurfaceNfa active");
        assert!(
            cost.table_bytes > base_surface,
            "fixture must separate Tier-2 table_bytes ({}) from base SurfaceNfa ({base_surface})",
            cost.table_bytes
        );
        // Set the test gate strictly below Tier-2 `table_bytes` so only Tier-1 keeps the screen `Used`.
        let tier1_only_limit = cost.table_bytes - 1;
        screen.set_search_table_bytes_limit_for_test(tier1_only_limit);
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);

        let lexicon = session.lexicon().unwrap();
        let sig = lexicon.catalog().signatures()[0].id.clone();
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "ddd".into(),
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();

        // Non-blocking lookup sees `Building` until the first request compiles `ExtraSurface`.
        assert_eq!(screen_state_of(&session, 0), ScreenState::Building);

        let ask = |word: &str| {
            let line = serde_json::json!({
                "id": "s",
                "op": "suggest",
                "word": word,
                "maxEdits": 2,
            });
            let response = crate::handle(
                &session,
                crate::Request::from_value(line).unwrap(),
                &crate::CallCtx {
                    cancel: &crate::CancelToken::new(),
                    marks: None,
                },
            );
            serde_json::to_value(response).unwrap()
        };
        let words = |answer: &serde_json::Value| -> Vec<String> {
            answer["results"][0]["suggestions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["word"].as_str().unwrap().to_string())
                .collect()
        };

        // d=0: supplied stem is accepted directly.
        let d0 = ask("ddd");
        assert_eq!(d0["results"][0]["status"], "accepted", "{d0}");
        // d=1 and d=2: Tier-1 overlay stays `Used` at `maxEditsApplied: 2` and recovers `"ddd"`.
        let d1 = ask("dde");
        assert_eq!(d1["screen"], "used", "{d1}");
        assert_eq!(d1["maxEditsApplied"], 2, "{d1}");
        assert!(words(&d1).iter().any(|w| w == "ddd"), "{d1}");
        let d2 = ask("dee");
        assert_eq!(d2["screen"], "used", "{d2}");
        assert_eq!(d2["maxEditsApplied"], 2, "{d2}");
        assert!(words(&d2).iter().any(|w| w == "ddd"), "{d2}");
        // Cached `ExtraSurface` keeps non-blocking `screen_state_of` at `Used`.
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);

        // Edit-2 ball under the Tier-1 overlay keeps `"ddd"` and excludes unrelated `"eee"`.
        let cancel = crate::CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let crate::screen::Ball::Filter(ball) = ball_filter_for_words(
            &session,
            0,
            "dee",
            2,
            session.alphabet_of(0),
            &bounds,
            Duration::from_secs(5),
        )
        .expect("tier-1 ball runs under supplied overlay") else {
            panic!("expected Ball::Filter");
        };
        assert_eq!(
            ball_excludes_words(&session, 0, &ball, ["ddd", "eee"].iter().copied()),
            Some(vec![false, true])
        );

        // Lowering the limit below `(base + extra).div_ceil(3)` trips `TooCostly`.
        let sup = supplied_overlay_non_blocking(&session, 0, screen)
            .expect("cached")
            .clone();
        let extra_bytes = match &sup {
            crate::screen::SuppliedOverlay::Ready(top) => top
                .cached_extra_surface()
                .flatten()
                .expect("cached extra surface")
                .serialized_bytes(),
            _ => panic!("expected SuppliedOverlay::Ready"),
        };
        let min_limit = (base_surface + extra_bytes).div_ceil(SURFACE_NFA_BYTES_FACTOR);
        screen.set_search_table_bytes_limit_for_test(min_limit - 1);
        assert_eq!(screen_state_of(&session, 0), ScreenState::TooCostly);
        screen.set_search_table_bytes_limit_for_test(tier1_only_limit);
        assert_eq!(screen_state_of(&session, 0), ScreenState::Used);

        // Adding another stem (new revision) invalidates the old `BallFilter` and rebuilds.
        lexicon
            .add(pg_lexicon::AddRequest {
                stem: "eee".into(),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: None,
            })
            .unwrap();
        assert_eq!(
            ball_excludes_words(&session, 0, &ball, ["ddd", "eee"].iter().copied()),
            None
        );
        let after = ask("dee");
        assert_eq!(after["screen"], "used", "{after}");
        assert_eq!(after["maxEditsApplied"], 2, "{after}");
        assert!(words(&after).iter().any(|w| w == "eee"), "{after}");
    }
}
