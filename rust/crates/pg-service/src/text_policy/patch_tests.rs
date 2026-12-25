use super::*;

fn rule(id: &str, from: &str, to: &str, note: Option<&str>) -> EquivalenceRule {
    EquivalenceRule {
        id: id.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        note: note.map(str::to_string),
    }
}

fn round_trip_delta(patched: &PatchedTextPolicy) -> TextPolicyDelta {
    let text = patched.text.as_deref().expect("expected patched text");
    TextPolicyDelta::from_text(text).expect("patched document must re-parse cleanly")
}

#[test]
fn toggles_all_eleven_non_word_rules_and_all_caps_min_len() {
    let mut doc = None;
    let mut edits = Vec::new();
    for key in NonWordRuleKey::ALL {
        edits.push(TextPolicyEdit::SetNonWordRule {
            key,
            value: Some(true),
        });
    }
    edits.push(TextPolicyEdit::SetAllCapsMinLen { value: Some(4) });

    let created = patch_text_policy(doc.as_deref(), Some("sw-KE"), &edits).unwrap();
    assert!(!created.removed);
    assert!(created.document_changed);
    let parsed = round_trip_delta(&created);
    assert_eq!(parsed.language.as_deref(), Some("sw-KE"));
    for key in NonWordRuleKey::ALL {
        assert_eq!(key.get(&parsed.non_word_rules), Some(true), "{key:?}");
    }
    assert_eq!(parsed.non_word_rules.all_caps_min_len, Some(4));

    doc = created.text;
    let toggled = patch_text_policy(
        doc.as_deref(),
        None,
        &[
            TextPolicyEdit::SetNonWordRule {
                key: NonWordRuleKey::Urls,
                value: Some(false),
            },
            TextPolicyEdit::SetNonWordRule {
                key: NonWordRuleKey::NoLetter,
                value: None,
            },
            TextPolicyEdit::SetAllCapsMinLen { value: Some(2) },
        ],
    )
    .unwrap();
    let parsed = round_trip_delta(&toggled);
    assert_eq!(parsed.non_word_rules.urls, Some(false));
    assert_eq!(parsed.non_word_rules.no_letter, None);
    assert_eq!(parsed.non_word_rules.emails, Some(true));
    assert_eq!(parsed.non_word_rules.all_caps_min_len, Some(2));

    // Unsetting every rule makes the document bare -> removed: true.
    let mut clear_edits: Vec<TextPolicyEdit> = NonWordRuleKey::ALL
        .into_iter()
        .map(|key| TextPolicyEdit::SetNonWordRule { key, value: None })
        .collect();
    clear_edits.push(TextPolicyEdit::SetAllCapsMinLen { value: None });
    let cleared = patch_text_policy(toggled.text.as_deref(), None, &clear_edits).unwrap();
    assert!(cleared.removed);
    assert!(cleared.text.is_none());
    assert!(cleared.document_changed);
}

