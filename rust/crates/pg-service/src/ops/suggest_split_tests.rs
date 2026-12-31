//! Unit and integration tests for `suggest` word splits and tier-0 tail capping.

use pg_parse::EngineConfig;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use super::{allowed_separators, internal_separator_pairs, split_pairs, split_units};
use crate::{CallCtx, CancelToken, Request, Session};

const MULTI_ROOT_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SplitTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="se"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="seAcute"><Representations><Representation>&#xE9;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="so"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="st"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="b"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n"><Allomorphs><Allomorph id="a1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs><Gloss>kat</Gloss></LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="n"><Allomorphs><Allomorph id="a2"><PhoneticShape>kom</PhoneticShape></Allomorph></Allomorphs><Gloss>kom</Gloss></LexicalEntry>
          <LexicalEntry id="le3" partOfSpeech="n"><Allomorphs><Allomorph id="a3"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><Gloss>a</Gloss></LexicalEntry>
          <LexicalEntry id="le4" partOfSpeech="n"><Allomorphs><Allomorph id="a4"><PhoneticShape>k&#xE9;m</PhoneticShape></Allomorph></Allomorphs><Gloss>kem</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

fn session(with_screen: bool) -> Session {
    let s = Session::open_hc_xml(MULTI_ROOT_XML, EngineConfig::cli()).unwrap();
    if with_screen {
        s.screen(&pg_cascade::Interrupt::never()).unwrap();
    }
    s
}

fn ask(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("s");
    line["op"] = json!("suggest");
    let resp = crate::handle(
        session,
        Request::from_value(line).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    serde_json::to_value(resp).unwrap()
}

fn words(answer: &Value) -> Vec<&str> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["word"].as_str().unwrap())
        .collect()
}

#[test]
fn split_units_and_pairs_preserve_combining_marks_and_viramas() {
    assert!(split_pairs("abc").is_empty());
    let latin_nfd: String = "k\u{e9}mkat".nfd().collect();
    let units = split_units(&latin_nfd);
    assert_eq!(units, ["k", "e\u{301}", "m", "k", "a", "t"]);
    let pairs = split_pairs(&latin_nfd);
    assert_eq!(pairs.len(), 5);
    assert!(pairs.contains(&("ke\u{301}m", "kat")));
    assert!(pairs.iter().all(|(_, right)| {
        right
            .chars()
            .next()
            .is_some_and(|c| !crate::candidates::is_mark(c))
    }));

    // Tamil consonant + pulli (ccc=9) stays one split unit so the right half never starts with pulli.
    let tamil = "\u{b95}\u{bcd}\u{b9f}\u{bae}\u{bcd}\u{b95}";
    let tamil_units = split_units(tamil);
    assert_eq!(
        tamil_units,
        ["\u{b95}\u{bcd}", "\u{b9f}", "\u{bae}\u{bcd}", "\u{b95}"]
    );
    let tamil_pairs = split_pairs(tamil);
    assert_eq!(tamil_pairs.len(), 3);
    assert!(tamil_pairs.iter().all(|(_, right)| {
        right
            .chars()
            .next()
            .is_some_and(|c| !crate::candidates::is_mark(c))
    }));

    // Indic spacing vowel signs (Mc, ccc=0) stay attached to their consonant grapheme.
    let tamil_matra = "\u{b95}\u{bbf}\u{b9f}\u{bbe}";
    assert_eq!(
        split_units(tamil_matra),
        ["\u{b95}\u{bbf}", "\u{b9f}\u{bbe}"]
    );
    assert!(split_pairs(tamil_matra).is_empty());

    let deva_matra = "\u{915}\u{93f}\u{924}\u{93e}";
    assert_eq!(
        split_units(deva_matra),
        ["\u{915}\u{93f}", "\u{924}\u{93e}"]
    );
    assert!(split_pairs(deva_matra).is_empty());

    let deva_four = "\u{915}\u{93f}\u{924}\u{93e}\u{92c}\u{917}\u{93e}";
    assert_eq!(
        split_units(deva_four),
        [
            "\u{915}\u{93f}",
            "\u{924}\u{93e}",
            "\u{92c}",
            "\u{917}\u{93e}"
        ]
    );
    assert_eq!(split_pairs(deva_four).len(), 3);
}

