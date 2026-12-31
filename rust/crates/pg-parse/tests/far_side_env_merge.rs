//! End-to-end checks for merging adjacent far-side environment passes of one affix allomorph.

use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar::model::{AffixProcessRuleDef, MorphRuleDef};
use pg_parse::{Morpher, ParseOptions};

const STEM_ALLO: &str = "00000000-0000-0000-0000-000000000101";
const TARGET_ALLO: &str = "00000000-0000-0000-0000-000000000201";
const SIBLING_ALLO: &str = "00000000-0000-0000-0000-000000000251";

const POS_VERB: &str = "00000000-0000-0000-0000-00000000000c";
const SLOT_PRE2: &str = "00000000-0000-0000-0000-0000000000d0";
const SLOT_PRE1: &str = "00000000-0000-0000-0000-0000000000d1";
const SLOT_SUF1: &str = "00000000-0000-0000-0000-0000000000d2";
const SLOT_SUF2: &str = "00000000-0000-0000-0000-0000000000d3";

const MT_PREFIX: &str = "d7f713db-e8cf-11d3-9764-00c04f186933";
const MT_SUFFIX: &str = "d7f713dd-e8cf-11d3-9764-00c04f186933";
const MT_STEM: &str = "d7f713e5-e8cf-11d3-9764-00c04f186933";

const ENV_BEFORE_B: &str = "00000000-0000-0000-0000-000000000040";
const ENV_BEFORE_D: &str = "00000000-0000-0000-0000-000000000041";
const ENV_AFTER_B: &str = "00000000-0000-0000-0000-000000000042";
const ENV_AFTER_D: &str = "00000000-0000-0000-0000-000000000043";
const ENV_AFTER_A: &str = "00000000-0000-0000-0000-000000000044";
const ENV_AFTER_I: &str = "00000000-0000-0000-0000-000000000045";
const ENV_BEFORE_A: &str = "00000000-0000-0000-0000-000000000046";
const ENV_BEFORE_I: &str = "00000000-0000-0000-0000-000000000047";
const ENV_BEFORE_C: &str = "00000000-0000-0000-0000-000000000048";
const NC_CONS: &str = "00000000-0000-0000-0000-000000000050";
const ENV_INVALID: &str = "00000000-0000-0000-0000-0000000000ff";

fn phoneme_xml(idx: u32, ch: &str) -> String {
    let pg = format!("00000000-0000-0000-0000-0000000003{idx:02x}");
    let cg = format!("00000000-0000-0000-0000-0000000004{idx:02x}");
    format!(
        r#"<rt class="PhPhoneme" guid="{pg}" ownerguid="00000000-0000-0000-0000-000000000011"><Codes><objsur guid="{cg}" t="o" /></Codes><Name><AUni ws="en">{ch}</AUni></Name></rt><rt class="PhCode" guid="{cg}" ownerguid="{pg}"><Representation><AUni ws="fx">{ch}</AUni></Representation></rt>"#
    )
}

fn env_xml(guid: &str, name: &str, repr: &str) -> String {
    format!(
        r#"<rt class="PhEnvironment" guid="{guid}" ownerguid="00000000-0000-0000-0000-000000000004"><Name><AUni ws="en">{name}</AUni></Name><StringRepresentation><Str><Run ws="en">{repr}</Run></Str></StringRepresentation></rt>"#
    )
}

fn stem_xml(
    entry_guid: &str,
    allo_guid: &str,
    msa_guid: &str,
    sense_guid: &str,
    form: &str,
) -> String {
    format!(
        r#"<rt class="LexEntry" guid="{entry_guid}"><CitationForm><AUni ws="fx">{form}</AUni></CitationForm><LexemeForm><objsur guid="{allo_guid}" t="o" /></LexemeForm><MorphoSyntaxAnalyses><objsur guid="{msa_guid}" t="o" /></MorphoSyntaxAnalyses><Senses><objsur guid="{sense_guid}" t="o" /></Senses></rt><rt class="MoStemAllomorph" guid="{allo_guid}" ownerguid="{entry_guid}"><Form><AUni ws="fx">{form}</AUni></Form><IsAbstract val="False" /><MorphType><objsur guid="{MT_STEM}" t="r" /></MorphType></rt><rt class="MoStemMsa" guid="{msa_guid}" ownerguid="{entry_guid}"><PartOfSpeech><objsur guid="{POS_VERB}" t="r" /></PartOfSpeech></rt><rt class="LexSense" guid="{sense_guid}" ownerguid="{entry_guid}"><Gloss><AUni ws="en">{form}</AUni></Gloss><MorphoSyntaxAnalysis><objsur guid="{msa_guid}" t="r" /></MorphoSyntaxAnalysis></rt>"#
    )
}

