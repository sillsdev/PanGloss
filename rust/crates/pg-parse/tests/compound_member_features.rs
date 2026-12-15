//! A compound non-head root answers to its own member features, with invented forms only (PanGloss#939, divergence 142).

use pg_featstruct::FeatureStruct;
use pg_grammar::load;
use pg_grammar_model::model::{Grammar, LexEntryId};
use pg_parse::{GenMorpheme, Morpher, ParseOptions};

const SEGMENTS: &str = "abdegiklmnoprstuv";

fn pl() -> &'static str {
    r#"<FeatureValue feature="featNum" symbolValues="symPl" />"#
}
fn sg() -> &'static str {
    r#"<FeatureValue feature="featNum" symbolValues="symSg" />"#
}
fn gen() -> &'static str {
    r#"<FeatureValue feature="featCase" symbolValues="symGen" />"#
}

/// One endocentric compound rule, `nonhead + head` when `head_last`, else `head + nonhead`; `stated` is the member form the rule states for its non-head (empty: nothing stated).
fn rule(id: &str, head_last: bool, stated: &str, mpr: &str, apps: u32) -> String {
    let out = if head_last {
        r#"<CopyFromInput index="n" /><CopyFromInput index="h" />"#
    } else {
        r#"<CopyFromInput index="h" /><CopyFromInput index="n" />"#
    };
    let stated = if stated.is_empty() {
        String::new()
    } else {
        format!("<NonHeadRequiredHeadFeatures>{stated}</NonHeadRequiredHeadFeatures>")
    };
    let mpr = if mpr.is_empty() {
        String::new()
    } else {
        format!(r#" nonHeadProdRestrictionsMprFeatures="{mpr}""#)
    };
    format!(
        r#"<CompoundingRule id="{id}" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" multipleApplication="{apps}"{mpr}>
  <Name>{id}</Name>
  {stated}
  <CompoundingSubrules><CompoundingSubrule>
    <HeadMorphologicalInput><PhoneticSequence id="{id}h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
    <NonHeadMorphologicalInput><PhoneticSequence id="{id}n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
    <MorphologicalOutput>{}</MorphologicalOutput>
  </CompoundingSubrule></CompoundingSubrules>
</CompoundingRule>"#,
        out.replace("\"n\"", &format!("\"{id}n\""))
            .replace("\"h\"", &format!("\"{id}h\""))
    )
}

fn suffix(id: &str, shape: &str, features: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
  <Name>{id}</Name>
  <MorphologicalSubrules><MorphologicalSubrule id="{id}0">
    <MorphologicalInput><PhoneticSequence id="{id}s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
    <MorphologicalOutput><CopyFromInput index="{id}s" /><InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments></MorphologicalOutput>
  </MorphologicalSubrule></MorphologicalSubrules>
  <OutputHeadFeatures>{features}</OutputHeadFeatures>
  <MorphemeId>{}</MorphemeId>
  <Gloss>{id}</Gloss>
</MorphologicalRule>"#,
        id.to_uppercase()
    )
}