#[test]
fn run_together_words_emit_space_joined_splits_with_screen_and_without() {
    for with_screen in [false, true] {
        let s = session(with_screen);
        let ans = ask(&s, json!({"word": "katkom", "maxEdits": 1}));
        let hit = ans["results"][0]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["word"] == "kat kom")
            .unwrap_or_else(|| panic!("screen={with_screen}: {ans}"));
        assert_eq!(hit["kind"], "edit");
        assert_eq!(hit["edits"], 1);
        assert_eq!(hit["cost"], 1.0);

        // Titlecase and all-caps inputs adapt the split output.
        let titled = ask(&s, json!({"word": "Katkom", "maxEdits": 1}));
        assert!(words(&titled).contains(&"Kat kom"), "{titled}");
        let upper = ask(&s, json!({"word": "KATKOM", "maxEdits": 1}));
        assert!(words(&upper).contains(&"KAT KOM"), "{upper}");

        // Valid 1-char root "a" splits, invalid 1-char "k" does not.
        let valid_one = ask(&s, json!({"word": "akat", "maxEdits": 1}));
        assert!(words(&valid_one).contains(&"a kat"), "{valid_one}");
        let invalid_one = ask(&s, json!({"word": "kkom", "maxEdits": 1}));
        assert!(!words(&invalid_one).contains(&"k kom"), "{invalid_one}");

        // Combining-mark word splits on cluster boundary and answers in NFC.
        let marked = ask(&s, json!({"word": "ke\u{301}mkat", "maxEdits": 1}));
        assert!(words(&marked).contains(&"k\u{e9}m kat"), "{marked}");

        // maxEdits: 0 disables word splits.
        let zero = ask(&s, json!({"word": "katkom", "maxEdits": 0}));
        assert!(!words(&zero).contains(&"kat kom"), "{zero}");

        // Without '-' or '\'' in the orthography or policy, compound joiners are not emitted.
        assert!(!words(&ans).contains(&"kat-kom"), "{ans}");
        assert!(!words(&ans).contains(&"kat'kom"), "{ans}");
    }
}

#[test]
fn allowed_separators_gates_by_orthography_and_max_cost() {
    let s_plain = session(false);
    let alpha_plain = s_plain.alphabet_of(0).read_with(None);
    let policy_plain = crate::text_policy::TextPolicySnapshot::default();
    let plain = allowed_separators(alpha_plain.as_ref(), &policy_plain, None);
    assert_eq!(
        plain.iter().map(|(sep, _)| *sep).collect::<Vec<_>>(),
        vec![" "]
    );

    let mut policy_joiners = crate::text_policy::TextPolicySnapshot::default();
    policy_joiners.effective.segmentation.joiners =
        vec!["'".into(), "-".into(), "\u{200c}".into(), "\u{200d}".into()];
    let with_policy = allowed_separators(alpha_plain.as_ref(), &policy_joiners, None);
    assert_eq!(
        with_policy.iter().map(|(sep, _)| *sep).collect::<Vec<_>>(),
        vec![" ", "-", "'"]
    );
    assert!(internal_separator_pairs("-kat").is_empty());
    assert!(internal_separator_pairs("kat-").is_empty());
    assert_eq!(
        internal_separator_pairs("kat-kom"),
        vec![("kat", "kom", "-")]
    );
    assert_eq!(
        internal_separator_pairs("kat\u{200c}kom"),
        Vec::<(&str, &str, &str)>::new()
    );
}