fn affix_allo_xml(
    owner_guid: &str,
    allo_guid: &str,
    form: &str,
    morph_type: &str,
    envs: &[&str],
) -> String {
    let env_refs: String = envs
        .iter()
        .map(|g| format!(r#"<objsur guid="{g}" t="r" />"#))
        .collect();
    let phone_env = if envs.is_empty() {
        String::new()
    } else {
        format!("<PhoneEnv>{env_refs}</PhoneEnv>")
    };
    format!(
        r#"<rt class="MoAffixAllomorph" guid="{allo_guid}" ownerguid="{owner_guid}"><Form><AUni ws="fx">{form}</AUni></Form><IsAbstract val="False" />{phone_env}<MorphType><objsur guid="{morph_type}" t="r" /></MorphType></rt>"#
    )
}

struct AffixEntry<'a> {
    entry_guid: &'a str,
    msa_guid: &'a str,
    sense_guid: &'a str,
    slot_guid: &'a str,
    gloss: &'a str,
    lexeme_guid: &'a str,
    lexeme_xml: &'a str,
    alt_forms: &'a [(&'a str, String)],
}

fn affix_entry_xml(spec: AffixEntry<'_>) -> String {
    let AffixEntry {
        entry_guid,
        msa_guid,
        sense_guid,
        slot_guid,
        gloss,
        lexeme_guid,
        lexeme_xml,
        alt_forms,
    } = spec;
    let alt_refs: String = alt_forms
        .iter()
        .map(|(g, _)| format!(r#"<objsur guid="{g}" t="o" />"#))
        .collect();
    let alt_xml: String = alt_forms.iter().map(|(_, x)| x.as_str()).collect();
    let alternates = if alt_forms.is_empty() {
        String::new()
    } else {
        format!("<AlternateForms>{alt_refs}</AlternateForms>")
    };
    format!(
        r#"<rt class="LexEntry" guid="{entry_guid}"><CitationForm><AUni ws="fx">{gloss}</AUni></CitationForm><LexemeForm><objsur guid="{lexeme_guid}" t="o" /></LexemeForm>{alternates}<MorphoSyntaxAnalyses><objsur guid="{msa_guid}" t="o" /></MorphoSyntaxAnalyses><Senses><objsur guid="{sense_guid}" t="o" /></Senses></rt>{lexeme_xml}{alt_xml}<rt class="MoInflAffMsa" guid="{msa_guid}" ownerguid="{entry_guid}"><PartOfSpeech><objsur guid="{POS_VERB}" t="r" /></PartOfSpeech><Slots><objsur guid="{slot_guid}" t="r" /></Slots></rt><rt class="LexSense" guid="{sense_guid}" ownerguid="{entry_guid}"><Gloss><AUni ws="en">{gloss}</AUni></Gloss><MorphoSyntaxAnalysis><objsur guid="{msa_guid}" t="r" /></MorphoSyntaxAnalysis></rt>"#
    )
}

fn prohibition_xml(first: &str, rest: &str) -> String {
    format!(
        r#"<rt class="MoAlloAdhocProhib" guid="00000000-0000-0000-0000-0000000009a1"><Adjacency val="0" /><FirstAllomorph><objsur guid="{first}" t="r" /></FirstAllomorph><RestOfAllos><objsur guid="{rest}" t="r" /></RestOfAllos></rt>"#
    )
}

fn project_xml(extra_xml: &str) -> String {
    let phonemes = ["a", "i", "k", "s", "p", "b", "d", "t"];
    let phoneme_refs: String = (0..phonemes.len() as u32)
        .map(|i| format!(r#"<objsur guid="00000000-0000-0000-0000-0000000003{i:02x}" t="o" />"#))
        .collect();
    let phoneme_defs: String = phonemes
        .iter()
        .enumerate()
        .map(|(i, p)| phoneme_xml(i as u32, p))
        .collect();
    let cons_refs: String = (2..phonemes.len() as u32)
        .map(|i| format!(r#"<objsur guid="00000000-0000-0000-0000-0000000003{i:02x}" t="r" />"#))
        .collect();
    let nat_class_xml = format!(
        r#"<rt class="PhNCSegments" guid="{NC_CONS}" ownerguid="00000000-0000-0000-0000-000000000004"><Abbreviation><AUni ws="en">C</AUni></Abbreviation><Name><AUni ws="en">Cons</AUni></Name><Segments>{cons_refs}</Segments></rt>"#
    );
    let envs = [
        env_xml(ENV_BEFORE_B, "beforeB", "/_b"),
        env_xml(ENV_BEFORE_D, "beforeD", "/_d"),
        env_xml(ENV_AFTER_B, "afterB", "/b_"),
        env_xml(ENV_AFTER_D, "afterD", "/d_"),
        env_xml(ENV_AFTER_A, "afterA", "/a_"),
        env_xml(ENV_AFTER_I, "afterI", "/i_"),
        env_xml(ENV_BEFORE_A, "beforeA", "/_a"),
        env_xml(ENV_BEFORE_I, "beforeI", "/_i"),
        env_xml(ENV_BEFORE_C, "beforeC", "/_[C]"),
    ]
    .join("");
    let env_refs: String = [
        ENV_BEFORE_B,
        ENV_BEFORE_D,
        ENV_AFTER_B,
        ENV_AFTER_D,
        ENV_AFTER_A,
        ENV_AFTER_I,
        ENV_BEFORE_A,
        ENV_BEFORE_I,
        ENV_BEFORE_C,
    ]
    .iter()
    .map(|g| format!(r#"<objsur guid="{g}" t="o" />"#))
    .collect();
    let outer_affixes = [
        affix_entry_xml(AffixEntry {
            entry_guid: "00000000-0000-0000-0000-000000000500",
            msa_guid: "00000000-0000-0000-0000-000000000502",
            sense_guid: "00000000-0000-0000-0000-000000000503",
            slot_guid: SLOT_SUF2,
            gloss: "BA",
            lexeme_guid: "00000000-0000-0000-0000-000000000501",
            lexeme_xml: &affix_allo_xml(
                "00000000-0000-0000-0000-000000000500",
                "00000000-0000-0000-0000-000000000501",
                "ba",
                MT_SUFFIX,
                &[],
            ),
            alt_forms: &[],
        }),
        affix_entry_xml(AffixEntry {
            entry_guid: "00000000-0000-0000-0000-000000000510",
            msa_guid: "00000000-0000-0000-0000-000000000512",
            sense_guid: "00000000-0000-0000-0000-000000000513",
            slot_guid: SLOT_SUF2,
            gloss: "DA",
            lexeme_guid: "00000000-0000-0000-0000-000000000511",
            lexeme_xml: &affix_allo_xml(
                "00000000-0000-0000-0000-000000000510",
                "00000000-0000-0000-0000-000000000511",
                "da",
                MT_SUFFIX,
                &[],
            ),
            alt_forms: &[],
        }),
        affix_entry_xml(AffixEntry {
            entry_guid: "00000000-0000-0000-0000-000000000520",
            msa_guid: "00000000-0000-0000-0000-000000000522",
            sense_guid: "00000000-0000-0000-0000-000000000523",
            slot_guid: SLOT_SUF2,
            gloss: "TA",
            lexeme_guid: "00000000-0000-0000-0000-000000000521",
            lexeme_xml: &affix_allo_xml(
                "00000000-0000-0000-0000-000000000520",
                "00000000-0000-0000-0000-000000000521",
                "ta",
                MT_SUFFIX,
                &[],
            ),
            alt_forms: &[],
        }),
        affix_entry_xml(AffixEntry {
            entry_guid: "00000000-0000-0000-0000-000000000600",
            msa_guid: "00000000-0000-0000-0000-000000000602",
            sense_guid: "00000000-0000-0000-0000-000000000603",
            slot_guid: SLOT_PRE2,
            gloss: "PBA",
            lexeme_guid: "00000000-0000-0000-0000-000000000601",
            lexeme_xml: &affix_allo_xml(
                "00000000-0000-0000-0000-000000000600",
                "00000000-0000-0000-0000-000000000601",
                "ab",
                MT_PREFIX,
                &[],
            ),
            alt_forms: &[],
        }),
        affix_entry_xml(AffixEntry {
            entry_guid: "00000000-0000-0000-0000-000000000610",
            msa_guid: "00000000-0000-0000-0000-000000000612",
            sense_guid: "00000000-0000-0000-0000-000000000613",
            slot_guid: SLOT_PRE2,
            gloss: "PDA",
            lexeme_guid: "00000000-0000-0000-0000-000000000611",
            lexeme_xml: &affix_allo_xml(
                "00000000-0000-0000-0000-000000000610",
                "00000000-0000-0000-0000-000000000611",
                "ad",
                MT_PREFIX,
                &[],
            ),
            alt_forms: &[],
        }),
        affix_entry_xml(AffixEntry {
            entry_guid: "00000000-0000-0000-0000-000000000620",
            msa_guid: "00000000-0000-0000-0000-000000000622",
            sense_guid: "00000000-0000-0000-0000-000000000623",
            slot_guid: SLOT_PRE2,
            gloss: "PTA",
            lexeme_guid: "00000000-0000-0000-0000-000000000621",
            lexeme_xml: &affix_allo_xml(
                "00000000-0000-0000-0000-000000000620",
                "00000000-0000-0000-0000-000000000621",
                "at",
                MT_PREFIX,
                &[],
            ),
            alt_forms: &[],
        }),
    ]
    .join("");
    let stems = format!(
        "{}{}",
        stem_xml(
            "00000000-0000-0000-0000-000000000100",
            STEM_ALLO,
            "00000000-0000-0000-0000-000000000102",
            "00000000-0000-0000-0000-000000000103",
            "ka",
        ),
        stem_xml(
            "00000000-0000-0000-0000-000000000110",
            "00000000-0000-0000-0000-000000000111",
            "00000000-0000-0000-0000-000000000112",
            "00000000-0000-0000-0000-000000000113",
            "ki",
        ),
    );
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><languageproject version="7000072"><rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"><CurAnalysisWss><Uni>en</Uni></CurAnalysisWss><CurVernWss><Uni>fx</Uni></CurVernWss><LexDb><objsur guid="00000000-0000-0000-0000-000000000002" t="o" /></LexDb><MorphologicalData><objsur guid="00000000-0000-0000-0000-000000000003" t="o" /></MorphologicalData><MsFeatureSystem><objsur guid="00000000-0000-0000-0000-000000000006" t="o" /></MsFeatureSystem><PartsOfSpeech><objsur guid="00000000-0000-0000-0000-00000000000a" t="o" /></PartsOfSpeech><PhFeatureSystem><objsur guid="00000000-0000-0000-0000-000000000005" t="o" /></PhFeatureSystem><PhonologicalData><objsur guid="00000000-0000-0000-0000-000000000004" t="o" /></PhonologicalData></rt><rt class="LexDb" guid="00000000-0000-0000-0000-000000000002" ownerguid="00000000-0000-0000-0000-000000000001" /><rt class="FsFeatureSystem" guid="00000000-0000-0000-0000-000000000005" ownerguid="00000000-0000-0000-0000-000000000001" /><rt class="FsFeatureSystem" guid="00000000-0000-0000-0000-000000000006" ownerguid="00000000-0000-0000-0000-000000000001" /><rt class="CmPossibilityList" guid="00000000-0000-0000-0000-00000000000a" ownerguid="00000000-0000-0000-0000-000000000001"><Possibilities><objsur guid="{POS_VERB}" t="o" /></Possibilities></rt><rt class="PartOfSpeech" guid="{POS_VERB}" ownerguid="00000000-0000-0000-0000-00000000000a"><Abbreviation><AUni ws="en">v</AUni></Abbreviation><AffixSlots><objsur guid="{SLOT_PRE2}" t="o" /><objsur guid="{SLOT_PRE1}" t="o" /><objsur guid="{SLOT_SUF1}" t="o" /><objsur guid="{SLOT_SUF2}" t="o" /></AffixSlots><AffixTemplates><objsur guid="00000000-0000-0000-0000-00000000000e" t="o" /></AffixTemplates><Name><AUni ws="en">Verb</AUni></Name></rt><rt class="MoInflAffixSlot" guid="{SLOT_PRE2}" ownerguid="{POS_VERB}"><Name><AUni ws="en">Pre2</AUni></Name><Optional val="True" /></rt><rt class="MoInflAffixSlot" guid="{SLOT_PRE1}" ownerguid="{POS_VERB}"><Name><AUni ws="en">Pre1</AUni></Name><Optional val="True" /></rt><rt class="MoInflAffixSlot" guid="{SLOT_SUF1}" ownerguid="{POS_VERB}"><Name><AUni ws="en">Suf1</AUni></Name><Optional val="True" /></rt><rt class="MoInflAffixSlot" guid="{SLOT_SUF2}" ownerguid="{POS_VERB}"><Name><AUni ws="en">Suf2</AUni></Name><Optional val="True" /></rt><rt class="MoInflAffixTemplate" guid="00000000-0000-0000-0000-00000000000e" ownerguid="{POS_VERB}"><Disabled val="False" /><Final val="True" /><Name><AUni ws="en">T</AUni></Name><PrefixSlots><objsur guid="{SLOT_PRE2}" t="r" /><objsur guid="{SLOT_PRE1}" t="r" /></PrefixSlots><SuffixSlots><objsur guid="{SLOT_SUF1}" t="r" /><objsur guid="{SLOT_SUF2}" t="r" /></SuffixSlots></rt><rt class="MoMorphData" guid="00000000-0000-0000-0000-000000000003" ownerguid="00000000-0000-0000-0000-000000000001" /><rt class="PhPhonData" guid="00000000-0000-0000-0000-000000000004" ownerguid="00000000-0000-0000-0000-000000000001"><Environments>{env_refs}</Environments><NaturalClasses><objsur guid="{NC_CONS}" t="o" /></NaturalClasses><PhonemeSets><objsur guid="00000000-0000-0000-0000-000000000011" t="o" /></PhonemeSets></rt><rt class="PhPhonemeSet" guid="00000000-0000-0000-0000-000000000011" ownerguid="00000000-0000-0000-0000-000000000004"><BoundaryMarkers><objsur guid="00000000-0000-0000-0000-000000000013" t="o" /><objsur guid="00000000-0000-0000-0000-000000000014" t="o" /></BoundaryMarkers><Phonemes>{phoneme_refs}</Phonemes></rt><rt class="PhBdryMarker" guid="00000000-0000-0000-0000-000000000013" ownerguid="00000000-0000-0000-0000-000000000011"><Codes><objsur guid="00000000-0000-0000-0000-000000000015" t="o" /></Codes><Name><AUni ws="en">wb</AUni></Name></rt><rt class="PhCode" guid="00000000-0000-0000-0000-000000000015" ownerguid="00000000-0000-0000-0000-000000000013"><Representation><AUni ws="fx">#</AUni></Representation></rt><rt class="PhBdryMarker" guid="00000000-0000-0000-0000-000000000014" ownerguid="00000000-0000-0000-0000-000000000011"><Codes><objsur guid="00000000-0000-0000-0000-000000000016" t="o" /></Codes><Name><AUni ws="en">mb</AUni></Name></rt><rt class="PhCode" guid="00000000-0000-0000-0000-000000000016" ownerguid="00000000-0000-0000-0000-000000000014"><Representation><AUni ws="fx">+</AUni></Representation></rt>{phoneme_defs}{nat_class_xml}{envs}{stems}{outer_affixes}{extra_xml}</languageproject>"#
    )
}

fn compile_and_parse(extra_xml: &str) -> (std::sync::Arc<pg_grammar::model::Grammar>, Morpher) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.fwdata");
    std::fs::write(&path, project_xml(extra_xml)).unwrap();
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let (grammar, _warnings) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    (grammar, morpher)
}

fn target_rule<'a>(
    grammar: &'a pg_grammar::model::Grammar,
    gloss: &str,
) -> &'a AffixProcessRuleDef {
    grammar
        .mrules
        .iter()
        .find_map(|rule| match rule {
            MorphRuleDef::AffixProcess(def)
                if grammar.morphemes[def.morpheme.0 as usize].gloss.as_deref() == Some(gloss) =>
            {
                Some(def)
            }
            _ => None,
        })
        .expect("target affix rule present")
}

fn run(morpher: &Morpher, word: &str) -> (usize, usize) {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    assert!(!out.invalid_shape && !out.capped && !out.timed_out && !out.guessed);
    (out.structured.len(), out.work_steps)
}

#[test]
fn suffix_with_two_far_side_envs_merges_and_saves_work() {
    let merged_entry = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_D],
        ),
        alt_forms: &[],
    });
    let split_entry = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B],
        ),
        alt_forms: &[(
            SIBLING_ALLO,
            affix_allo_xml(
                "00000000-0000-0000-0000-000000000200",
                SIBLING_ALLO,
                "s",
                MT_SUFFIX,
                &[ENV_BEFORE_D],
            ),
        )],
    });

    let (merged_g, merged_m) = compile_and_parse(&merged_entry);
    let (split_g, split_m) = compile_and_parse(&split_entry);

    let merged_rule = target_rule(&merged_g, "TGT");
    let split_rule = target_rule(&split_g, "TGT");
    assert_eq!(merged_rule.allomorphs.len(), 1);
    assert_eq!(merged_rule.allomorphs[0].environments.len(), 2);
    assert_eq!(
        merged_rule.allomorphs[0].env_guids,
        vec![ENV_BEFORE_B, ENV_BEFORE_D]
    );
    assert_eq!(split_rule.allomorphs.len(), 2);

    for (word, expected) in [("kasba", 1), ("kasda", 1), ("kasta", 0)] {
        let (mc, ms) = run(&merged_m, word);
        let (sc, ss) = run(&split_m, word);
        assert_eq!(mc, expected, "{word} merged count");
        assert_eq!(sc, expected, "{word} split count");
        assert!(
            ms < ss,
            "{word}: merged steps {ms} should be < split steps {ss}"
        );
    }
}

