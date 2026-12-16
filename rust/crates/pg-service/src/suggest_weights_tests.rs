use std::sync::Arc;

use super::*;

const DEFAULT: &str = include_str!("../weights/default.toml");

thread_local! {
    /// While set, the searches this thread runs never stop at `maxSuggestions`: the reference the stop bound is checked against.
    pub(crate) static NO_EARLY_STOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn refused(text: &str) -> String {
    SuggestWeights::from_text(text).unwrap_err().message
}

#[test]
fn the_default_file_is_the_built_in() {
    let file = SuggestWeights::from_text(DEFAULT).unwrap();
    assert_eq!(&file, SuggestWeights::default_weights().as_ref());
    assert_eq!(file.language(), DEFAULT_LANGUAGE);
    assert!(file.edits_are_flat());
    assert!(file.stages_are_ordered(false, UNIT));
    assert!(file.stages_are_ordered(true, UNIT));
}

#[test]
fn the_default_scores_are_the_ones_that_gave_the_old_order() {
    let w = SuggestWeights::default_weights();
    let edit = SuggestionKind::Edit;
    assert_eq!(w.score(edit, 1, UNIT, false), UNIT);
    assert_eq!(w.score(edit, 2, 2 * UNIT, false), 103 * UNIT);
    assert_eq!(w.score(SuggestionKind::Case, 0, 0, false), 0);
    assert_eq!(w.score(SuggestionKind::Script, 0, 0, true), 0);
    // One edit at the dearest price is still below the cheapest two-edit score.
    assert!(
        w.score(edit, 1, 100 * UNIT, false) + w.frequency.max_penalty < w.score(edit, 2, 0, false)
    );
    assert_eq!(w.vouched(edit, 2), 101 * UNIT);
    assert_eq!(w.vouched(edit, 1), 0);
    assert_eq!(w.frequency.max_penalty, UNIT - 1);
}

#[test]
fn comments_order_and_layout_do_not_change_the_identity() {
    let tidy = SuggestWeights::from_text(DEFAULT).unwrap();
    let plain: String = DEFAULT
        .lines()
        .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\r\n");
    assert_eq!(SuggestWeights::from_text(&plain).unwrap().id(), tidy.id());
    let changed = DEFAULT.replace("edit2_offset = 101.0", "edit2_offset = 5.0");
    assert_ne!(SuggestWeights::from_text(&changed).unwrap().id(), tidy.id());
    assert_eq!(tidy.id().len(), 64);
}

#[test]
fn an_integer_is_a_number() {
    let text = DEFAULT.replace("sub = 1.0", "sub = 1");
    assert!(SuggestWeights::from_text(&text).unwrap().edits_are_flat());
}

#[test]
fn every_key_is_required_and_named() {
    for line in DEFAULT.lines() {
        let Some((name, _)) = line.split_once(" = ") else {
            continue;
        };
        if line.starts_with('#') || line.starts_with("format") {
            continue;
        }
        let without: String = DEFAULT
            .lines()
            .filter(|l| *l != line)
            .collect::<Vec<_>>()
            .join("\n");
        let message = refused(&without);
        assert!(
            message.contains("missing") && message.contains(name),
            "{name}: {message}"
        );
    }
}

#[test]
fn a_missing_table_is_named() {
    let without = DEFAULT.replace("[tier]", "[tierx]");
    let message = refused(&without);
    assert!(
        message.contains("tierx") || message.contains("tier"),
        "{message}"
    );
    let none = DEFAULT.split("[edit]").next().unwrap();
    assert!(refused(none).contains("missing table [edit]"));
}

#[test]
fn an_unknown_key_is_named() {
    let message = refused(&DEFAULT.replace("sub = 1.0", "sub = 1.0\nsup = 2.0"));
    assert!(message.contains("sup"), "{message}");
    let message = refused(&format!("{DEFAULT}\n[extra]\nx = 1\n"));
    assert!(message.contains("extra"), "{message}");
}

#[test]
fn a_wrong_type_is_named() {
    let message = refused(&DEFAULT.replace("sub = 1.0", "sub = \"high\""));
    assert!(message.contains("sub"), "{message}");
    let message = refused(&DEFAULT.replace(
        "stays_inside_cost_step = true",
        "stays_inside_cost_step = 1",
    ));
    assert!(message.contains("stays_inside_cost_step"), "{message}");
}

#[test]
fn a_value_out_of_range_is_named() {
    for (from, to, name) in [
        ("sub = 1.0", "sub = -1.0", "edit.sub"),
        ("sub = 1.0", "sub = 101.0", "edit.sub"),
        ("scale = 1.0", "scale = nan", "decimal"),
        (
            "unseen_floor = 0.5",
            "unseen_floor = 0.0",
            "frequency.unseen_floor",
        ),
        (
            "unseen_group_share = 0.25",
            "unseen_group_share = 2.0",
            "frequency.unseen_group_share",
        ),
    ] {
        let message = refused(&DEFAULT.replace(from, to));
        assert!(message.contains(name), "{name}: {message}");
    }
}

#[test]
fn another_format_is_refused() {
    let message = refused(&DEFAULT.replace("/v1", "/v2"));
    assert!(message.contains("unknown format"), "{message}");
    assert!(refused("language = \"x\"").contains("format"));
}

#[test]
fn a_two_edit_offset_below_the_one_edit_ceiling_lets_a_cheap_two_edit_win() {
    let tuned =
        SuggestWeights::from_text(&DEFAULT.replace("edit2_offset = 101.0", "edit2_offset = 0.5"))
            .unwrap();
    assert!(!tuned.stages_are_ordered(false, UNIT));
    let edit = SuggestionKind::Edit;
    assert!(tuned.score(edit, 2, 2 * UNIT / 10, false) < tuned.score(edit, 1, 5 * UNIT, false));
}

#[test]
fn the_keyboard_scale_multiplies_a_table_cost() {
    let tuned = SuggestWeights::from_text(&DEFAULT.replace("scale = 1.0", "scale = 2.0")).unwrap();
    assert_eq!(tuned.score(SuggestionKind::Edit, 1, UNIT / 2, false), UNIT);
}

#[test]
fn script_cost_is_charged_once_to_a_swapped_search() {
    let tuned =
        SuggestWeights::from_text(&DEFAULT.replace("script = 0.0", "script = 0.25")).unwrap();
    assert_eq!(tuned.score(SuggestionKind::Script, 0, 0, true), UNIT / 4);
    assert_eq!(
        tuned.score(SuggestionKind::Edit, 1, UNIT, true),
        UNIT + UNIT / 4
    );
    assert_eq!(tuned.score(SuggestionKind::Edit, 1, UNIT, false), UNIT);
}

fn file_for(language: &str, offset: &str) -> Arc<SuggestWeights> {
    let text = DEFAULT
        .replace(
            "language = \"default\"",
            &format!("language = \"{language}\""),
        )
        .replace("edit2_offset = 101.0", &format!("edit2_offset = {offset}"));
    Arc::new(SuggestWeights::from_text(&text).unwrap())
}

#[test]
fn a_language_picks_its_file_and_anything_else_the_default() {
    let files = [file_for("sw", "7.0"), file_for("sme-NO", "8.0")];
    let default = SuggestWeights::default_weights();
    let pick = |tag: Option<&str>| choose(&files, tag, default).language().to_string();
    assert_eq!(pick(Some("sw")), "sw");
    assert_eq!(pick(Some("SW")), "sw");
    assert_eq!(pick(Some("sw-KE")), "sw");
    assert_eq!(pick(Some("sme-NO")), "sme-NO");
    assert_eq!(pick(Some("sme")), "default");
    assert_eq!(pick(Some("tam")), "default");
    assert_eq!(pick(None), "default");
}

#[test]
fn the_cache_identity_names_a_host_file_by_its_values() {
    let own = file_for("default", "50.0");
    let host = Weights::Host(own.clone());
    assert_eq!(host.identity(), format!("host:{}", own.id()));
    assert_eq!(host.for_language(Some("sw")).id(), own.id());
    assert!(Weights::Shipped.identity().starts_with("shipped:"));
    assert_ne!(Weights::Shipped.identity(), host.identity());
}

#[test]
fn a_range_error_names_its_line_and_column() {
    let message = refused(&DEFAULT.replace("sub = 1.0", "sub = 101.0"));
    assert!(
        message.contains("line ") && message.contains("column "),
        "{message}"
    );
}

#[test]
fn a_negative_zero_is_zero_and_the_same_identity() {
    let plain = SuggestWeights::from_text(DEFAULT).unwrap();
    let negative =
        SuggestWeights::from_text(&DEFAULT.replace("case = 0.0", "case = -0.0")).unwrap();
    assert_eq!(plain.id(), negative.id());
}

fn held_with(from: &str, to: &str) -> SuggestWeights {
    SuggestWeights::from_text(&DEFAULT.replace(from, to)).unwrap()
}

#[test]
fn counts_that_may_pass_a_dearer_word_forbid_stopping_early() {
    let loose = held_with(
        "stays_inside_cost_step = true",
        "stays_inside_cost_step = false",
    );
    assert!(loose.stages_are_ordered(false, UNIT));
    assert!(!loose.stages_are_ordered(true, UNIT));
    let free = SuggestWeights::from_text(
        &DEFAULT
            .replace("max_penalty = 0.999999", "max_penalty = 0.0")
            .replace(
                "stays_inside_cost_step = true",
                "stays_inside_cost_step = false",
            ),
    )
    .unwrap();
    assert!(free.stages_are_ordered(true, UNIT));
}

#[test]
fn a_variant_that_costs_a_whole_edit_is_unordered_once_counts_can_tie_it() {
    let dear = held_with("case = 0.0", "case = 1.0");
    assert!(dear.stages_are_ordered(false, UNIT));
    assert!(!dear.stages_are_ordered(true, UNIT));
    // A one-edit price below the variant cost can outrank the variant.
    assert!(!dear.stages_are_ordered(false, UNIT / 2));
}

#[test]
fn a_dear_script_cost_or_a_keyboard_scale_moves_the_bound() {
    let swapped = held_with("script = 0.0", "script = 2.0");
    assert!(!swapped.stages_are_ordered(false, UNIT));
    let scaled = held_with("scale = 1.0", "scale = 2.0");
    assert!(!scaled.stages_are_ordered(false, UNIT));
}

#[test]
fn counts_are_in_the_bound_even_when_the_step_clamp_is_on() {
    // A 99-cost edit with up to 5.0 of counts reaches 104, above an unseen two-edit word at 101.2.
    let five = held_with("max_penalty = 0.999999", "max_penalty = 5.0");
    assert!(five.stages_are_ordered(false, UNIT));
    assert!(!five.stages_are_ordered(true, UNIT));
    // The default's penalty stays under one edit, so counts held keep the early stop.
    assert!(SuggestWeights::default_weights().stages_are_ordered(true, UNIT));
}
