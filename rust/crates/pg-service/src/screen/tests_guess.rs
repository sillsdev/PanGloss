//! A grammar with a lexical-pattern root screens with guessing off, and keeps every guessed word out of `no` with guessing on.

use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

use super::guess::PATTERN_ROOT_REFUSAL;
use super::{
    BuildLimits, ScreenSession, StageChoice, StageStatus, SuppliedOverlay, Verdict, Word,
    STAGE_PAYS_WORDS,
};

const PATTERN_GRAMMAR: &str = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");

const PROBE: [&str; 14] = [
    "ga", "gad", "gag", "dad", "ddd", "gagd", "a", "da", "agd", "gaga", "ag", "d", "gagad", "dd",
];

fn grammar(guess_roots: bool) -> Arc<Grammar> {
    let mut g = pg_grammar::load(PATTERN_GRAMMAR).expect("the fixture grammar loads");
    g.guess_roots = guess_roots;
    Arc::new(g)
}

fn parses(g: &Arc<Grammar>, word: &str, guess: bool) -> bool {
    let morpher = Morpher::new(Arc::clone(g), usize::MAX);
    let opts = ParseOptions::default().with_guess_root(guess);
    !morpher.parse_word_opts(word, &opts).analyses.is_empty()
}

fn verdicts(session: &ScreenSession) -> Vec<Verdict> {
    let words: Vec<Word> = PROBE
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect();
    let mut out = Vec::new();
    session
        .run(
            &words,
            &[],
            1,
            None,
            |_| false,
            |row| {
                out.push(row.outcome);
                Ok(())
            },
        )
        .unwrap();
    out
}

fn build(g: &Arc<Grammar>, guess: Option<bool>) -> ScreenSession {
    ScreenSession::build_within(
        Arc::clone(g),
        BuildLimits {
            guess,
            ..BuildLimits::default()
        },
    )
    .expect("an uninterrupted build")
}

#[test]
fn a_pattern_root_grammar_builds_a_screen_and_rejects_guess_only_words_with_guessing_off() {
    let g = grammar(false);
    let session = build(&g, None);
    assert!(session.refusal().is_none(), "a pattern root is not refused");
    assert!(!session.guess_overlay);
    let mut guess_only_no = 0;
    for (word, verdict) in PROBE.iter().zip(verdicts(&session)) {
        if parses(&g, word, false) {
            assert_ne!(
                verdict,
                Verdict::No,
                "{word}: HC parses it with guessing off"
            );
        } else if verdict == Verdict::No && parses(&g, word, true) {
            guess_only_no += 1;
        }
    }
    assert!(
        guess_only_no > 0,
        "a word that only a guessed root parses is a no when roots are not guessed"
    );
}

#[test]
fn a_pattern_root_grammar_never_says_no_to_a_guessed_word_with_guessing_on() {
    let g = grammar(false);
    for session in [build(&g, Some(true)), build(&grammar(true), None)] {
        assert!(session.refusal().is_none());
        assert!(session.guess_overlay, "the guessed-root overlay is kept");
        let mut guess_only = 0;
        for (word, verdict) in PROBE.iter().zip(verdicts(&session)) {
            if parses(&g, word, true) {
                assert_ne!(
                    verdict,
                    Verdict::No,
                    "{word}: HC parses it with guessing on"
                );
                guess_only += usize::from(!parses(&g, word, false));
            }
        }
        assert!(guess_only > 0, "control: some word parses only by guessing");
    }
}

#[test]
fn the_session_setting_overrides_the_grammars_guess_roots() {
    let off = build(&grammar(true), Some(false));
    assert!(!off.guess_overlay);
    let on = build(&grammar(false), Some(true));
    assert!(on.guess_overlay);
    assert!(off.refusal().is_none() && on.refusal().is_none());
}

