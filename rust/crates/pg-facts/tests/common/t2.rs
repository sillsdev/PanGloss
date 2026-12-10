use pg_snapshot::lexicon::Msa;
use pg_snapshot::morphology::{AffixSlot, AffixTemplate, MorphType, PartOfSpeech};
use pg_snapshot::phonology::Phoneme;
use pg_snapshot::Snapshot;

use super::base::*;

pub fn t2_snapshot() -> Snapshot {
    // Mirrors the T2 lomi gold's ordinary suffix slots and affix forms.
    let mut source = snapshot();
    let slots = |category_guid: &str, values: &[(&str, &str, bool)]| PartOfSpeech {
        guid: category_guid.into(),
        name: if category_guid == POS { "Noun" } else { "Verb" }.into(),
        abbreviation: if category_guid == POS { "n" } else { "v" }.into(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: values
            .iter()
            .map(|(guid, name, optional)| AffixSlot {
                guid: (*guid).into(),
                name: (*name).into(),
                optional: *optional,
            })
            .collect(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    let mut noun = slots(
        POS,
        &[
            (T2_SLOT_CLASS, "Noun class", false),
            (T2_SLOT_NUMBER, "Number", true),
            (T2_SLOT_CASE, "Case", true),
        ],
    );
    noun.affix_templates.push(AffixTemplate {
        guid: T2_TEMPLATE_NOUN.into(),
        name: "Noun suffixes".into(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec![
            T2_SLOT_CLASS.into(),
            T2_SLOT_NUMBER.into(),
            T2_SLOT_CASE.into(),
        ],
        is_final: true,
    });
    let mut verb = slots(
        POS_VERB,
        &[
            (T2_SLOT_TENSE, "Tense", true),
            (T2_SLOT_PERSON, "Person", true),
        ],
    );
    verb.affix_templates.push(AffixTemplate {
        guid: T2_TEMPLATE_VERB.into(),
        name: "Verb suffixes".into(),
        disabled: false,
        prefix_slots: Vec::new(),
        suffix_slots: vec![T2_SLOT_TENSE.into(), T2_SLOT_PERSON.into()],
        is_final: true,
    });
    source.morphology.parts_of_speech = vec![noun, verb];
    source.morphology.adhoc_prohibitions.clear();

    let msa = |guid: &str, category: &str, slot: &str| Msa::Inflectional {
        guid: guid.into(),
        part_of_speech: Some(category.into()),
        slots: vec![slot.into()],
        features: None,
        exception_features: Vec::new(),
    };
    let mut class_marker = entry(
        T2_ENTRY_CLASS,
        "00000000-0000-0000-0000-000000000077",
        allomorph(T2_ALLO_CLASS_A, MorphType::Suffix, "na"),
        msa(T2_MSA_CLASS, POS, T2_SLOT_CLASS),
        "NCL",
    );
    class_marker
        .allomorphs
        .push(allomorph(T2_ALLO_CLASS_B, MorphType::Suffix, "ta"));
    let mut tense = entry(
        T2_ENTRY_TENSE,
        "00000000-0000-0000-0000-000000000078",
        allomorph(T2_ALLO_TENSE_VOWEL, MorphType::Suffix, "ka"),
        msa(T2_MSA_TENSE, POS_VERB, T2_SLOT_TENSE),
        "PST",
    );
    tense
        .allomorphs
        .push(allomorph(T2_ALLO_TENSE_CONSONANT, MorphType::Suffix, "uka"));
    source.lexicon.entries = vec![
        entry(
            T2_ENTRY_NOUN_ROOT,
            "00000000-0000-0000-0000-000000000079",
            allomorph(
                "00000000-0000-0000-0000-000000000080",
                MorphType::Root,
                "kuma",
            ),
            Msa::Stem {
                guid: "00000000-0000-0000-0000-000000000081".into(),
                part_of_speech: Some(POS.into()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            },
            "sandal",
        ),
        entry(
            T2_ENTRY_VERB_ROOT,
            "00000000-0000-0000-0000-000000000082",
            allomorph(
                "00000000-0000-0000-0000-000000000083",
                MorphType::Root,
                "aga",
            ),
            Msa::Stem {
                guid: "00000000-0000-0000-0000-000000000084".into(),
                part_of_speech: Some(POS_VERB.into()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            },
            "to swim",
        ),
        class_marker,
        entry(
            T2_ENTRY_NUMBER,
            "00000000-0000-0000-0000-000000000085",
            allomorph(T2_ALLO_NUMBER, MorphType::Suffix, "ri"),
            msa(T2_MSA_NUMBER, POS, T2_SLOT_NUMBER),
            "PL",
        ),
        entry(
            T2_ENTRY_CASE,
            "00000000-0000-0000-0000-000000000086",
            allomorph(T2_ALLO_CASE, MorphType::Suffix, "de"),
            msa(T2_MSA_CASE, POS, T2_SLOT_CASE),
            "LOC",
        ),
        tense,
        entry(
            T2_ENTRY_PERSON,
            "00000000-0000-0000-0000-000000000087",
            allomorph(T2_ALLO_PERSON, MorphType::Suffix, "mi"),
            msa(T2_MSA_PERSON, POS_VERB, T2_SLOT_PERSON),
            "1SG",
        ),
    ];
    for entry in &mut source.lexicon.entries {
        for allomorph in &mut entry.allomorphs {
            for form in &mut allomorph.forms {
                form.ws = "qac".into();
            }
        }
    }
    source.phonology.phonemes = ["a", "d", "e", "g", "i", "k", "m", "n", "r", "t", "u"]
        .into_iter()
        .enumerate()
        .map(|(index, representation)| Phoneme {
            guid: format!("00000000-0000-0000-0000-0000000001{:02}", index + 20),
            name: representation.into(),
            representations: vec![ws("qac", representation)],
            features: None,
            basic_ipa_symbol: None,
        })
        .collect();
    source.project.vernacular_writing_systems = vec!["qac".into()];
    source.project.name = "T2 lomi projection fixture".into();
    source
}