#[test]
fn prefix_with_two_far_side_envs_merges_and_parses_both_contexts() {
    let entry = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_PRE1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "p",
            MT_PREFIX,
            &[ENV_AFTER_B, ENV_AFTER_D],
        ),
        alt_forms: &[],
    });
    let (grammar, morpher) = compile_and_parse(&entry);
    let rule = target_rule(&grammar, "TGT");
    assert_eq!(rule.allomorphs.len(), 1);
    assert_eq!(rule.allomorphs[0].environments.len(), 2);
    assert_eq!(rule.allomorphs[0].env_guids, vec![ENV_AFTER_B, ENV_AFTER_D]);
    assert_eq!(run(&morpher, "abpka").0, 1);
    assert_eq!(run(&morpher, "adpka").0, 1);
    assert_eq!(run(&morpher, "atpka").0, 0);
}

#[test]
fn near_side_envs_stay_split_and_mixed_preserves_order() {
    let near_only = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_AFTER_A, ENV_AFTER_I],
        ),
        alt_forms: &[],
    });
    let (g_near, m_near) = compile_and_parse(&near_only);
    assert_eq!(target_rule(&g_near, "TGT").allomorphs.len(), 2);
    assert_eq!(run(&m_near, "kasba").0, 1);
    assert_eq!(run(&m_near, "kisba").0, 1);

    let mixed_tail = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_D, ENV_AFTER_I],
        ),
        alt_forms: &[],
    });
    let (g_mixed, _) = compile_and_parse(&mixed_tail);
    let rule = target_rule(&g_mixed, "TGT");
    assert_eq!(rule.allomorphs.len(), 2);
    assert_eq!(
        rule.allomorphs[0].env_guids,
        vec![ENV_BEFORE_B, ENV_BEFORE_D]
    );
    assert_eq!(rule.allomorphs[1].env_guids, vec![ENV_AFTER_I]);
}

