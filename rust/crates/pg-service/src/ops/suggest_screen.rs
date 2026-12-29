//! Whether the candidate screen backs a `suggest` or `classify` similarity search, answered at once.

use pg_grammar::model::{Grammar, PhonRuleDef};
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
    /// The lexicon holds supplied roots, which the grammar-only screen would wrongly screen out.
    RootsSupplied,
    /// The build thread panicked or could not start.
    Failed,
}

/// The most subrules one phonology rule may have for a candidate search to use the screen.
const MAX_SUBRULES_FOR_SEARCH: usize = 64;

/// A rule with very many subrules makes screening one candidate cost about as much as parsing it, so a search bounded by a deadline finds less with the screen than without (#1847). A count of the grammar, so the choice is the same on every machine; screening a word list is not affected.
pub(super) fn costs_more_than_it_saves(grammar: &Grammar) -> bool {
    grammar.prules.iter().any(|rule| {
        matches!(rule, PhonRuleDef::Rewrite(rewrite) if rewrite.subrules.len() > MAX_SUBRULES_FOR_SEARCH)
    })
}

/// The screen's state for `slot_idx` at once: a request never waits for the build, so its whole deadline goes to the search.
pub(super) fn screen_state_of(session: &Session, slot_idx: usize) -> ScreenState {
    // The screen knows the grammar's own roots only; a supplied root would be screened out of a word it makes valid.
    if session.lexicon_has_roots_of(slot_idx) {
        return ScreenState::RootsSupplied;
    }
    {
        if !session.has_screen_source_of(slot_idx) {
            return ScreenState::Absent;
        }
        match session.screen_now_of(slot_idx) {
            Ok(Some(screen)) if screen.refusal().is_some() => ScreenState::Refused,
            Ok(Some(screen)) if costs_more_than_it_saves(screen.grammar()) => {
                ScreenState::TooCostly
            }
            Ok(Some(_)) => ScreenState::Used,
            Ok(None) | Err(crate::screen::ScreenWaitError::Interrupted(_)) => ScreenState::Building,
            Err(crate::screen::ScreenWaitError::BuildFailed(_)) => ScreenState::Failed,
        }
    }
}

/// Runs the ball filter for `edits` around `word` against a ready screen; `None` if the screen cannot be read.
pub(super) fn ball_filter_for_words(
    session: &Session,
    slot_idx: usize,
    word: &str,
    edits: u8,
    alphabet: &Alphabet,
    bounds: &Bounds,
    budget: Duration,
) -> Option<crate::screen::Ball> {
    let screen = session
        .screen_of(slot_idx, &pg_cascade::Interrupt::never())
        .ok()?;
    Some(screen.ball_filter(word, edits, alphabet, bounds, budget))
}

/// Marks each NFD word in `words` that the ball filter proves unparsable; `None` if the screen cannot be read.
pub(super) fn ball_excludes_words<'a>(
    session: &Session,
    slot_idx: usize,
    ball: &crate::screen::BallFilter,
    words: impl Iterator<Item = &'a str>,
) -> Option<Vec<bool>> {
    let screen = session
        .screen_of(slot_idx, &pg_cascade::Interrupt::never())
        .ok()?;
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
    use crate::screen::{Verdict, Word};
    let entries: Vec<Word> = words
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: w.to_string(),
            count: 1,
        })
        .collect();
    let mut rejected = vec![false; len];
    let Ok(screen) = session.screen_of(slot_idx, &pg_cascade::Interrupt::never()) else {
        return rejected;
    };
    let ran = screen.run_plain(
        &entries,
        1,
        bounds.mem_bytes().map(|b| b as u64),
        |_| interrupted(),
        |row| {
            if row.outcome == Verdict::No {
                rejected[row.index] = true;
            }
            Ok(())
        },
    );
    drop(ran);
    rejected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_subrules(count: usize) -> Grammar {
        pg_grammar::load(&xml_with_subrules(count)).expect("the fixture grammar loads")
    }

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
    fn a_session_reports_why_its_search_leaves_the_screen_off() {
        for (count, expected) in [
            (MAX_SUBRULES_FOR_SEARCH, ScreenState::Used),
            (MAX_SUBRULES_FOR_SEARCH + 1, ScreenState::TooCostly),
        ] {
            let session =
                Session::open_hc_xml(&xml_with_subrules(count), pg_parse::EngineConfig::cli())
                    .expect("the fixture grammar opens");
            let screen = session
                .screen_of(0, &pg_cascade::Interrupt::never())
                .expect("the screen builds");
            assert!(screen.refusal().is_none(), "{:?}", screen.refusal());
            assert_eq!(screen_state_of(&session, 0), expected, "{count} subrules");
        }
    }

    #[test]
    fn a_search_leaves_the_screen_off_only_past_the_subrule_count() {
        assert!(!costs_more_than_it_saves(&with_subrules(
            MAX_SUBRULES_FOR_SEARCH
        )));
        assert!(costs_more_than_it_saves(&with_subrules(
            MAX_SUBRULES_FOR_SEARCH + 1
        )));
    }
}