#[test]
fn a_guessing_pattern_root_grammar_refuses_only_the_stage_not_the_screen() {
    let templated = PATTERN_GRAMMAR
        .replace(
            r#"<Stratum characterDefinitionTable="t1" morphologicalRules="mrEd">"#,
            r#"<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="">"#,
        )
        .replace(
            r#"<MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV">"#,
            r#"<MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" multipleApplication="1">"#,
        )
        .replace(
            "</MorphologicalRuleDefinitions>",
            r#"</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate final="true"><Name>T</Name><Slot optional="true" morphologicalRules="mrEd"><Name>s1</Name></Slot><Slot optional="true" morphologicalRules="mrEd"><Name>s2</Name></Slot><Slot optional="true" morphologicalRules="mrEd"><Name>s3</Name></Slot></AffixTemplate></AffixTemplates>"#,
        );
    let mut g = pg_grammar::load(&templated).expect("the templated pattern fixture loads");
    g.guess_roots = true;
    let g = Arc::new(g);
    for choice in [StageChoice::On, StageChoice::ForWords(STAGE_PAYS_WORDS)] {
        let session = ScreenSession::build_within(
            Arc::clone(&g),
            BuildLimits {
                template_stage: choice,
                ..BuildLimits::default()
            },
        )
        .expect("an uninterrupted build");
        assert!(
            session.refusal().is_none(),
            "only the stage should be refused, not the whole screen: {:?}",
            session.refusal()
        );
        assert_eq!(
            session.stage,
            StageStatus::Refused(PATTERN_ROOT_REFUSAL.to_string())
        );
        assert!(session.guess_overlay);
        for (word, verdict) in PROBE.iter().zip(verdicts(&session)) {
            if parses(&g, word, true) {
                assert_ne!(
                    verdict,
                    Verdict::No,
                    "{word}: HC parses it with guessing on"
                );
            }
        }
    }
}

#[test]
fn non_guessing_reject_pruning_drops_guess_only_words_on_a_guessing_screen() {
    let g = grammar(true);
    let session = build(&g, None);
    assert!(session.guess_overlay);
    let words: Vec<Word> = PROBE
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect();
    let mut rejected = vec![false; PROBE.len()];
    let stopped = session.screen_rejects_over(
        &words,
        &SuppliedOverlay::None,
        None,
        u64::MAX,
        || false,
        |idx| rejected[idx] = true,
    );
    assert!(!stopped);
    let mut guess_only_rejected = 0;
    for ((word, &is_rejected), plain_verdict) in PROBE.iter().zip(&rejected).zip(verdicts(&session))
    {
        if parses(&g, word, false) {
            assert!(!is_rejected, "{word}: HC parses it without guessing");
        } else if is_rejected && parses(&g, word, true) {
            assert_ne!(
                plain_verdict,
                Verdict::No,
                "{word}: plain guessing screen must not reject a guessed word"
            );
            guess_only_rejected += 1;
        }
    }
    assert!(
        guess_only_rejected > 0,
        "suggest/classify pruning should run without the Σ* guess overlay"
    );
}

#[test]
fn a_prebuilt_pattern_root_screen_attaches_guess_top_when_guessing_is_on() {
    use pg_cascade::screen::{Screen, ScreenCaps};
    use pg_cascade::{BuildMeter, CascadeLayers, DecodeLimits};

    let g = grammar(false);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = pg_foma::cascade_intersect::build_cascade(&g, false, &mut meter).unwrap();
    let plain = layers
        .reduced_screen(
            Default::default(),
            ScreenCaps::default(),
            &mut meter,
            &Default::default(),
        )
        .unwrap();
    let bytes = layers.encode_with_screen(&plain);
    let (decoded_layers, decoded_screen) =
        CascadeLayers::decode_with_screen(&bytes, DecodeLimits::default(), ScreenCaps::default())
            .unwrap();
    let prebuilt: Screen =
        decoded_screen.expect("plain pattern-root screen encodes cleanly for SCRN");

    for (gram, guess, template_stage, expected_stage) in [
        (
            Arc::clone(&g),
            Some(true),
            StageChoice::Off,
            StageStatus::Off,
        ),
        (
            grammar(true),
            None,
            StageChoice::On,
            StageStatus::Refused(PATTERN_ROOT_REFUSAL.to_string()),
        ),
    ] {
        let session = ScreenSession::from_precompiled(
            Arc::clone(&gram),
            decoded_layers.clone(),
            Some(prebuilt.fork()),
            BuildLimits {
                guess,
                template_stage,
                ..BuildLimits::default()
            },
        )
        .expect("an uninterrupted load");
        assert!(session.refusal().is_none(), "{:?}", session.refusal());
        assert!(
            session.guess_overlay,
            "prebuilt SCRN screen must attach Σ* guess_top on a guessing pattern-root grammar"
        );
        assert_eq!(session.stage, expected_stage);
        let mut guess_only = 0;
        for (word, verdict) in PROBE.iter().zip(verdicts(&session)) {
            if parses(&gram, word, true) {
                assert_ne!(
                    verdict,
                    Verdict::No,
                    "{word}: HC parses it with guessing on"
                );
                guess_only += usize::from(!parses(&gram, word, false));
            }
        }
        assert!(guess_only > 0, "control: some word parses only by guessing");
    }
}