#[test]
fn free_fluctuation_and_adhoc_prohibition_remain_intact() {
    let dup_env = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_B],
        ),
        alt_forms: &[],
    });
    let (g_dup, m_dup) = compile_and_parse(&dup_env);
    assert_eq!(target_rule(&g_dup, "TGT").allomorphs.len(), 2);
    assert_eq!(run(&m_dup, "kasba").0, 2);

    // Alternate forms precede the lexeme form, so SIBLING sits immediately before TARGET.
    let sibling_ff = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_D],
        ),
        alt_forms: &[(
            SIBLING_ALLO,
            affix_allo_xml(
                "00000000-0000-0000-0000-000000000200",
                SIBLING_ALLO,
                "s",
                MT_SUFFIX,
                &[ENV_BEFORE_B],
            ),
        )],
    });
    let (g_ff, m_ff) = compile_and_parse(&sibling_ff);
    assert_eq!(target_rule(&g_ff, "TGT").allomorphs.len(), 3);
    assert_eq!(run(&m_ff, "kasba").0, 2);
    assert_eq!(run(&m_ff, "kasda").0, 1);

    // Same guard when the free-fluctuating sibling follows TARGET.
    let sibling_after = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: SIBLING_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            SIBLING_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_D],
        ),
        alt_forms: &[(
            TARGET_ALLO,
            affix_allo_xml(
                "00000000-0000-0000-0000-000000000200",
                TARGET_ALLO,
                "s",
                MT_SUFFIX,
                &[ENV_BEFORE_B, ENV_BEFORE_D],
            ),
        )],
    });
    let (g_after, m_after) = compile_and_parse(&sibling_after);
    assert_eq!(target_rule(&g_after, "TGT").allomorphs.len(), 3);
    assert_eq!(run(&m_after, "kasda").0, 2);
    assert_eq!(run(&m_after, "kasba").0, 1);

    let merged_entry = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_D],
        ),
        alt_forms: &[],
    });
    for (label, first, rest) in [
        ("stem first", STEM_ALLO, TARGET_ALLO),
        ("affix first", TARGET_ALLO, STEM_ALLO),
    ] {
        let xml = format!("{merged_entry}{}", prohibition_xml(first, rest));
        let (g, m) = compile_and_parse(&xml);
        assert_eq!(target_rule(&g, "TGT").allomorphs.len(), 1);
        assert_eq!(run(&m, "kasba").0, 0, "{label}: kasba must be prohibited");
        assert_eq!(run(&m, "kasda").0, 0, "{label}: kasda must be prohibited");
        assert_eq!(run(&m, "kisba").0, 1, "{label}: other stem remains allowed");
    }
}