#[test]
fn rejects_zero_all_caps_min_len_and_invalid_edits() {
    let err = patch_text_policy(
        None,
        Some("en"),
        &[TextPolicyEdit::SetAllCapsMinLen { value: Some(0) }],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert!(err.message.contains("all_caps_min_len"), "{}", err.message);

    let err = patch_text_policy(
        None,
        Some("en"),
        &[TextPolicyEdit::ListAdd {
            list: PolicyListField::Joiners,
            value: "--".to_string(),
        }],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    let err = patch_text_policy(
        None,
        Some("en"),
        &[TextPolicyEdit::ListAdd {
            list: PolicyListField::ContactLanguages,
            value: "en fr".to_string(),
        }],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    let err = patch_text_policy(None, Some("en"), &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    let err = patch_text_policy(
        Some("format = \"pangloss-text-policy/v1\"\nlanguage = \"en\"\n"),
        Some("fr"),
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Urls,
            value: Some(true),
        }],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
}

#[test]
fn rejects_invalid_toml_with_line_and_column() {
    let bad = "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = [oops\n";
    let err = patch_text_policy(
        Some(bad),
        None,
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Emails,
            value: Some(true),
        }],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(3));
    assert!(err.fields.get("column").and_then(|v| v.as_u64()).is_some());
}

#[test]
fn preserves_comments_crlf_bom_and_unedited_fields() {
    let raw = "\u{feff}# Top comment\r\n\
format = \"pangloss-text-policy/v1\"\r\n\
language = \"tr-TR\"\r\n\
\r\n\
[pack]\r\n\
url = \"https://example.org/policy.toml\"\r\n\
\r\n\
[normalization]\r\n\
unicode = \"none\"\r\n\
case_policy = \"title-case\"\r\n\
case_locale = \"tr\"\r\n\
\r\n\
[non_word_rules]\r\n\
# Keep this note\r\n\
urls = true # inline comment stays\r\n\
emails = false\r\n";

    let patched = patch_text_policy(
        Some(raw),
        Some("TR-tr"),
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Urls,
            value: Some(false),
        }],
    )
    .unwrap();
    let out = patched.text.as_deref().unwrap();
    assert!(patched.document_changed);
    assert!(out.starts_with('\u{feff}'));
    assert!(out.contains("# Top comment\r\n"));
    assert!(out.contains("# Keep this note\r\n"));
    assert!(out.contains("urls = false # inline comment stays\r\n"));
    assert!(out.contains("emails = false\r\n"));
    assert!(!out.replace("\r\n", "").contains('\n'));

    let before = TextPolicyDelta::from_text(raw).unwrap();
    let after = round_trip_delta(&patched);
    assert_eq!(after.pack_url, before.pack_url);
    assert_eq!(after.unicode, before.unicode);
    assert_eq!(after.case_policy, before.case_policy);
    assert_eq!(after.case_locale, before.case_locale);
    assert_eq!(after.non_word_rules.urls, Some(false));
    assert_eq!(after.non_word_rules.emails, Some(false));
}

#[test]
fn handles_dotted_keys_inline_tables_and_quoted_keys() {
    // Dotted keys: inserting sibling stays dotted (never illegally reopens [non_word_rules]).
    let dotted = "format = \"pangloss-text-policy/v1\"\n\
non_word_rules.urls = true # dotted comment\n\
segmentation.joiners.add = [\"'\"]\n";
    let patched = patch_text_policy(
        Some(dotted),
        None,
        &[
            TextPolicyEdit::SetNonWordRule {
                key: NonWordRuleKey::Emails,
                value: Some(true),
            },
            TextPolicyEdit::ListAdd {
                list: PolicyListField::Joiners,
                value: "-".to_string(),
            },
            TextPolicyEdit::ListRemove {
                list: PolicyListField::ContactLanguages,
                value: "en".to_string(),
            },
        ],
    )
    .unwrap();
    let out = patched.text.as_deref().unwrap();
    assert!(out.contains("non_word_rules.urls = true # dotted comment\n"));
    assert!(out.contains("non_word_rules.emails = true\n"));
    assert!(!out.contains("[non_word_rules]"));
    let parsed = round_trip_delta(&patched);
    assert_eq!(parsed.non_word_rules.urls, Some(true));
    assert_eq!(parsed.non_word_rules.emails, Some(true));
    assert_eq!(
        parsed.joiners,
        Some(ListDelta::Modify {
            add: vec!["'".into(), "-".into()],
            remove: vec![],
        })
    );
    assert_eq!(
        parsed.contact_languages,
        Some(ListDelta::Modify {
            add: vec![],
            remove: vec!["en".into()],
        })
    );

    // Inline delta tables and quoted keys supported by TextPolicyDelta::from_text.
    let inline = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[non_word_rules]\n\
\"urls\" = true\n\
'emails' = false\n\
[segmentation]\n\
joiners = { add = [\"'\"], remove = [\"-\"] }\n\
strippable_edge_chars = [\"-\"]\n\
[contact_languages]\n\
ordered = { replace = [\"en\", \"fr\"] }\n\
[normalization]\n\
equivalences = { add = [{ id = \"g\", from = \"\\u02BC\", to = \"'\" }] }\n";
    let patched = patch_text_policy(
        Some(inline),
        None,
        &[
            TextPolicyEdit::SetNonWordRule {
                key: NonWordRuleKey::Urls,
                value: Some(false),
            },
            TextPolicyEdit::SetNonWordRule {
                key: NonWordRuleKey::Emails,
                value: None,
            },
            TextPolicyEdit::ListAdd {
                list: PolicyListField::Joiners,
                value: "-".to_string(),
            },
            TextPolicyEdit::ListReset {
                list: PolicyListField::ContactLanguages,
            },
            TextPolicyEdit::EquivalenceRemove {
                id: "g".to_string(),
            },
        ],
    )
    .unwrap();
    let out = patched.text.as_deref().unwrap();
    assert!(out.contains("\"urls\" = false"), "{out}");
    let parsed = round_trip_delta(&patched);
    assert_eq!(parsed.non_word_rules.urls, Some(false));
    assert_eq!(parsed.non_word_rules.emails, None);
    assert_eq!(
        parsed.joiners,
        Some(ListDelta::Modify {
            add: vec!["'".into()],
            remove: vec![],
        })
    );
    assert_eq!(parsed.contact_languages, None);
    assert_eq!(parsed.equivalences, None);
    assert_eq!(
        parsed.strippable_edge_chars,
        Some(ListDelta::Replace(vec!["-".into()]))
    );

    // Inline top-level section table rejected by PanGloss parser surfaces bad_request with line/column.
    let bad_inline = "format = \"pangloss-text-policy/v1\"\nnon_word_rules = { urls = true }\n";
    let err = patch_text_policy(
        Some(bad_inline),
        None,
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Urls,
            value: Some(false),
        }],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert!(err.fields.get("line").is_some());
    assert!(err.fields.get("column").is_some());

    // Removing the last key inside a quoted-header table removes the table cleanly -> bare.
    let quoted = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[\"non_word_rules\"]\n\
\"urls\" = true\n";
    let cleared = patch_text_policy(
        Some(quoted),
        None,
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Urls,
            value: None,
        }],
    )
    .unwrap();
    assert!(cleared.removed);
    assert!(cleared.document_changed);
}

