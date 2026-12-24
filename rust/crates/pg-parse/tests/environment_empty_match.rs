//! A rewrite or allomorph environment whose pattern is all optional holds beside the target even when the word goes on past it. The grammars are invented.

use pg_parse::Morpher;

const LEFT: &str = include_str!("data/environment-empty-match/left-optional.xml");
const LEFT_AFTER_DELETION: &str =
    include_str!("data/environment-empty-match/left-optional-after-deletion.xml");
const LEFT_AT_WORD_START: &str =
    include_str!("data/environment-empty-match/left-optional-at-word-start.xml");
const RIGHT_AFTER_DELETION: &str =
    include_str!("data/environment-empty-match/right-optional-after-deletion.xml");

const ALLOMORPH_REQUIRED: &str =
    include_str!("data/environment-empty-match/allomorph-required.xml");
const ALLOMORPH_EXCLUDED: &str =
    include_str!("data/environment-empty-match/allomorph-excluded.xml");
const ALLOMORPH_EARLIER: &str = include_str!("data/environment-empty-match/allomorph-earlier.xml");

const RIGHT_BEFORE_WORD_END: &str =
    include_str!("data/environment-empty-match/right-optional-before-word-end.xml");
const EPENTHESIS_BEFORE_WORD_END: &str =
    include_str!("data/environment-empty-match/right-optional-before-word-end-epenthesis.xml");

const ALLOMORPH_RIGHT_REQUIRED: &str =
    include_str!("data/environment-empty-match/allomorph-right-required.xml");
const ALLOMORPH_RIGHT_EXCLUDED: &str =
    include_str!("data/environment-empty-match/allomorph-right-excluded.xml");

/// Each analysis of `word` as its morpheme ids, sorted, repeats kept.
fn analyses(xml: &str, word: &str) -> Vec<String> {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
    let morpher = Morpher::new(grammar, usize::MAX);
    let mut ids: Vec<String> = morpher
        .parse_word(word)
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    ids.sort();
    ids
}

/// `k -> a / V? _` after the `t` of a prefix: `tk-` + `t` surfaces as `tat`.
#[test]
fn an_optional_left_environment_matches_nothing_after_other_segments() {
    assert_eq!(analyses(LEFT, "tat"), ["AFFIX+ROOT"]);
}

/// The same environment when the segments before the target are ones a deletion restored.
#[test]
fn an_optional_left_environment_matches_nothing_beside_a_restored_segment() {
    assert_eq!(analyses(LEFT_AFTER_DELETION, "at"), ["AFFIX+ROOT"]);
}

/// `# V? _` still needs the word start: the `k` after the prefix's `t` is not at it.
#[test]
fn an_anchored_optional_environment_still_needs_the_word_start() {
    assert_eq!(analyses(LEFT_AT_WORD_START, "tat"), Vec::<String>::new());
}

/// `k -> a / _ V? #` with a deleted `y` restored after the target.
#[test]
fn an_optional_right_environment_matches_nothing_before_a_restored_segment() {
    assert_eq!(analyses(RIGHT_AFTER_DELETION, "ta"), ["ROOT+AFFIX"]);
}

/// Allomorph environments read the same matcher: the root `t` requires `(i) _`, which holds after the prefix `tk-`.
#[test]
fn a_required_optional_allomorph_environment_holds_after_other_segments() {
    assert_eq!(analyses(ALLOMORPH_REQUIRED, "tkt"), ["AFFIX+ROOT"]);
}

/// Excluding `(i) _` excludes every position, so the allomorph is refused mid-word as at the word start; C# agrees.
#[test]
fn an_excluded_optional_allomorph_environment_refuses_after_other_segments() {
    assert_eq!(analyses(ALLOMORPH_EXCLUDED, "tkt"), Vec::<String>::new());
}

/// The earlier allomorph `t` applies wherever its environment holds, so the later `a` is blocked there; C# agrees.
#[test]
fn an_earlier_allomorph_whose_environment_holds_blocks_a_later_one() {
    assert_eq!(analyses(ALLOMORPH_EARLIER, "tkt"), ["AFFIX+ROOT"]);
    assert_eq!(analyses(ALLOMORPH_EARLIER, "tka"), Vec::<String>::new());
}

/// `C -> t / _ x? #` with a deleted `z` restored after the target: nothing is matched and the word end still follows.
#[test]
fn an_optional_right_environment_reaches_the_word_end_past_a_restored_segment() {
    assert_eq!(analyses(RIGHT_BEFORE_WORD_END, "t"), ["k0"]);
}

/// The same environment on an epenthesis: `0 -> a / _ y? #`, then `i -> 0`.
#[test]
fn an_epenthesis_before_an_optional_word_end_is_undone_beside_a_restored_segment() {
    assert_eq!(analyses(EPENTHESIS_BEFORE_WORD_END, "a"), ["i0"]);
}

/// The root requires `_ (i) #` and a suffix adds only a boundary after it, which is an optional node before the word end.
#[test]
fn a_required_right_allomorph_environment_holds_before_a_boundary() {
    assert_eq!(
        analyses(ALLOMORPH_RIGHT_REQUIRED, "t"),
        ["ROOT", "ROOT+AFFIX"]
    );
}

/// Excluding `_ (i) #` therefore refuses the root there as well; C# agrees.
#[test]
fn an_excluded_right_allomorph_environment_refuses_before_a_boundary() {
    assert_eq!(
        analyses(ALLOMORPH_RIGHT_EXCLUDED, "t"),
        Vec::<String>::new()
    );
}