fn entry(id: &str, mpr: &str, allomorphs: &[(&str, Option<&str>)]) -> String {
    let allos: String = allomorphs
        .iter()
        .enumerate()
        .map(|(i, (shape, sn))| {
            let sn = sn
                .map(|s| format!(r#" stemName="{s}""#))
                .unwrap_or_default();
            format!(
                r#"<Allomorph id="{id}{i}"{sn}><PhoneticShape>{shape}</PhoneticShape></Allomorph>"#
            )
        })
        .collect();
    let mpr = if mpr.is_empty() {
        String::new()
    } else {
        format!(r#" ruleFeatures="{mpr}""#)
    };
    format!(
        r#"<LexicalEntry id="{id}" partOfSpeech="posN"{mpr}><Allomorphs>{allos}</Allomorphs><MorphemeId>{}</MorphemeId><Gloss>{id}</Gloss></LexicalEntry>"#,
        id.to_uppercase()
    )
}

fn region(values: &[&str]) -> String {
    format!(
        "<Region><AssignedHeadFeatures>{}</AssignedHeadFeatures></Region>",
        values.join("")
    )
}

fn stem_name(id: &str, regions: &[String]) -> String {
    format!(
        r#"<StemName id="{id}" partsOfSpeech="posN"><Name>{id}</Name><Regions>{}</Regions></StemName>"#,
        regions.concat()
    )
}

/// The grammar with the given compound rules (ids listed in `rule_ids`).
fn grammar_xml(rules: &[String], rule_ids: &str) -> String {
    let segs: String = SEGMENTS
        .chars()
        .map(|c| {
            format!(r#"<SegmentDefinition id="c{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#)
        })
        .collect();
    let case = |s: &str| format!(r#"<FeatureValue feature="featCase" symbolValues="{s}" />"#);
    let num = |s: &str| format!(r#"<FeatureValue feature="featNum" symbolValues="{s}" />"#);
    let stem_names = [
        stem_name("snPl", &[region(&[&num("symPl")])]),
        stem_name("snDu", &[region(&[&num("symDu")])]),
        stem_name(
            "snObl",
            &[
                region(&[&case("symGen"), &num("symSg")]),
                region(&[&case("symIll")]),
            ],
        ),
        stem_name("snNom", &[region(&[&case("symNom"), &num("symSg")])]),
        stem_name("snGen", &[region(&[&case("symGen"), &num("symSg")])]),
        stem_name("snAcc", &[region(&[&case("symAcc"), &num("symSg")])]),
        stem_name("snIll", &[region(&[&case("symIll"), &num("symSg")])]),
    ]
    .concat();
    let entries = [
        entry("eTum", "", &[("tum", None), ("tim", Some("snPl"))]),
        entry("eSop", "", &[("sop", None), ("sup", Some("snObl"))]),
        entry(
            "eKal",
            "",
            &[("kal", None), ("kil", Some("snPl")), ("kul", Some("snDu"))],
        ),
        entry(
            "eGuv",
            "mprGen",
            &[
                ("gul", Some("snNom")),
                ("guv", Some("snGen")),
                ("guv", Some("snAcc")),
                ("gum", Some("snIll")),
            ],
        ),
        entry(
            "eBar",
            "mprNom",
            &[("bar", Some("snNom")), ("bor", Some("snGen"))],
        ),
        entry("ePet", "", &[("pet", None)]),
        entry("eNo", "", &[("mon", None)]),
    ]
    .concat();
    let sufs = [
        suffix("sufIll", "ii", &case("symIll")),
        suffix("sufPl", "ee", &num("symPl")),
    ]
    .concat();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>MemberFeatures</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<HeadFeatures>
  <SymbolicFeature id="featCase"><Name>case</Name><Symbols><Symbol id="symNom">nom</Symbol><Symbol id="symGen">gen</Symbol><Symbol id="symAcc">acc</Symbol><Symbol id="symIll">ill</Symbol></Symbols></SymbolicFeature>
  <SymbolicFeature id="featNum"><Name>num</Name><Symbols><Symbol id="symSg">sg</Symbol><Symbol id="symPl">pl</Symbol><Symbol id="symDu">du</Symbol></Symbols></SymbolicFeature>
</HeadFeatures>
<MorphologicalPhonologicalRuleFeatures>
  <MorphologicalPhonologicalRuleFeature id="mprGen">gen</MorphologicalPhonologicalRuleFeature>
  <MorphologicalPhonologicalRuleFeature id="mprNom">nom</MorphologicalPhonologicalRuleFeature>
</MorphologicalPhonologicalRuleFeatures>
<StemNames>{stem_names}</StemNames>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segs}</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="{rule_ids} sufIll sufPl">
<Name>Main</Name>
<MorphologicalRuleDefinitions>{}{sufs}</MorphologicalRuleDefinitions>
<LexicalEntries>{entries}</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
        rules.concat()
    )
}

fn readings(morpher: &Morpher, word: &str) -> usize {
    morpher
        .parse_word_opts(word, &ParseOptions::default())
        .analyses
        .len()
}

/// Parses `words` as (word, expected readings) under one head-last rule stating `stated`.
fn check(stated: &str, words: &[(&str, usize)]) {
    let xml = grammar_xml(&[rule("r", true, stated, "", 1)], "r");
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    for (w, n) in words {
        assert_eq!(readings(&morpher, w), *n, "{w} (rule states {stated:?})");
    }
}

/// Parses `words` as (word, parses at all) under one head-last rule stating `stated`; a suffix can sit on the head or on the whole compound, so those words can have more than one derivation.
fn check_parses(stated: &str, words: &[(&str, bool)]) {
    let xml = grammar_xml(&[rule("r", true, stated, "", 1)], "r");
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    for (w, ok) in words {
        assert_eq!(
            readings(&morpher, w) > 0,
            *ok,
            "{w} (rule states {stated:?})"
        );
    }
}

/// Row 1 of the table: a bare member the rule says nothing about takes any of its stems (option E, #928). Control: this held before the rule as well.
#[test]
fn row1_nothing_known_allows_both_stems() {
    check(
        "",
        &[("tumpet", 1), ("timpet", 1), ("sopmon", 1), ("suppet", 1)],
    );
}

/// Row 2: the rule says plural. `tim` (region number=pl) is compatible, `tum` lies inside tim's region and is ruled out.
#[test]
fn row2_rule_says_plural_picks_the_plural_stem() {
    check(pl(), &[("timpet", 1), ("tumpet", 0)]);
}

/// Row 3: the rule says singular. `tim` is incompatible, `tum` is allowed.
#[test]
fn row3_rule_says_singular_picks_the_default_stem() {
    check(sg(), &[("tumpet", 1), ("timpet", 0)]);
}

/// The member answers to its own features, not the head's: a plural head suffix does not select `tim`, a singular rule keeps `tum` under it (hc.dll asks the head and says the opposite).
#[test]
fn the_heads_inflection_does_not_decide_the_members_stem() {
    check_parses(
        sg(),
        &[("tumpetee", true), ("timpetee", false), ("tumpetii", true)],
    );
    check_parses(
        pl(),
        &[("timpetii", true), ("tumpetii", false), ("timpetee", true)],
    );
}

/// Several regions on one stem name (SOP's `sup`: {gen sg} or {ill}): any one compatible region admits it. A stated accusative is compatible with neither, so `sup` is out and the default stays.
#[test]
fn several_regions_on_one_stem_name() {
    let gen_sg = format!("{}{}", gen(), sg());
    let ill = r#"<FeatureValue feature="featCase" symbolValues="symIll" />"#;
    let acc = r#"<FeatureValue feature="featCase" symbolValues="symAcc" />"#;
    check(&gen_sg, &[("suppet", 1), ("soppet", 0)]);
    check(ill, &[("suppet", 1), ("soppet", 0)]);
    check(acc, &[("suppet", 0), ("soppet", 1)]);
}

/// Underspecified: the rule states only the genitive. `sup`'s first region is unifiable with it, and the default is not ruled out either because the genitive does not lie inside {gen sg} (number is open). Two readings, by design: unknown is compatible.
#[test]
fn underspecified_features_unify_but_are_not_contained() {
    check(gen(), &[("suppet", 1), ("soppet", 1)]);
}

/// A region that only partly overlaps the stated features is incompatible: {gen sg} against a stated {gen, pl}. The default stays (the stated features are not inside the region).
#[test]
fn a_partly_overlapping_region_is_not_compatible() {
    let gen_pl = format!("{}{}", gen(), pl());
    check(&gen_pl, &[("suppet", 0), ("soppet", 1)]);
}

/// The excluded check with two stem names (KAL: `kil` snPl, `kul` snDu). Nothing stated: all three. Plural: `kil` only (`kul` is incompatible, `kal` lies inside snPl). Singular: `kal` only. Dual stated: `kul` only.
#[test]
fn the_excluded_check_with_two_stem_names() {
    check("", &[("kalpet", 1), ("kilpet", 1), ("kulpet", 1)]);
    check(pl(), &[("kilpet", 1), ("kulpet", 0), ("kalpet", 0)]);
    check(sg(), &[("kalpet", 1), ("kilpet", 0), ("kulpet", 0)]);
    let du = r#"<FeatureValue feature="featNum" symbolValues="symDu" />"#;
    check(du, &[("kulpet", 1), ("kilpet", 0), ("kalpet", 0)]);
}

/// Left-headed: the same stated form picks the same stems when the head comes first (`head + non-head`). The stated features follow the member, not the side.
#[test]
fn left_headed_rule_gives_the_same_choices() {
    let xml = grammar_xml(&[rule("r", false, pl(), "", 1)], "r");
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    assert_eq!(readings(&morpher, "pettim"), 1);
    assert_eq!(readings(&morpher, "pettum"), 0);
    // A suffix on the head before the member does not change the member's answer.
    assert_eq!(readings(&morpher, "petiitim"), 1);
    assert_eq!(readings(&morpher, "petiitum"), 0);
}

/// Three members (max stem count 3, the rule applied twice): each non-head answers to the form the rule states for it, never to the head or to a sibling.
#[test]
fn three_member_compounds_check_every_non_head() {
    let xml = grammar_xml(&[rule("r", true, pl(), "", 2)], "r");
    let mut grammar = load(&xml).expect("load grammar");
    grammar.max_stem_count = 3;
    let grammar = std::sync::Arc::new(grammar);
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    assert_eq!(readings(&morpher, "kiltimpet"), 1, "both plural stems");
    assert_eq!(
        readings(&morpher, "kaltimpet"),
        0,
        "first member's default is ruled out"
    );
    assert_eq!(
        readings(&morpher, "kiltumpet"),
        0,
        "second member's default is ruled out"
    );
    assert_eq!(
        readings(&morpher, "kultimpet"),
        0,
        "dual is incompatible with plural"
    );
}

/// The sme-like grammar: a per-cell stem set. The first rule states the genitive singular for lexemes marked mprGen and gives exactly one reading per surface (`guv` is the gen stem and the acc stem, but only the gen one is compatible). The illative-only stem `gum` and the nominative stem `gul` are refused as first members. The head's case never decides it.
#[test]
fn sme_like_per_cell_stems_give_one_reading_per_surface() {
    let gen_sg = format!("{}{}", gen(), sg());
    let nom_sg = r#"<FeatureValue feature="featCase" symbolValues="symNom" /><FeatureValue feature="featNum" symbolValues="symSg" />"#;
    let xml = grammar_xml(
        &[
            rule("rGen", true, &gen_sg, "mprGen", 1),
            rule("rNom", true, nom_sg, "mprNom", 1),
        ],
        "rGen rNom",
    );
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    assert_eq!(
        readings(&morpher, "guvpet"),
        1,
        "one reading, not one per cell stem"
    );
    assert!(
        readings(&morpher, "guvpetii") > 0,
        "the head's case is irrelevant"
    );
    assert!(readings(&morpher, "guvpetee") > 0);
    assert_eq!(
        readings(&morpher, "gumpet"),
        0,
        "the illative-only stem is refused as first member"
    );
    assert_eq!(
        readings(&morpher, "gulpet"),
        0,
        "the nominative stem is not the genitive"
    );
    // The second rule, limited to the mprNom lexemes, states the nominative.
    assert_eq!(readings(&morpher, "barpet"), 1);
    assert_eq!(
        readings(&morpher, "borpet"),
        0,
        "the genitive stem of a mprNom lexeme"
    );
    assert!(readings(&morpher, "barpetii") > 0);
}

/// A head-last rule that states `stated` for its non-head and writes the linking segment `link` between the members.
fn linking_rule(id: &str, stated: &str, link: &str) -> String {
    rule(id, true, stated, "", 2).replace(
        &format!(r#"<CopyFromInput index="{id}n" /><CopyFromInput index="{id}h" />"#),
        &format!(
            r#"<CopyFromInput index="{id}n" /><InsertSegments><PhoneticShape>{link}</PhoneticShape></InsertSegments><CopyFromInput index="{id}h" />"#
        ),
    )
}

/// The same root twice (the `wasi-n=wasi-n` shape) under two rules that state different forms: each member answers to the form its own rule states, in analysis and in generation. Rule rA states singular and links with `a`; rB states plural and links with `o`.
#[test]
fn the_same_root_twice_gives_each_member_its_own_stated_form() {
    let xml = grammar_xml(
        &[linking_rule("rA", sg(), "a"), linking_rule("rB", pl(), "o")],
        "rA rB",
    );
    let mut grammar = load(&xml).expect("load grammar");
    grammar.max_stem_count = 3;
    let grammar = std::sync::Arc::new(grammar);
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    for word in ["tumatumapet", "tumatimopet", "timotumapet", "timotimopet"] {
        assert!(
            readings(&morpher, word) > 0,
            "{word} is a compound of the right forms"
        );
    }
    for word in ["tumatumopet", "timotimapet"] {
        assert_eq!(
            readings(&morpher, word),
            0,
            "{word}: a member took the other member's form"
        );
    }
    let entry = |id: &str| {
        LexEntryId(
            grammar
                .entries
                .iter()
                .position(|e| e.authored_id == id)
                .unwrap() as u32,
        )
    };
    let mut generated = morpher.generate_words(
        entry("ePet"),
        &[
            GenMorpheme::NonHead(entry("eTum")),
            GenMorpheme::NonHead(entry("eTum")),
        ],
        FeatureStruct::EMPTY,
    );
    generated.sort();
    assert_eq!(
        generated,
        ["timotimopet", "timotumapet", "tumatimopet", "tumatumapet"]
    );
}

/// Generation: when the rule states the form it returns one compound; when it states nothing it returns one per compatible stem.
#[test]
fn generation_follows_the_stated_form() {
    let tum = |g: &Grammar| {
        LexEntryId(
            g.entries
                .iter()
                .position(|e| e.authored_id == "eTum")
                .unwrap() as u32,
        )
    };
    let pet = |g: &Grammar| {
        LexEntryId(
            g.entries
                .iter()
                .position(|e| e.authored_id == "ePet")
                .unwrap() as u32,
        )
    };
    let generate = |stated: &str| {
        let xml = grammar_xml(&[rule("r", true, stated, "", 1)], "r");
        let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
        let morpher = Morpher::new(grammar.clone(), usize::MAX);
        morpher.generate_words(
            pet(&grammar),
            &[GenMorpheme::NonHead(tum(&grammar))],
            FeatureStruct::EMPTY,
        )
    };
    assert_eq!(generate(pl()), ["timpet"]);
    assert_eq!(generate(sg()), ["tumpet"]);
    assert_eq!(
        generate(""),
        ["timpet", "tumpet"],
        "one per compatible stem"
    );
}

/// Two rules that state different forms and join the members the same way give the same shape; generation keeps both, so each stem has its form (PanGloss#1142).
#[test]
fn generation_keeps_rules_that_state_different_forms_apart() {
    let find = |g: &Grammar, id: &str| {
        LexEntryId(g.entries.iter().position(|e| e.authored_id == id).unwrap() as u32)
    };
    let xml = grammar_xml(
        &[rule("rA", true, sg(), "", 1), rule("rB", true, pl(), "", 1)],
        "rA rB",
    );
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let mut generated = morpher.generate_words(
        find(&grammar, "ePet"),
        &[GenMorpheme::NonHead(find(&grammar, "eTum"))],
        FeatureStruct::EMPTY,
    );
    generated.sort();
    assert_eq!(generated, ["timpet", "tumpet"]);
    for word in ["timpet", "tumpet"] {
        assert_eq!(readings(&morpher, word), 1, "{word}");
    }
}

/// The grammar with two head-last compounding rules that join members the same way and differ only in the part of speech they output (`rA` posN, `rB` posM), and a suffix in a second stratum that needs posM. The suffix sits in its own stratum so a compound word leaves the first stratum before anything reads its part of speech.
fn pos_morpher(order: &str) -> (std::sync::Arc<Grammar>, Morpher) {
    let out_rule = |id: &str, pos: &str| {
        rule(id, true, "", "", 2).replace(
            r#"nonHeadPartsOfSpeech="posN""#,
            &format!(r#"nonHeadPartsOfSpeech="posN" outputPartOfSpeech="{pos}""#),
        )
    };
    let suf = suffix("sufPosOnly", "uu", "").replace(
        r#"requiredPartsOfSpeech="posN""#,
        r#"requiredPartsOfSpeech="posM""#,
    );
    let xml = grammar_xml(&[out_rule("rA", "posN"), out_rule("rB", "posM")], order)
        .replace(
            "</Stratum></Strata>",
            &format!(
                r#"</Stratum><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="sufPosOnly"><Name>Late</Name><MorphologicalRuleDefinitions>{suf}</MorphologicalRuleDefinitions><LexicalEntries></LexicalEntries></Stratum></Strata>"#
            ),
        )
        .replace(
            r#"<PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>"#,
            r#"<PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech><PartOfSpeech id="posM"><Name>m</Name></PartOfSpeech>"#,
        );
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    (grammar, morpher)
}

/// Generates head `ePet` with the second-stratum suffix and the given compound members (PanGloss#1142).
fn generate_with_pos_suffix(order: &str, non_heads: &[&str]) -> Vec<String> {
    generate_pos(order, non_heads, true)
}

/// `generate_with_pos_suffix`, with or without the suffix.
fn generate_pos(order: &str, non_heads: &[&str], with_suffix: bool) -> Vec<String> {
    let (grammar, morpher) = pos_morpher(order);
    let entry = |id: &str| {
        LexEntryId(
            grammar
                .entries
                .iter()
                .position(|e| e.authored_id == id)
                .unwrap() as u32,
        )
    };
    let suf_rule = grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                grammar.morphemes[m.0 as usize]
                    .xml_key
                    .to_lowercase()
                    .contains("sufposonly")
            })
        })
        .expect("suffix rule");
    // The seed lists unapplications outermost first: the suffix is applied last, after the compounds.
    let mut seed = Vec::new();
    if with_suffix {
        seed.push(GenMorpheme::Rule(pg_grammar_model::model::MRuleId(
            suf_rule as u32,
        )));
    }
    seed.extend(non_heads.iter().map(|id| GenMorpheme::NonHead(entry(id))));
    let mut words = morpher.generate_words(entry("ePet"), &seed, FeatureStruct::EMPTY);
    words.sort();
    words
}

/// The word is whole-word parseable and generate must reproduce it: parse accepts `monpetuu` through the second rule, so generate keeps that rule whichever comes first (a divergence from C#, whose generate loses it when `rA` is listed first, machine report in `_briefs/pangloss/machine-1142.md`).
#[test]
fn generation_keeps_rules_that_differ_only_in_output() {
    assert!(
        generate_with_pos_suffix("rA", &["eNo"]).is_empty(),
        "the rule that outputs the first part of speech cannot take the second's suffix"
    );
    assert_eq!(generate_with_pos_suffix("rB", &["eNo"]), ["monpetuu"]);
    for order in ["rA rB", "rB rA"] {
        assert_eq!(
            generate_with_pos_suffix(order, &["eNo"]),
            ["monpetuu"],
            "order {order}"
        );
        let (_, morpher) = pos_morpher(order);
        assert_eq!(readings(&morpher, "monpetuu"), 1, "order {order}");
    }
}

/// A nested compound: the outer rule must be the second one, the inner may be either, and the same rule applied twice is one of the routes. All routes give one shape, so the full output set is that one word whichever rule order the grammar lists.
#[test]
fn generation_keeps_nested_rules_that_differ_only_in_output() {
    for order in ["rA rB", "rB rA"] {
        assert_eq!(
            generate_with_pos_suffix(order, &["eNo", "eSop"]),
            ["monsoppetuu", "monsuppetuu"],
            "order {order}"
        );
    }
    assert!(generate_with_pos_suffix("rA", &["eNo", "eSop"]).is_empty());
}

/// The same rule applied twice (the inner compound's output is the outer's head): every route has one shape, so the set is the two stem choices of `sop`.
#[test]
fn generation_applies_one_rule_twice() {
    assert_eq!(
        generate_pos("rA", &["eNo", "eSop"], false),
        ["monsoppet", "monsuppet"]
    );
}

/// Members reach synthesis from analysis as bare roots (an affix on a non-head never parses, as in C#), so the compounding rule is the only slot a consumed member carries. A one-level compound parses with one reading in either rule order.
#[test]
fn analysed_members_carry_only_the_compounding_rule() {
    for order in ["rA rB", "rB rA"] {
        let (_, morpher) = pos_morpher(order);
        assert_eq!(readings(&morpher, "moneepetuu"), 0, "order {order}");
        assert_eq!(readings(&morpher, "soppetuu"), 1, "order {order}");
    }
}

/// Controls: a root with no stem names is unaffected by any stated form, and a head root is judged by the whole word exactly as before (a head's `tim` needs a plural word, its `tum` is ruled out by one).
#[test]
fn controls_head_and_unnamed_roots_are_unchanged() {
    check(pl(), &[("petmon", 1), ("sup", 0)]);
    let xml = grammar_xml(&[rule("r", true, sg(), "", 1)], "r");
    let grammar = std::sync::Arc::new(load(&xml).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    // As a head TUM is whole-word checked: `tim` needs plural (suffix -ee), `tum` is ruled out by it.
    assert_eq!(readings(&morpher, "tum"), 1);
    assert_eq!(readings(&morpher, "tim"), 0);
    assert_eq!(readings(&morpher, "timee"), 1);
    assert_eq!(readings(&morpher, "tumee"), 0);
    // An unnamed non-head root under a stated form still parses.
    assert_eq!(readings(&morpher, "monpet"), 1);
}

/// Rows 4 and 5 need the member's own affixes (#905/#929, not merged): the member's own prefix marks plural or singular and decides the stem. The data path is ready (`nh.syn_fs` is the member's own features when the compound step unifies the rule's stated ones), so these turn on with #929.
#[test]
#[ignore = "needs #929: member affixes; tracked by sillsdev/PanGloss#929"]
fn row4_own_prefix_marks_plural_picks_the_plural_stem() {
    unimplemented!(
        "needs #929: m-tim parses and m-tum does not when the non-head's own prefix marks plural"
    );
}

#[test]
#[ignore = "needs #929: member affixes; tracked by sillsdev/PanGloss#929"]
fn row5_own_prefix_marks_singular_picks_the_default_stem() {
    unimplemented!(
        "needs #929: n-tum parses and n-tim does not when the non-head's own prefix marks singular"
    );
}