#[test]
fn string_lists_add_remove_replace_empty_replace_and_reset() {
    let base = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
\n\
[contact_languages]\n\
ordered = [\"fr\", \"en\"]\n";

    // Order-preserving add and replace (including reordering).
    let added = patch_text_policy(
        Some(base),
        None,
        &[TextPolicyEdit::ListAdd {
            list: PolicyListField::ContactLanguages,
            value: "es".to_string(),
        }],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&added).contact_languages,
        Some(ListDelta::Replace(vec![
            "fr".into(),
            "en".into(),
            "es".into()
        ]))
    );

    let reordered = patch_text_policy(
        added.text.as_deref(),
        None,
        &[TextPolicyEdit::ListReplace {
            list: PolicyListField::ContactLanguages,
            values: vec!["es".into(), "en".into()],
        }],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&reordered).contact_languages,
        Some(ListDelta::Replace(vec!["es".into(), "en".into()]))
    );

    // Empty full replace stays present (NOT bare!) so lower layers cannot leak back.
    let emptied = patch_text_policy(
        reordered.text.as_deref(),
        None,
        &[TextPolicyEdit::ListReplace {
            list: PolicyListField::ContactLanguages,
            values: vec![],
        }],
    )
    .unwrap();
    assert!(!emptied.removed);
    assert_eq!(
        round_trip_delta(&emptied).contact_languages,
        Some(ListDelta::Replace(vec![]))
    );

    // Reset clears the override completely -> bare.
    let reset = patch_text_policy(
        emptied.text.as_deref(),
        None,
        &[TextPolicyEdit::ListReset {
            list: PolicyListField::ContactLanguages,
        }],
    )
    .unwrap();
    assert!(reset.removed);

    // Sparse delta cancellation (add + remove cancels out cleanly).
    let sparse = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[segmentation.joiners]\n\
remove = [\"'\"]\n";
    let cancelled = patch_text_policy(
        Some(sparse),
        None,
        &[TextPolicyEdit::ListAdd {
            list: PolicyListField::Joiners,
            value: "'".to_string(),
        }],
    )
    .unwrap();
    assert!(cancelled.removed);
    assert!(cancelled.document_changed);
}

