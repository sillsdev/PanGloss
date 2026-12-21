use super::*;

fn all_enabled() -> NonWordRules {
    NonWordRules {
        no_letter: true,
        urls: true,
        emails: true,
        mentions: true,
        hashtags: true,
        paths_and_dates: true,
        all_caps: true,
        camel_case: true,
        snake_case: true,
        digit_mixed: true,
        emoji_mixed: true,
        all_caps_min_len: 2,
    }
}

fn only(f: impl FnOnce(&mut NonWordRules)) -> NonWordRules {
    let mut r = NonWordRules::default();
    f(&mut r);
    r
}

#[test]
fn default_all_off_returns_none_for_every_non_word_kind() {
    let rules = NonWordRules::default();
    assert!(!rules.any_enabled());
    for token in [
        "123",
        "https://example.com",
        "ana@example.com",
        "@kaka",
        "#kaka",
        "2026-12-18",
        "/var/log/a",
        "kaka\u{1f600}",
        "kaka1",
        "foo_bar",
        "fooBar",
        "NATO",
    ] {
        assert_eq!(match_non_word(token, &rules), None, "token={token:?}");
    }
}

#[test]
fn built_in_defaults_and_validation() {
    let defaults = NonWordRules::built_in_defaults();
    assert!(defaults.no_letter);
    assert!(defaults.urls);
    assert!(defaults.emails);
    assert!(defaults.emoji_mixed);
    assert!(!defaults.mentions);
    assert!(!defaults.hashtags);
    assert!(!defaults.paths_and_dates);
    assert!(!defaults.all_caps);
    assert!(!defaults.camel_case);
    assert!(!defaults.snake_case);
    assert!(!defaults.digit_mixed);
    assert_eq!(defaults.all_caps_min_len, 2);
    assert!(defaults.any_enabled());
    assert!(defaults.validate().is_ok());

    let bad = NonWordRules {
        all_caps_min_len: 0,
        ..NonWordRules::default()
    };
    assert!(bad.validate().is_err());
}

