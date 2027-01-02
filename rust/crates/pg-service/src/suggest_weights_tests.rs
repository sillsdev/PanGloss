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
    assert!(file.stages_are_ordered(UNIT));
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
    assert!(w.score(edit, 1, 100 * UNIT, false) < w.score(edit, 2, 0, false));
    assert_eq!(w.vouched(edit, 2), 103 * UNIT);
    assert_eq!(w.vouched(edit, 1), UNIT);
    assert_eq!(w.frequency.units_per_nat, 0.033 * UNIT as f64);
    assert_eq!(w.frequency.document_weight, 0.0);
    assert_eq!(w.frequency.attested_word_weight, 0.662);
    assert_eq!(w.frequency.doc_word_weight, 0.032);
    assert_eq!(w.frequency.doc_recency_weight, 0.0);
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
        if line.starts_with('#')
            || line.starts_with("format")
            || line.starts_with("document_weight = ")
            || line.starts_with("attested_word_weight = ")
            || line.starts_with("doc_word_weight = ")
            || line.starts_with("doc_recency_weight = ")
        {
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
    let message = refused(&DEFAULT.replace("units_per_nat = 0.033", "units_per_nat = \"high\""));
    assert!(message.contains("units_per_nat"), "{message}");
}

#[test]
fn a_value_out_of_range_is_named() {
    for (from, to, name) in [
        ("sub = 1.0", "sub = -1.0", "edit.sub"),
        ("sub = 1.0", "sub = 101.0", "edit.sub"),
        ("scale = 1.0", "scale = nan", "decimal"),
        (
            "units_per_nat = 0.033",
            "units_per_nat = 11.0",
            "frequency.units_per_nat",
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
    assert!(!tuned.stages_are_ordered(UNIT));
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
    let err = SuggestWeights::from_text(&DEFAULT.replace("sub = 1.0", "sub = 101.0")).unwrap_err();
    assert!(
        err.message.contains("line ") && err.message.contains("column "),
        "{}",
        err.message
    );
    assert!(err.fields.get("line").and_then(|v| v.as_u64()).is_some());
    assert!(err.fields.get("column").and_then(|v| v.as_u64()).is_some());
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
fn a_variant_that_costs_a_whole_edit_is_ordered_until_a_cheaper_edit_exists() {
    let dear = held_with("case = 0.0", "case = 1.0");
    assert!(dear.stages_are_ordered(UNIT));
    assert!(!dear.stages_are_ordered(UNIT / 2));
}

#[test]
fn a_dear_script_cost_or_a_keyboard_scale_moves_the_bound() {
    let swapped = held_with("script = 0.0", "script = 2.0");
    assert!(!swapped.stages_are_ordered(UNIT));
    let scaled = held_with("scale = 1.0", "scale = 2.0");
    assert!(!scaled.stages_are_ordered(UNIT));
}

#[test]
fn the_stage_floors_are_what_an_unseen_word_can_score_with_no_counts_added() {
    let w = SuggestWeights::default_weights();
    assert_eq!(w.stage_floors(UNIT), [0, UNIT, 103 * UNIT]);
    let tuned = held_with("edit2_offset = 101.0", "edit2_offset = 0.5");
    assert_eq!(tuned.stage_floors(UNIT)[2], UNIT / 2 + 2 * UNIT);
}

#[test]
fn the_removed_frequency_keys_are_refused_by_name() {
    for key in [
        "max_penalty = 0.999999",
        "unseen_floor = 0.5",
        "unseen_group_share = 0.25",
        "stays_inside_cost_step = true",
    ] {
        let message = refused(&DEFAULT.replace(
            "units_per_nat = 0.033",
            &format!("units_per_nat = 0.033\n{key}"),
        ));
        let name = key.split(' ').next().unwrap();
        assert!(message.contains(name), "{name}: {message}");
    }
}

#[test]
fn zero_nats_weigh_nothing() {
    assert!(SuggestWeights::default_weights().counts_weigh());
    assert!(!held_with("units_per_nat = 0.033", "units_per_nat = 0.0").counts_weigh());
}

#[test]
fn sha_is_lowercase_sha256_of_raw_toml_bytes() {
    let default = SuggestWeights::default_weights();
    let expected = format!("{:x}", Sha256::digest(DEFAULT.as_bytes()));
    assert_eq!(default.sha(), expected);
    assert_eq!(default.sha().len(), 64);
    let with_comment = format!("{DEFAULT}\n# extra comment\n");
    let loaded = SuggestWeights::from_text(&with_comment).unwrap();
    assert_eq!(loaded.id(), default.id());
    assert_ne!(loaded.sha(), default.sha());
}

#[test]
fn document_weight_defaults_to_zero_when_omitted_and_rejects_invalid_values() {
    let default = SuggestWeights::default_weights();
    assert!(!default.uses_word_shape_document());
    assert!(default.uses_doc_word_counts());
    assert!(default.uses_document());
    let without_doc_weight: String = DEFAULT
        .lines()
        .filter(|l| !l.starts_with("document_weight = "))
        .collect::<Vec<_>>()
        .join("\n");
    let omitted = SuggestWeights::from_text(&without_doc_weight).unwrap();
    assert_eq!(omitted.frequency.document_weight, 0.0);
    assert_eq!(omitted.id(), default.id());

    let neg_zero = held_with("document_weight = 0.0", "document_weight = -0.0");
    assert_eq!(neg_zero.frequency.document_weight, 0.0);
    assert_eq!(neg_zero.id(), default.id());

    let half = held_with("document_weight = 0.0", "document_weight = 0.5");
    assert_eq!(half.frequency.document_weight, 0.5);
    assert!(half.uses_word_shape_document());
    assert!(half.uses_document());
    assert_ne!(half.id(), default.id());

    let one = held_with("document_weight = 0.0", "document_weight = 1.0");
    assert_eq!(one.frequency.document_weight, 1.0);
    assert!(one.uses_word_shape_document());
    assert!(one.uses_document());

    for bad in ["-0.1", "1.1", "nan", "inf", "\"high\""] {
        let message =
            refused(&DEFAULT.replace("document_weight = 0.0", &format!("document_weight = {bad}")));
        assert!(
            message.contains("document_weight") || message.contains("decimal"),
            "bad={bad}: {message}"
        );
    }
}

#[test]
fn surface_word_weights_parse_as_zero_when_omitted_and_reject_invalid_values() {
    let default = SuggestWeights::default_weights();
    let zeroed = SuggestWeights::from_text(
        &DEFAULT
            .replace("attested_word_weight = 0.662", "attested_word_weight = 0.0")
            .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0"),
    )
    .unwrap();
    let without_surface: String = DEFAULT
        .lines()
        .filter(|l| {
            !l.starts_with("attested_word_weight = ")
                && !l.starts_with("doc_word_weight = ")
                && !l.starts_with("doc_recency_weight = ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let omitted = SuggestWeights::from_text(&without_surface).unwrap();
    assert_eq!(omitted.frequency.attested_word_weight, 0.0);
    assert_eq!(omitted.frequency.doc_word_weight, 0.0);
    assert_eq!(omitted.frequency.doc_recency_weight, 0.0);
    assert_eq!(omitted.id(), zeroed.id());
    assert_ne!(omitted.id(), default.id());

    for (key, shipped) in [
        ("attested_word_weight", "0.662"),
        ("doc_word_weight", "0.032"),
        ("doc_recency_weight", "0.0"),
    ] {
        let from = format!("{key} = {shipped}");
        let neg_zero = held_with(&from, &format!("{key} = -0.0"));
        let pos_zero = held_with(&from, &format!("{key} = 0.0"));
        assert_eq!(neg_zero.id(), pos_zero.id(), "{key} -0.0");

        let positive = held_with(&from, &format!("{key} = 0.25"));
        assert_ne!(positive.id(), default.id(), "{key} positive changes id");
        assert_ne!(
            positive.id(),
            pos_zero.id(),
            "{key} positive differs from 0"
        );
        match key {
            "attested_word_weight" => assert_eq!(positive.frequency.attested_word_weight, 0.25),
            "doc_word_weight" => assert_eq!(positive.frequency.doc_word_weight, 0.25),
            _ => assert_eq!(positive.frequency.doc_recency_weight, 0.25),
        }

        for bad in ["-0.1", "101.0", "nan", "inf", "\"high\""] {
            let message = refused(&DEFAULT.replace(&from, &format!("{key} = {bad}")));
            assert!(
                message.contains(key) || message.contains("decimal"),
                "{key} bad={bad}: {message}"
            );
        }
    }
}

#[test]
fn document_signal_predicates_distinguish_word_shape_and_surface_word_counts() {
    use super::Weights;

    let default = SuggestWeights::default_weights();
    assert!(!default.uses_word_shape_document());
    assert!(default.uses_doc_word_counts());
    assert!(default.uses_document());
    assert!(!Weights::Shipped.any_uses_word_shape_document());
    assert!(Weights::Shipped.any_uses_doc_word_counts());
    assert!(Weights::Shipped.any_uses_document());

    let shape_only = SuggestWeights::from_text(
        &DEFAULT
            .replace("document_weight = 0.0", "document_weight = 0.5")
            .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0"),
    )
    .unwrap();
    assert!(shape_only.uses_word_shape_document());
    assert!(!shape_only.uses_doc_word_counts());
    assert!(shape_only.uses_document());
    let shape_w = Weights::Host(Arc::new(shape_only));
    assert!(shape_w.any_uses_word_shape_document());
    assert!(!shape_w.any_uses_doc_word_counts());
    assert!(shape_w.any_uses_document());

    let wc_only = held_with("doc_word_weight = 0.032", "doc_word_weight = 0.2");
    assert!(!wc_only.uses_word_shape_document());
    assert!(wc_only.uses_doc_word_counts());
    assert!(wc_only.uses_document());
    let wc_w = Weights::Host(Arc::new(wc_only));
    assert!(!wc_w.any_uses_word_shape_document());
    assert!(wc_w.any_uses_doc_word_counts());
    assert!(wc_w.any_uses_document());

    let both = SuggestWeights::from_text(
        &DEFAULT
            .replace("document_weight = 0.0", "document_weight = 0.5")
            .replace("doc_word_weight = 0.032", "doc_word_weight = 0.2"),
    )
    .unwrap();
    assert!(both.uses_word_shape_document());
    assert!(both.uses_doc_word_counts());
    assert!(!both.uses_doc_recency());
    assert!(both.uses_document());

    let recency_only = SuggestWeights::from_text(
        &DEFAULT
            .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0")
            .replace("doc_recency_weight = 0.0", "doc_recency_weight = 0.5"),
    )
    .unwrap();
    assert!(!recency_only.uses_word_shape_document());
    assert!(!recency_only.uses_doc_word_counts());
    assert!(recency_only.uses_doc_recency());
    assert!(recency_only.uses_document());
    let rec_w = Weights::Host(Arc::new(recency_only));
    assert!(!rec_w.any_uses_doc_word_counts());
    assert!(rec_w.any_uses_doc_recency());
    assert!(rec_w.any_uses_document());
    assert!(!Weights::Shipped.any_uses_doc_recency());
}

#[test]
fn optional_morphlm_section_parses_validates_normalizes_and_hashes() {
    let default = SuggestWeights::default_weights();
    assert_eq!(default.lm_units_per_nat(), 0.0);
    #[cfg(feature = "morphlm")]
    assert_eq!(
        default.morphlm_scoring_config(),
        crate::ranking::MorphLmScoringConfig::default()
    );

    // Empty [morphlm] table preserves defaults and identity.
    let empty_sec = SuggestWeights::from_text(&format!("{DEFAULT}\n[morphlm]\n")).unwrap();
    assert_eq!(empty_sec.id(), default.id());

    // Partial [morphlm] fills omitted fields with defaults.
    let partial = SuggestWeights::from_text(&format!(
        "{DEFAULT}\n[morphlm]\nlm_units_per_nat = 30.0\ntemperature = 2.0\n"
    ))
    .unwrap();
    assert_eq!(partial.lm_units_per_nat(), 30.0);
    assert_eq!(partial.morphlm.affix_weight, 0.0);
    assert_eq!(partial.morphlm.bayes_lift_alpha, 0.0);
    assert_eq!(partial.morphlm.entropy_gate_strength, 0.0);
    assert_eq!(partial.morphlm.temperature, 2.0);
    assert_ne!(partial.id(), default.id());

    // Full [morphlm] maps identically to morphlm_scoring_config().
    let full_text = format!(
        "{DEFAULT}\n[morphlm]\nlm_units_per_nat = 25.0\naffix_weight = 1.5\nbayes_lift_alpha = 0.4\nentropy_gate_strength = 0.8\ntemperature = 1.25\n"
    );
    let full = SuggestWeights::from_text(&full_text).unwrap();
    assert_eq!(full.lm_units_per_nat(), 25.0);
    #[cfg(feature = "morphlm")]
    assert_eq!(
        full.morphlm_scoring_config(),
        crate::ranking::MorphLmScoringConfig {
            affix_weight: 1.5,
            bayes_lift_alpha: 0.4,
            entropy_gate_strength: 0.8,
            temperature: 1.25,
        }
    );

    // Each field individually changes id() and -0.0 normalizes to 0.0.
    let neg_zero = SuggestWeights::from_text(&format!(
        "{DEFAULT}\n[morphlm]\nlm_units_per_nat = -0.0\naffix_weight = -0.0\nbayes_lift_alpha = -0.0\nentropy_gate_strength = -0.0\ntemperature = 1.0\n"
    ))
    .unwrap();
    assert_eq!(neg_zero.id(), default.id());
    for (k, v) in [
        ("lm_units_per_nat", "1.0"),
        ("affix_weight", "0.1"),
        ("bayes_lift_alpha", "0.1"),
        ("entropy_gate_strength", "0.1"),
        ("temperature", "1.5"),
    ] {
        let varied =
            SuggestWeights::from_text(&format!("{DEFAULT}\n[morphlm]\n{k} = {v}\n")).unwrap();
        assert_ne!(varied.id(), default.id(), "{k} must affect id()");
    }

    // Unknown key in [morphlm] is refused.
    let unk = refused(&format!("{DEFAULT}\n[morphlm]\nbogus = 1.0\n"));
    assert!(unk.contains("bogus"), "{unk}");

    // Out-of-range, NaN, Inf, and degenerate temperature values are refused.
    for (k, bad) in [
        ("lm_units_per_nat", "-0.1"),
        ("lm_units_per_nat", "1000.1"),
        ("lm_units_per_nat", "nan"),
        ("lm_units_per_nat", "inf"),
        ("affix_weight", "-0.1"),
        ("affix_weight", "nan"),
        ("affix_weight", "inf"),
        ("bayes_lift_alpha", "-0.01"),
        ("bayes_lift_alpha", "1.01"),
        ("bayes_lift_alpha", "nan"),
        ("entropy_gate_strength", "-0.01"),
        ("entropy_gate_strength", "1.01"),
        ("entropy_gate_strength", "inf"),
        ("temperature", "0.0"),
        ("temperature", "-1.0"),
        ("temperature", "nan"),
        ("temperature", "inf"),
        ("temperature", "1e-320"),
    ] {
        let msg = refused(&format!("{DEFAULT}\n[morphlm]\n{k} = {bad}\n"));
        assert!(
            msg.contains(k) || msg.contains("decimal"),
            "{k}={bad}: {msg}"
        );
    }
}