#[test]
fn equivalences_array_tables_inline_array_sparse_and_empty_full_list_invariant() {
    // [[normalization.equivalences]]: update in place, add, remove down to empty -> equivalences = [].
    let tables = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
\n\
[[normalization.equivalences]]\n\
# keep internal comment\n\
id = \"glottal\"\n\
from = \"\\u02BC\"\n\
to = \"'\"\n\
\n\
# comment attached to next header\n\
[non_word_rules]\n\
urls = true\n";
    let updated = patch_text_policy(
        Some(tables),
        None,
        &[
            TextPolicyEdit::EquivalenceUpdate {
                rule: rule("glottal", "\u{02BC}", "'", Some("saltillo")),
            },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("dash", "\u{2013}", "-", None),
            },
        ],
    )
    .unwrap();
    let out = updated.text.as_deref().unwrap();
    assert!(out.contains("# keep internal comment\n"));
    assert!(out.contains("# comment attached to next header\n"));
    assert_eq!(
        round_trip_delta(&updated).equivalences,
        Some(EquivalencesDelta::Replace(vec![
            rule("glottal", "\u{02BC}", "'", Some("saltillo")),
            rule("dash", "\u{2013}", "-", None),
        ]))
    );

    // Removing the last rule MUST emit `equivalences = []` (never delete key or leak Layer 2).
    let emptied = patch_text_policy(
        updated.text.as_deref(),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove {
                id: "glottal".to_string(),
            },
            TextPolicyEdit::EquivalenceRemove {
                id: "dash".to_string(),
            },
        ],
    )
    .unwrap();
    let out = emptied.text.as_deref().unwrap();
    assert!(!emptied.removed);
    assert!(out.contains("equivalences = []"), "{out}");
    assert!(out.contains("# comment attached to next header\n"), "{out}");
    assert_eq!(
        round_trip_delta(&emptied).equivalences,
        Some(EquivalencesDelta::Replace(vec![]))
    );

    // Reset removes equivalences while keeping [non_word_rules].
    let reset = patch_text_policy(
        emptied.text.as_deref(),
        None,
        &[TextPolicyEdit::EquivalenceReset],
    )
    .unwrap();
    assert!(!reset.removed);
    let parsed = round_trip_delta(&reset);
    assert_eq!(parsed.equivalences, None);
    assert_eq!(parsed.non_word_rules.urls, Some(true));

    // Inline full array with multiline comments and trailing comma.
    let inline_arr = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[normalization]\n\
equivalences = [\n\
  # first rule note\n\
  { id = \"a\", from = \"x\", to = \"y\", note = \"old\" },\n\
  { id = \"b\", from = \"p\", to = \"q\" }\n\
]\n";
    let patched_arr = patch_text_policy(
        Some(inline_arr),
        None,
        &[
            TextPolicyEdit::EquivalenceUpdate {
                rule: rule("a", "x", "z", None),
            },
            TextPolicyEdit::EquivalenceRemove {
                id: "b".to_string(),
            },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("c", "m", "n", Some("new\nline")),
            },
        ],
    )
    .unwrap();
    let out = patched_arr.text.as_deref().unwrap();
    assert!(out.contains("# first rule note\n"));
    assert_eq!(
        round_trip_delta(&patched_arr).equivalences,
        Some(EquivalencesDelta::Replace(vec![
            rule("a", "x", "z", None),
            rule("c", "m", "n", Some("new\nline")),
        ]))
    );

    // Sparse delta replace/add/remove + atomic remove-then-add swap of same id.
    let sparse_eq = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[normalization.equivalences]\n\
add = [\n\
  { id = \"a\", from = \"x\", to = \"y\" },\n\
]\n";
    let swapped = patch_text_policy(
        Some(sparse_eq),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove {
                id: "a".to_string(),
            },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("a", "x", "w", None),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&swapped).equivalences,
        Some(EquivalencesDelta::Modify {
            add: vec![rule("a", "x", "w", None)],
            remove: vec![],
        })
    );

    // Duplicate id/from refusal.
    let dup = patch_text_policy(
        Some(sparse_eq),
        None,
        &[TextPolicyEdit::EquivalenceAdd {
            rule: rule("a", "z", "w", None),
        }],
    )
    .unwrap_err();
    assert_eq!(dup.code, ErrorCode::BadRequest);
    assert!(dup.message.contains("duplicate equivalence id"));
}

#[test]
fn handles_sub_array_table_add_and_replace_plus_comments_prevent_bare_removal() {
    let sub_add = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
\n\
[[normalization.equivalences.add]]\n\
id = \"a\"\n\
from = \"x\"\n\
to = \"y\"\n";
    let updated = patch_text_policy(
        Some(sub_add),
        None,
        &[TextPolicyEdit::EquivalenceUpdate {
            rule: rule("layer2", "k", "g", Some("override")),
        }],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&updated).equivalences,
        Some(EquivalencesDelta::Modify {
            add: vec![
                rule("a", "x", "y", None),
                rule("layer2", "k", "g", Some("override")),
            ],
            remove: vec!["layer2".into()],
        })
    );

    let sub_rep = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
\n\
[[normalization.equivalences.replace]]\n\
id = \"only\"\n\
from = \"x\"\n\
to = \"y\"\n";
    let emptied = patch_text_policy(
        Some(sub_rep),
        None,
        &[TextPolicyEdit::EquivalenceRemove {
            id: "only".to_string(),
        }],
    )
    .unwrap();
    assert!(!emptied.removed);
    assert_eq!(
        round_trip_delta(&emptied).equivalences,
        Some(EquivalencesDelta::Replace(vec![]))
    );

    // A comment keeps an otherwise bare file from being flagged removed.
    let commented = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
\n\
# User note stays\n\
[non_word_rules]\n\
urls = true\n";
    let cleared = patch_text_policy(
        Some(commented),
        None,
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Urls,
            value: None,
        }],
    )
    .unwrap();
    assert!(!cleared.removed);
    assert!(cleared.document_changed);
    assert!(cleared
        .text
        .as_deref()
        .unwrap()
        .contains("# User note stays\n"));
}