#[test]
fn serde_defaults_unknown_fields_and_wire_ids() {
    let empty: NonWordRules = serde_json::from_str("{}").expect("empty object uses default");
    assert_eq!(empty, NonWordRules::default());

    let partial: NonWordRules =
        serde_json::from_str(r#"{"urls":true,"allCapsMinLen":3}"#).expect("partial");
    assert!(partial.urls);
    assert!(!partial.emails);
    assert_eq!(partial.all_caps_min_len, 3);

    let serialized = serde_json::to_value(NonWordRules::default()).expect("serialize rules");
    let obj = serialized.as_object().expect("rules object");
    for expected in [
        "noLetter",
        "urls",
        "emails",
        "mentions",
        "hashtags",
        "pathsAndDates",
        "allCaps",
        "camelCase",
        "snakeCase",
        "digitMixed",
        "emojiMixed",
        "allCapsMinLen",
    ] {
        assert!(
            obj.contains_key(expected),
            "missing camelCase key {expected}"
        );
    }
    assert!(
        obj.keys().all(|k| !k.contains('_')),
        "camelCase only: {:?}",
        obj.keys().collect::<Vec<_>>()
    );

    let unknown = serde_json::from_str::<NonWordRules>(r#"{"bogus":true}"#);
    assert!(unknown.is_err());

    let expected_ids = [
        (NonWordRuleId::NoLetter, "policy.no-letter"),
        (NonWordRuleId::Urls, "policy.urls"),
        (NonWordRuleId::Emails, "policy.emails"),
        (NonWordRuleId::Mentions, "policy.mentions"),
        (NonWordRuleId::Hashtags, "policy.hashtags"),
        (NonWordRuleId::PathsAndDates, "policy.paths-and-dates"),
        (NonWordRuleId::AllCaps, "policy.all-caps"),
        (NonWordRuleId::CamelCase, "policy.camel-case"),
        (NonWordRuleId::SnakeCase, "policy.snake-case"),
        (NonWordRuleId::DigitMixed, "policy.digit-mixed"),
        (NonWordRuleId::EmojiMixed, "policy.emoji-mixed"),
    ];
    for (id, wire) in expected_ids {
        assert_eq!(id.as_str(), wire);
        let json = serde_json::to_string(&id).expect("serialize id");
        assert_eq!(json, format!("\"{wire}\""));
        let round: NonWordRuleId = serde_json::from_str(&json).expect("deserialize id");
        assert_eq!(round, id);
    }

    let hit = match_non_word("kaka2", &only(|r| r.digit_mixed = true)).expect("match");
    let v = serde_json::to_value(&hit).expect("serialize match");
    assert_eq!(v["ruleId"], "policy.digit-mixed");
    assert_eq!(v["evidence"]["charIndex"], 4);
    assert_eq!(v["evidence"]["offset"], 4);
    assert_eq!(v["evidence"]["matched"], "2");
}

#[test]
fn no_letter_excludes_combining_marks_indic_vowel_signs_and_numerals() {
    let rules = only(|r| r.no_letter = true);
    assert_eq!(match_non_word("", &rules), None);
    for non_letter in [
        "123",
        "---",
        "\u{1f44d}",
        "\u{200d}\u{200c}",
        "\u{0301}",
        "\u{0bcd}",
        "\u{0bbe}",
        "\u{093e}",
        "\u{2160}",
        "___",
    ] {
        let m = match_non_word(non_letter, &rules).expect("should match no_letter");
        assert_eq!(m.rule_id, NonWordRuleId::NoLetter, "token={non_letter:?}");
    }
    for word in [
        "kaka",
        "\u{0b95}\u{0bbe}",
        "\u{fb01}",
        "\u{02bc}kaka",
        "e\u{0301}",
    ] {
        assert_eq!(match_non_word(word, &rules), None, "token={word:?}");
    }
}

#[test]
fn modifier_letters_lm_and_lo_count_as_letters_for_no_letter() {
    let rules = only(|r| r.no_letter = true);
    // U+02BC (Lm, modifier apostrophe) and U+01C3 (Lo, click) are letters, alone or with other letters.
    for word in [
        "\u{02bc}",
        "\u{02bc}\u{02bc}",
        "\u{02bc}kaka",
        "ka\u{02bc}",
        "\u{01c3}",
        "\u{01c3}kaka",
        "ka\u{01c3}a",
    ] {
        assert_eq!(match_non_word(word, &rules), None, "token={word:?}");
    }
}

#[test]
fn urls_matches_schemes_and_www_and_guards_missing_space_after_period() {
    let rules = only(|r| r.urls = true);
    for url in [
        "http://example.com",
        "HTTPS://example.com/a/b?x=1",
        "ftp://files.example.org/pack",
        "Mailto:ana@example.com",
        "www.example.org",
        "WWW.sub.example.org/path",
    ] {
        assert_eq!(
            match_non_word(url, &rules).map(|m| m.rule_id),
            Some(NonWordRuleId::Urls),
            "url={url:?}"
        );
    }
    for non_url in [
        "kaka.Taka",
        "a.b",
        "http://",
        "https://",
        "ftp://",
        "mailto:",
        "www.",
        "www.kaka",
        "www..bar",
        "www.kaka.",
        "https://a b",
    ] {
        assert_eq!(match_non_word(non_url, &rules), None, "non_url={non_url:?}");
    }
}

#[test]
fn emails_positive_and_negative_cases() {
    let rules = only(|r| r.emails = true);
    for email in [
        "ana@example.com",
        "a.b+1_c%d-e@sub.example.org",
        "ana@example.xn--p1ai",
    ] {
        assert_eq!(
            match_non_word(email, &rules).map(|m| m.rule_id),
            Some(NonWordRuleId::Emails),
            "email={email:?}"
        );
    }
    for bad in [
        "@example.com",
        "ana@localhost",
        "ana@example.c",
        "ana@example.12",
        "a@b@c.com",
        "ana@.com",
        "mailto:ana@example.com",
        "ana@xn--",
        "ana@example.xn---",
    ] {
        assert_eq!(match_non_word(bad, &rules), None, "bad={bad:?}");
    }
}

#[test]
fn mentions_and_hashtags_positive_and_negative_cases() {
    let m_rules = only(|r| r.mentions = true);
    for ok in ["@kaka", "@user_1", "@a.b-c"] {
        assert_eq!(
            match_non_word(ok, &m_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::Mentions)
        );
    }
    for no in ["@", "@.", "@__", "@-", "@kaka!", "ana@example.com"] {
        assert_eq!(match_non_word(no, &m_rules), None, "mention={no:?}");
    }

    let h_rules = only(|r| r.hashtags = true);
    for ok in ["#kaka", "#kaka_1", "#cafe\u{0301}", "#\u{0b95}\u{0bbe}"] {
        assert_eq!(
            match_non_word(ok, &h_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::Hashtags),
            "hashtag={ok:?}"
        );
    }
    for no in ["#", "#123", "#___", "#\u{0301}", "#foo-bar"] {
        assert_eq!(match_non_word(no, &h_rules), None, "hashtag={no:?}");
    }
}

#[test]
fn paths_and_dates_positive_and_guards_slash_alternatives() {
    let rules = only(|r| r.paths_and_dates = true);
    for ok in [
        "/etc/hosts",
        "./run.sh",
        "../lib",
        "~/docs",
        "C:\\Users\\ana",
        "C:/Users/ana",
        "a/b/c",
        "2026-12-18",
        "2024/02/29",
        "18.12.2026",
        "23:59:59",
        "00:00:00",
    ] {
        assert_eq!(
            match_non_word(ok, &rules).map(|m| m.rule_id),
            Some(NonWordRuleId::PathsAndDates),
            "ok={ok:?}"
        );
    }
    for no in [
        "he/she",
        "kaka/Taka",
        "/",
        "./",
        "../",
        "~/",
        "C:\\",
        "C:\\\\",
        "C:/",
        "C://",
        "//",
        "///",
        "2026-13-01",
        "2026-02-29",
        "2026-02-30",
        "2026-00-10",
        "32.01.2026",
        "24:00:00",
        "12:60:00",
        "2026-1-1",
    ] {
        assert_eq!(match_non_word(no, &rules), None, "no={no:?}");
    }
}

#[test]
fn emoji_mixed_and_digit_mixed_handle_ligatures_and_superscripts() {
    let e_rules = only(|r| r.emoji_mixed = true);
    for ok in [
        "kaka\u{1f600}",
        "\u{2600}kaka",
        "kaka\u{1f1eb}\u{1f1f7}",
        "kaka\u{231a}",
    ] {
        assert_eq!(
            match_non_word(ok, &e_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::EmojiMixed),
            "emoji={ok:?}"
        );
    }
    for no in ["\u{1f600}", "kaka", "123\u{1f600}"] {
        assert_eq!(match_non_word(no, &e_rules), None, "no={no:?}");
    }

    let d_rules = only(|r| r.digit_mixed = true);
    for ok in [
        "kaka1",
        "kaka\u{2070}",
        "kaka\u{00b9}",
        "\u{fb01}1",
        "\u{fb01}\u{2070}",
    ] {
        assert_eq!(
            match_non_word(ok, &d_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::DigitMixed),
            "digit={ok:?}"
        );
    }
    for no in ["123", "\u{2070}", "kaka", "\u{fb01}"] {
        assert_eq!(match_non_word(no, &d_rules), None, "no={no:?}");
    }
}

#[test]
fn snake_case_camel_case_and_all_caps_respect_caseless_and_titlecase_scripts() {
    let s_rules = only(|r| r.snake_case = true);
    for ok in ["foo_bar", "a_1", "cafe\u{0301}_bar"] {
        assert_eq!(
            match_non_word(ok, &s_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::SnakeCase)
        );
    }
    for no in ["_foo", "foo_", "_", "foo__bar", "\u{0301}_bar"] {
        assert_eq!(match_non_word(no, &s_rules), None, "snake={no:?}");
    }

    let c_rules = only(|r| r.camel_case = true);
    for ok in ["fooBar", "myHTTP", "cafe\u{0301}Bar"] {
        assert_eq!(
            match_non_word(ok, &c_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::CamelCase)
        );
    }
    for no in [
        "Kaka",
        "HTTP",
        "kaka",
        "foo1Bar",
        "\u{0b95}\u{0bbe}\u{0b95}\u{0bbe}",
    ] {
        assert_eq!(match_non_word(no, &c_rules), None, "camel={no:?}");
    }

    let a_rules = only(|r| r.all_caps = true);
    for ok in ["NATO", "HTTP", "US-ASCII"] {
        assert_eq!(
            match_non_word(ok, &a_rules).map(|m| m.rule_id),
            Some(NonWordRuleId::AllCaps)
        );
    }
    for no in [
        "I",
        "Kaka",
        "123",
        "\u{0b95}\u{0bbe}\u{0b95}\u{0bbe}",
        "\u{0643}\u{0627}\u{0643}\u{0627}",
        "\u{5b57}\u{5b57}",
        "\u{304b}\u{304b}",
    ] {
        assert_eq!(match_non_word(no, &a_rules), None, "all_caps={no:?}");
    }

    let min1 = only(|r| {
        r.all_caps = true;
        r.all_caps_min_len = 1;
    });
    assert_eq!(
        match_non_word("I", &min1).map(|m| m.rule_id),
        Some(NonWordRuleId::AllCaps)
    );
    let min0_unvalidated = only(|r| {
        r.all_caps = true;
        r.all_caps_min_len = 0;
    });
    assert_eq!(match_non_word("123", &min0_unvalidated), None);
    assert_eq!(match_non_word("\u{0b95}\u{0bbe}", &min0_unvalidated), None);
}

#[test]
fn evaluation_priority_order_is_deterministic() {
    let rules = all_enabled();
    assert_eq!(
        match_non_word("https://FOO_BAR", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::Urls)
    );
    assert_eq!(
        match_non_word("FOO_BAR@example.com", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::Emails)
    );
    assert_eq!(
        match_non_word("@FOO_BAR", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::Mentions)
    );
    assert_eq!(
        match_non_word("#FOO_BAR", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::Hashtags)
    );
    assert_eq!(
        match_non_word("/var/FOO_BAR", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::PathsAndDates)
    );
    assert_eq!(
        match_non_word("a1\u{1f600}", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::EmojiMixed)
    );
    assert_eq!(
        match_non_word("a1_b", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::DigitMixed)
    );
    assert_eq!(
        match_non_word("FOO_BAR", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::SnakeCase)
    );
    assert_eq!(
        match_non_word("2026-12-18", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::PathsAndDates)
    );
    assert_eq!(
        match_non_word("23:59:59", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::PathsAndDates)
    );
    assert_eq!(
        match_non_word("http://127.0.0.1", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::Urls)
    );
    assert_eq!(
        match_non_word("12345", &rules).map(|m| m.rule_id),
        Some(NonWordRuleId::NoLetter)
    );
}

#[test]
fn evidence_reports_exact_scalar_index_and_utf8_byte_offset_on_multibyte_tokens() {
    let emoji = match_non_word("caf\u{00e9}\u{1f600}", &only(|r| r.emoji_mixed = true)).unwrap();
    assert_eq!(emoji.evidence.char_index, 4);
    assert_eq!(emoji.evidence.offset, 5);
    assert_eq!(emoji.evidence.matched, "\u{1f600}");

    let tamil = "\u{0ba4}\u{0bae}\u{0bbf}\u{0bb4}\u{0bcd}1";
    let digit = match_non_word(tamil, &only(|r| r.digit_mixed = true)).unwrap();
    assert_eq!(digit.evidence.char_index, 5);
    assert_eq!(digit.evidence.offset, 15);
    assert_eq!(digit.evidence.matched, "1");

    let snake = match_non_word("caf\u{00e9}_bar", &only(|r| r.snake_case = true)).unwrap();
    assert_eq!(snake.evidence.char_index, 4);
    assert_eq!(snake.evidence.offset, 5);
    assert_eq!(snake.evidence.matched, "_");

    let camel = match_non_word("caf\u{00e9}Bar", &only(|r| r.camel_case = true)).unwrap();
    assert_eq!(camel.evidence.char_index, 3);
    assert_eq!(camel.evidence.offset, 3);
    assert_eq!(camel.evidence.matched, "\u{00e9}B");

    let long_token = "\u{00e9}".repeat(50);
    let long_hit = match_non_word(&long_token, &only(|r| r.all_caps = true));
    assert_eq!(long_hit, None);
    let long_non_letter = "\u{1f600}".repeat(30);
    let bounded = match_non_word(&long_non_letter, &only(|r| r.no_letter = true)).unwrap();
    assert!(bounded.evidence.matched.len() <= MAX_EVIDENCE_BYTES);
    assert_eq!(bounded.evidence.matched.len() % 4, 0);
}