#[test]
fn compound_separators_emit_casing_preserving_splits_and_internal_replacement() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>CompoundSplitTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="so"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="st"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sh"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n"><Allomorphs><Allomorph id="a1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs><Gloss>kat</Gloss></LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="n"><Allomorphs><Allomorph id="a2"><PhoneticShape>kom</PhoneticShape></Allomorph></Allomorphs><Gloss>kom</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let s = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    let cancel = CancelToken::new();
    let mut policy = crate::text_policy::TextPolicySnapshot::default();
    policy.effective.segmentation.joiners = vec!["'".into()];
    let bounds =
        crate::bounds::Bounds::unbounded(&cancel).with_text_policy(std::sync::Arc::new(policy));

    let req: crate::ops::suggest::SuggestRequest =
        serde_json::from_value(json!({"word": "katkom", "maxEdits": 1})).unwrap();
    let ans = crate::ops::suggest::run(&s, &req, &bounds).unwrap();
    let list: Vec<&str> = ans.results[0]
        .suggestions
        .iter()
        .map(|row| row.word.as_str())
        .collect();
    assert_eq!(list, vec!["kat kom", "kat-kom", "kat'kom"], "{ans:?}");

    let titled_req: crate::ops::suggest::SuggestRequest =
        serde_json::from_value(json!({"word": "Katkom", "maxEdits": 1})).unwrap();
    let titled = crate::ops::suggest::run(&s, &titled_req, &bounds).unwrap();
    let titled_words: Vec<&str> = titled.results[0]
        .suggestions
        .iter()
        .map(|row| row.word.as_str())
        .collect();
    assert!(titled_words.contains(&"Kat-kom"), "{titled:?}");
    assert!(titled_words.contains(&"Kat'kom"), "{titled:?}");

    let upper_req: crate::ops::suggest::SuggestRequest =
        serde_json::from_value(json!({"word": "KATKOM", "maxEdits": 1})).unwrap();
    let upper = crate::ops::suggest::run(&s, &upper_req, &bounds).unwrap();
    let upper_words: Vec<&str> = upper.results[0]
        .suggestions
        .iter()
        .map(|row| row.word.as_str())
        .collect();
    assert!(upper_words.contains(&"KAT-KOM"), "{upper:?}");
    assert!(upper_words.contains(&"KAT'KOM"), "{upper:?}");

    // maxCost excludes only the omitted-hyphen edit (`del["-"]`) while keeping space.
    let table_del = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "del": {"-": 2.0}
    });
    let filtered_req: crate::ops::suggest::SuggestRequest = serde_json::from_value(
        json!({"word": "katkom", "maxEdits": 1, "costTable": table_del, "maxCost": 1.2}),
    )
    .unwrap();
    let filtered = crate::ops::suggest::run(&s, &filtered_req, &bounds).unwrap();
    let filtered_words: Vec<&str> = filtered.results[0]
        .suggestions
        .iter()
        .map(|row| row.word.as_str())
        .collect();
    assert!(filtered_words.contains(&"kat kom"), "{filtered:?}");
    assert!(!filtered_words.contains(&"kat-kom"), "{filtered:?}");

    // Internal hyphen replacement uses Substitute { from: "-", to: " " } cost.
    let table_sub = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {" ": {"-": 0.4}}
    });
    let rep_req: crate::ops::suggest::SuggestRequest = serde_json::from_value(
        json!({"word": "kat-kom", "maxEdits": 1, "costTable": table_sub, "maxCost": 0.6}),
    )
    .unwrap();
    let rep = crate::ops::suggest::run(&s, &rep_req, &bounds).unwrap();
    let hit = rep.results[0]
        .suggestions
        .iter()
        .find(|row| row.word == "kat kom")
        .unwrap_or_else(|| panic!("{rep:?}"));
    assert_eq!(hit.edits, 1);
    assert_eq!(hit.cost_units, 400_000);
}

#[test]
fn word_split_respects_never_offered_accepted_lists_and_max_cost() {
    let s = session(true);
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0}
    });
    let over_cost = ask(
        &s,
        json!({"word": "katkom", "maxEdits": 1, "costTable": table, "maxCost": 0.5}),
    );
    assert!(!words(&over_cost).contains(&"kat kom"), "{over_cost}");

    // Vouched words satisfy split validation; ignored words block it.
    let cancel = CancelToken::new();
    let doc = crate::word_lists::WordListsDocument {
        format: crate::word_lists::WORD_LISTS_FORMAT.to_string(),
        language: "und".to_string(),
        accepted: vec!["foo".to_string(), "bar".to_string()],
        ignored: vec!["kat".to_string()],
        accept_without_suggest: Vec::new(),
        overrides: std::collections::BTreeMap::new(),
    };
    let lists = crate::HeldWordLists::default().with("und", true, &doc);
    let bounds = crate::bounds::Bounds::unbounded(&cancel).with_lists(lists);
    let req: crate::ops::suggest::SuggestRequest =
        serde_json::from_value(json!({"word": "foobar", "maxEdits": 1})).unwrap();
    let vouched = crate::ops::suggest::run(&s, &req, &bounds).unwrap();
    assert!(
        vouched.results[0]
            .suggestions
            .iter()
            .any(|row| row.word == "foo bar"),
        "{vouched:?}"
    );
    let blocked_req: crate::ops::suggest::SuggestRequest =
        serde_json::from_value(json!({"word": "katkom", "maxEdits": 1})).unwrap();
    let blocked = crate::ops::suggest::run(&s, &blocked_req, &bounds).unwrap();
    assert!(
        !blocked.results[0]
            .suggestions
            .iter()
            .any(|row| row.word == "kat kom"),
        "{blocked:?}"
    );
}