#[test]
fn handles_next_line_commas_and_multiline_strings_without_panicking() {
    let tricky = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[segmentation]\n\
joiners = [\n\
  \"'\" # apostrophe\n\
  ,\n\
  \"-\"\n\
]\n\
[[normalization.equivalences]]\n\
id = \"ml\"\n\
from = \"\"\"\n\
a\"\"\"\n\
to = \"b\"\n\
note = \"\"\"\n\
line 1\n\
line 2\"\"\"\n";
    let patched = patch_text_policy(
        Some(tricky),
        None,
        &[
            TextPolicyEdit::ListRemove {
                list: PolicyListField::Joiners,
                value: "'".to_string(),
            },
            TextPolicyEdit::EquivalenceUpdate {
                rule: rule("ml", "a", "c", Some("line 1\nline 2")),
            },
        ],
    )
    .unwrap();
    let out = patched.text.as_deref().unwrap();
    assert!(out.contains("# apostrophe"));
    let parsed = round_trip_delta(&patched);
    assert_eq!(parsed.joiners, Some(ListDelta::Replace(vec!["-".into()])));
    assert_eq!(
        parsed.equivalences,
        Some(EquivalencesDelta::Replace(vec![rule(
            "ml",
            "a",
            "c",
            Some("line 1\nline 2"),
        )]))
    );
}

#[test]
fn single_line_inline_equivalences_mixed_batches_never_overlap() {
    let single = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[normalization]\n\
equivalences = [{ id = \"a\", from = \"x\", to = \"y\" }, { id = \"b\", from = \"p\", to = \"q\" }]\n";

    // (a) remove + update
    let rem_upd = patch_text_policy(
        Some(single),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove { id: "b".into() },
            TextPolicyEdit::EquivalenceUpdate {
                rule: rule("a", "x", "z", Some("updated")),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&rem_upd).equivalences,
        Some(EquivalencesDelta::Replace(vec![rule(
            "a",
            "x",
            "z",
            Some("updated"),
        )]))
    );

    // (b) remove + add
    let rem_add = patch_text_policy(
        Some(single),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove { id: "b".into() },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("c", "m", "n", None),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&rem_add).equivalences,
        Some(EquivalencesDelta::Replace(vec![
            rule("a", "x", "y", None),
            rule("c", "m", "n", None),
        ]))
    );

    // (c) remove all + add
    let rem_all_add = patch_text_policy(
        Some(single),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove { id: "a".into() },
            TextPolicyEdit::EquivalenceRemove { id: "b".into() },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("c", "m", "n", None),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&rem_all_add).equivalences,
        Some(EquivalencesDelta::Replace(vec![rule("c", "m", "n", None)]))
    );

    // Also test sparse single-line add = [...] remove+update+add.
    let sparse_single = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[normalization.equivalences]\n\
add = [{ id = \"a\", from = \"x\", to = \"y\" }, { id = \"b\", from = \"p\", to = \"q\" }]\n";
    let sparse_patched = patch_text_policy(
        Some(sparse_single),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove { id: "b".into() },
            TextPolicyEdit::EquivalenceUpdate {
                rule: rule("a", "x", "w", None),
            },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("c", "m", "n", None),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&sparse_patched).equivalences,
        Some(EquivalencesDelta::Modify {
            add: vec![rule("a", "x", "w", None), rule("c", "m", "n", None)],
            remove: vec![],
        })
    );
}

#[test]
fn multiline_tail_append_after_same_line_removal_restores_comma() {
    let joiners = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[segmentation]\n\
joiners = [\n\
  \"'\", \"-\"\n\
]\n";
    let patched_j = patch_text_policy(
        Some(joiners),
        None,
        &[
            TextPolicyEdit::ListRemove {
                list: PolicyListField::Joiners,
                value: "-".into(),
            },
            TextPolicyEdit::ListAdd {
                list: PolicyListField::Joiners,
                value: "_".into(),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&patched_j).joiners,
        Some(ListDelta::Replace(vec!["'".into(), "_".into()]))
    );

    let equivs = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[normalization]\n\
equivalences = [\n\
  { id = \"a\", from = \"x\", to = \"y\" }, { id = \"b\", from = \"p\", to = \"q\" }\n\
]\n";
    let patched_e = patch_text_policy(
        Some(equivs),
        None,
        &[
            TextPolicyEdit::EquivalenceRemove { id: "b".into() },
            TextPolicyEdit::EquivalenceAdd {
                rule: rule("c", "m", "n", None),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        round_trip_delta(&patched_e).equivalences,
        Some(EquivalencesDelta::Replace(vec![
            rule("a", "x", "y", None),
            rule("c", "m", "n", None),
        ]))
    );
}

#[test]
fn preserves_header_inline_comment_and_cleans_trailing_comma_after_comment() {
    // [non_word_rules] # note must stay and prevent bare removed: true.
    let header_note = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[non_word_rules] # user note about rules\n\
urls = true\n";
    let cleared = patch_text_policy(
        Some(header_note),
        None,
        &[TextPolicyEdit::SetNonWordRule {
            key: NonWordRuleKey::Urls,
            value: None,
        }],
    )
    .unwrap();
    assert!(!cleared.removed);
    assert!(cleared.document_changed);
    let out = cleared.text.as_deref().unwrap();
    assert!(
        out.contains("[non_word_rules] # user note about rules"),
        "{out}"
    );
    assert_eq!(round_trip_delta(&cleared).non_word_rules.urls, None);

    // Removing `note` when preceded by a comment and followed by a trailing comma.
    let comment_comma = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[normalization]\n\
equivalences = [{ id = \"a\", from = \"x\", to = \"y\", # keep\n\
  note = \"old\", }]\n";
    let updated = patch_text_policy(
        Some(comment_comma),
        None,
        &[TextPolicyEdit::EquivalenceUpdate {
            rule: rule("a", "x", "y", None),
        }],
    )
    .unwrap();
    let out = updated.text.as_deref().unwrap();
    assert!(out.contains("# keep"), "{out}");
    assert_eq!(
        round_trip_delta(&updated).equivalences,
        Some(EquivalencesDelta::Replace(vec![rule("a", "x", "y", None,)]))
    );

    // Inline comment on `[[normalization.equivalences]] # note` is preserved on remove/reset.
    let arr_header_note = "format = \"pangloss-text-policy/v1\"\n\
language = \"en\"\n\
[[normalization.equivalences]] # rule header note\n\
id = \"a\"\n\
from = \"x\"\n\
to = \"y\"\n";
    let reset_eq = patch_text_policy(
        Some(arr_header_note),
        None,
        &[TextPolicyEdit::EquivalenceReset],
    )
    .unwrap();
    assert!(!reset_eq.removed);
    assert!(reset_eq
        .text
        .as_deref()
        .unwrap()
        .contains("# rule header note"));
    assert_eq!(round_trip_delta(&reset_eq).equivalences, None);
}