#[test]
fn adjacent_sibling_runs_are_order_independent() {
    // [a1(e1), a1(e2), b1(e1), b1(e2)]: equal environment sets free-vary in both positions.
    let same_order = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_D],
        ),
        alt_forms: &[(
            SIBLING_ALLO,
            affix_allo_xml(
                "00000000-0000-0000-0000-000000000200",
                SIBLING_ALLO,
                "s",
                MT_SUFFIX,
                &[ENV_BEFORE_B, ENV_BEFORE_D],
            ),
        )],
    });
    let (_, m_same) = compile_and_parse(&same_order);
    assert_eq!(run(&m_same, "kasba").0, 2);
    assert_eq!(run(&m_same, "kasda").0, 2);

    // [a1(e2), a1(e1), b1(e1), b1(e2)]: reversed sibling order gives the same counts.
    let reversed = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_D, ENV_BEFORE_B],
        ),
        alt_forms: &[(
            SIBLING_ALLO,
            affix_allo_xml(
                "00000000-0000-0000-0000-000000000200",
                SIBLING_ALLO,
                "s",
                MT_SUFFIX,
                &[ENV_BEFORE_B, ENV_BEFORE_D],
            ),
        )],
    });
    let (g_rev, m_rev) = compile_and_parse(&reversed);
    assert_eq!(target_rule(&g_rev, "TGT").allomorphs.len(), 4);
    assert_eq!(run(&m_rev, "kasba").0, 2);
    assert_eq!(run(&m_rev, "kasda").0, 2);
}