#[test]
fn tier0_tail_fill_caps_when_partial_hits_exist_and_marks_incomplete() {
    use pg_service_xml::*;
    mod pg_service_xml {
        pub(super) fn xml() -> String {
            let mut segs = String::new();
            for c in 'a'..='j' {
                for (mi, m) in ["", "\u{300}", "\u{301}", "\u{302}", "\u{303}"]
                    .iter()
                    .enumerate()
                {
                    let s = format!("{c}{m}");
                    segs.push_str(&format!(
                        r#"<SegmentDefinition id="s_{c}_{mi}"><Representations><Representation>{s}</Representation></Representations></SegmentDefinition>"#
                    ));
                }
            }
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Tier0TailTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>{segs}</SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>abcdefghij</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>bare</Gloss>
          </LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="n">
            <Allomorphs><Allomorph id="a2"><PhoneticShape>a&#x301;bcde</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>left</Gloss>
          </LexicalEntry>
          <LexicalEntry id="le3" partOfSpeech="n">
            <Allomorphs><Allomorph id="a3"><PhoneticShape>fghij</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>right</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
            )
        }
    }

    let s = Session::open_hc_xml(&xml(), EngineConfig::cli()).unwrap();
    // Diacritic input hits `abcdefghij` in chunk 0, leaving ~450 tail variants unverified.
    let ans = ask(
        &s,
        json!({"word": "a\u{301}bcdefghij", "maxEdits": 0, "maxSuggestions": 10}),
    );
    let group = &ans["results"][0];
    assert_eq!(group["status"], "suggestions", "{ans}");
    assert_eq!(group["complete"], false, "{ans}");
    assert_eq!(group["stopReason"], "work_limit", "{ans}");
    let limits = group["limits"].as_array().unwrap();
    assert!(
        limits.iter().any(|l| l == "diacritic_variants_capped"),
        "{ans}"
    );
    // Tail cap stops after the first 64-candidate chunk instead of verifying all 512 diacritic variants.
    assert!(
        group["candidatesTried"].as_u64().unwrap() <= 64,
        "expected tier0 tail cap <= 64 tried: {ans}"
    );

    // With maxEdits: 1, the Tier-0 tail cap must not starve word-split while keeping complete=false.
    let with_split = ask(
        &s,
        json!({"word": "a\u{301}bcdefghij", "maxEdits": 1, "maxSuggestions": 10}),
    );
    let g1 = &with_split["results"][0];
    assert_eq!(g1["complete"], false, "{with_split}");
    assert_eq!(g1["stopReason"], "work_limit", "{with_split}");
    assert!(
        words(&with_split).contains(&"\u{e1}bcde fghij"),
        "expected word-split hit after tier0 tail cap: {with_split}"
    );
}

#[test]
fn word_split_does_not_evict_cheaper_edit1_when_settle_runs_with_empty_lowered() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SettleSplitTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="se"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="si"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sk"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="sm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="so"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="st"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="su"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n"><Allomorphs><Allomorph id="a1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs><Gloss>kat</Gloss></LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="n"><Allomorphs><Allomorph id="a2"><PhoneticShape>kom</PhoneticShape></Allomorph></Allomorphs><Gloss>kom</Gloss></LexicalEntry>
          <LexicalEntry id="le3" partOfSpeech="n"><Allomorphs><Allomorph id="a3"><PhoneticShape>katkim</PhoneticShape></Allomorph></Allomorphs><Gloss>katkim</Gloss></LexicalEntry>
          <LexicalEntry id="le4" partOfSpeech="n"><Allomorphs><Allomorph id="a4"><PhoneticShape>katkum</PhoneticShape></Allomorph></Allomorphs><Gloss>katkum</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let s = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    s.screen(&pg_cascade::Interrupt::never()).unwrap();
    let table = json!({
        "schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"i": {"o": 0.9}, "u": {"o": 0.95}, "e": {"a": 0.4}}
    });
    let ans = ask(
        &s,
        json!({"word": "katkom", "maxEdits": 2, "maxSuggestions": 2, "costTable": table}),
    );
    assert_eq!(words(&ans), ["katkim", "katkum"], "{ans}");
}
