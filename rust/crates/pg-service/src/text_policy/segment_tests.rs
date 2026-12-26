use pg_analyzer::{segment_words, Joining, SegmentationProfile};

use super::segment_words_with_policy;
use crate::text_policy::EffectiveTextPolicy;

fn profile(extra: &str) -> SegmentationProfile {
    SegmentationProfile::from_word_forming("test", extra.chars())
}

fn texts(
    input: &str,
    prof: &SegmentationProfile,
    joining: Joining,
    policy: &EffectiveTextPolicy,
) -> Vec<String> {
    segment_words_with_policy(input, prof, joining, policy)
        .into_iter()
        .map(|o| o.text)
        .collect()
}

#[test]
fn default_policy_matches_segment_words_exactly() {
    let policy = EffectiveTextPolicy::default();
    let prof = profile("'");
    let inputs = [
        "",
        "   \t\n  ",
        "don't 'tis dogs' a\u{2019}b",
        "well-known a+b a++b",
        "ab@cd.org https://example.org/a+b ../dir/file.txt 2026-12-26",
        "e\u{301}\u{1d49c}x \u{1f600}y",
        "123 -- !! kat",
    ];
    for joining in [Joining::None, Joining::Joiners, Joining::JoinersAndHyphens] {
        for input in inputs {
            let expected = segment_words(input, &prof, joining);
            let actual = segment_words_with_policy(input, &prof, joining, &policy);
            assert_eq!(actual, expected, "joining={joining:?} input={input:?}");
        }
    }
}

#[test]
fn policy_joiners_join_only_between_word_forming_chars() {
    let mut policy = EffectiveTextPolicy::default();
    policy.segmentation.joiners = vec!["+".into()];
    let prof = profile("");

    assert_eq!(
        texts(
            "a+b a+b+c +a a+ a++b a+'b",
            &prof,
            Joining::Joiners,
            &policy
        ),
        vec!["a+b", "a+b+c", "a", "a", "a", "b", "a", "b"]
    );
    assert_eq!(texts("a+b", &prof, Joining::None, &policy), vec!["a", "b"]);
    let occs = segment_words_with_policy("a+b x", &prof, Joining::Joiners, &policy);
    assert_eq!(occs[0].utf16, [0, 3]);
    assert_eq!(occs[0].utf8, [0, 3]);
    assert_eq!(occs[0].code_points, [0, 3]);
    assert_eq!(occs[1].utf16, [4, 5]);
}

#[test]
fn strippable_edge_chars_trim_edges_without_breaking_internal_chars() {
    let mut policy = EffectiveTextPolicy::default();
    policy.segmentation.strippable_edge_chars = vec!["'".into(), "|".into()];
    policy.segmentation.joiners = vec!["+".into()];
    let prof = profile("'");

    assert_eq!(
        texts(
            "'tis dogs' 'a'b' ''' '+a+b+' ,'+a+b+',",
            &prof,
            Joining::Joiners,
            &policy
        ),
        vec!["tis", "dogs", "a'b", "a+b", "a+b"]
    );
    let occs = segment_words_with_policy("'e\u{0301}\u{1d49c}'", &prof, Joining::Joiners, &policy);
    assert_eq!(occs.len(), 1);
    assert_eq!(occs[0].text, "e\u{0301}\u{1d49c}");
    assert_eq!(occs[0].code_points, [1, 4]);
    assert_eq!(occs[0].utf8, [1, 8]);
    assert_eq!(occs[0].utf16, [1, 5]);

    policy.non_word_rules.emails = true;
    let wrapped = segment_words_with_policy("|ab@cd.org|", &prof, Joining::Joiners, &policy);
    assert_eq!(wrapped.len(), 1);
    assert_eq!(wrapped[0].text, "ab@cd.org");
    assert_eq!(wrapped[0].utf16, [1, 10]);
}

#[test]
fn chunk_rules_match_urls_emails_and_paths_after_edge_trimming() {
    let mut policy = EffectiveTextPolicy::default();
    policy.non_word_rules.urls = true;
    policy.non_word_rules.emails = true;
    policy.non_word_rules.paths_and_dates = true;
    let prof = profile("");

    let sample = "\u{1f600} (ab@cd.org). \"https://example.org/a+b\", \u{00ab}www.example.org\u{00bb} ../foo/bar. ./baz/qux, ~/notes/day.txt; /etc/hosts. /etc/hosts/ C:\\dir\\file. a/b/c. (2026-12-26). 12:34:56,";
    let occs = segment_words_with_policy(sample, &prof, Joining::Joiners, &policy);
    let got: Vec<&str> = occs.iter().map(|o| o.text.as_str()).collect();
    assert_eq!(
        got,
        vec![
            "ab@cd.org",
            "https://example.org/a+b",
            "www.example.org",
            "../foo/bar",
            "./baz/qux",
            "~/notes/day.txt",
            "/etc/hosts",
            "/etc/hosts/",
            "C:\\dir\\file",
            "a/b/c",
            "2026-12-26",
            "12:34:56",
        ]
    );
    // Verify exact UTF-16, UTF-8, and scalar offsets against the source slice.
    for occ in &occs {
        assert_eq!(&sample[occ.utf8[0]..occ.utf8[1]], occ.text);
        let u16_slice: usize = sample[..occ.utf8[0]].encode_utf16().count();
        let u16_len: usize = occ.text.encode_utf16().count();
        assert_eq!(occ.utf16, [u16_slice, u16_slice + u16_len]);
        let cp_start = sample[..occ.utf8[0]].chars().count();
        let cp_len = occ.text.chars().count();
        assert_eq!(occ.code_points, [cp_start, cp_start + cp_len]);
    }
}

#[test]
fn chunk_rules_only_fire_when_enabled_and_do_not_span_no_whitespace() {
    let prof = profile("");
    let mut only_emails = EffectiveTextPolicy::default();
    only_emails.non_word_rules.emails = true;
    assert_eq!(
        texts(
            "ab@cd.org https://example.org ab@cd.org,ef@gh.org",
            &prof,
            Joining::Joiners,
            &only_emails,
        ),
        vec![
            "ab@cd.org",
            "https",
            "example",
            "org",
            "ab",
            "cd",
            "org",
            "ef",
            "gh",
            "org"
        ]
    );

    let mut non_chunk = EffectiveTextPolicy::default();
    non_chunk.non_word_rules.digit_mixed = true;
    non_chunk.non_word_rules.mentions = true;
    non_chunk.non_word_rules.hashtags = true;
    assert_eq!(
        texts(
            "ab@cd.org https://example.org ../a/b",
            &prof,
            Joining::Joiners,
            &non_chunk,
        ),
        vec!["ab", "cd", "org", "https", "example", "org", "a", "b"]
    );
}