#[test]
fn overlapping_far_side_envs_and_mixed_and_empty_env_orders() {
    // Both /_b and /_[C] match `kasba`; merged and split both yield one reading.
    let merged_overlap = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_BEFORE_C],
        ),
        alt_forms: &[],
    });
    let split_overlap = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B],
        ),
        alt_forms: &[(
            SIBLING_ALLO,
            affix_allo_xml(
                "00000000-0000-0000-0000-000000000200",
                SIBLING_ALLO,
                "s",
                MT_SUFFIX,
                &[ENV_BEFORE_C],
            ),
        )],
    });
    let (g_ov, m_ov) = compile_and_parse(&merged_overlap);
    let (_, m_split_ov) = compile_and_parse(&split_overlap);
    assert_eq!(target_rule(&g_ov, "TGT").allomorphs.len(), 1);
    assert_eq!(run(&m_ov, "kasba").0, 1);
    assert_eq!(run(&m_split_ov, "kasba").0, 1);

    // [near, far, far] -> [near, far+far]; [far, near, far] stays 3 passes.
    let near_first = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_AFTER_I, ENV_BEFORE_B, ENV_BEFORE_D],
        ),
        alt_forms: &[],
    });
    let (g_nf, _) = compile_and_parse(&near_first);
    let r_nf = target_rule(&g_nf, "TGT");
    assert_eq!(r_nf.allomorphs.len(), 2);
    assert_eq!(r_nf.allomorphs[0].env_guids, vec![ENV_AFTER_I]);
    assert_eq!(
        r_nf.allomorphs[1].env_guids,
        vec![ENV_BEFORE_B, ENV_BEFORE_D]
    );

    let interleaved = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_AFTER_I, ENV_BEFORE_D],
        ),
        alt_forms: &[],
    });
    let (g_il, _) = compile_and_parse(&interleaved);
    assert_eq!(target_rule(&g_il, "TGT").allomorphs.len(), 3);

    // An unresolved environment emits a blank unconstrained pass that must stay separate.
    let with_empty = affix_entry_xml(AffixEntry {
        entry_guid: "00000000-0000-0000-0000-000000000200",
        msa_guid: "00000000-0000-0000-0000-000000000202",
        sense_guid: "00000000-0000-0000-0000-000000000203",
        slot_guid: SLOT_SUF1,
        gloss: "TGT",
        lexeme_guid: TARGET_ALLO,
        lexeme_xml: &affix_allo_xml(
            "00000000-0000-0000-0000-000000000200",
            TARGET_ALLO,
            "s",
            MT_SUFFIX,
            &[ENV_BEFORE_B, ENV_INVALID],
        ),
        alt_forms: &[],
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.fwdata");
    std::fs::write(&path, project_xml(&with_empty)).unwrap();
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let out = pg_grammar::compile::compile_project(
        &snapshot,
        &pg_grammar::compile::CompileOptions::measure_only(),
    )
    .unwrap();
    let g_empty = std::sync::Arc::new(out.grammar);
    let m_empty = Morpher::new(g_empty.clone(), usize::MAX);
    let r_empty = target_rule(&g_empty, "TGT");
    assert_eq!(r_empty.allomorphs.len(), 2);
    assert!(r_empty.allomorphs[1].environments.is_empty());
    assert_eq!(run(&m_empty, "kasta").0, 1);
}
