//! Adapter delegating legacy `Meaning` phrases to `meaning_to_node` -> `realize_node`.

use crate::meaning::{self as m, slot, Meaning};
use crate::meaning_node::{GlossLookup, LexHead, PosCat, RealizationTier};
use crate::node_builder::meaning_to_node;
use crate::realize::realize_node;
use crate::word_forms::{Exceptions, HeadKind};

struct SingleGloss<'a>(&'a str);

impl GlossLookup for SingleGloss<'_> {
    fn gloss_of(&self, _head: &LexHead) -> Option<String> {
        Some(self.0.to_string())
    }
}

/// The phrase, and what of the meaning it does not say. The phrase stands only when nothing is left.
pub(crate) fn phrase(
    mut meaning: Meaning,
    gloss: &str,
    kind: HeadKind,
    exceptions: &Exceptions,
) -> (String, Meaning) {
    let head_pos = match kind {
        HeadKind::Verb => PosCat::Verb,
        HeadKind::Noun => PosCat::Noun,
        HeadKind::Adjective => PosCat::Adjective,
    };
    if kind == HeadKind::Noun {
        if meaning.bare() {
            for at in [slot::PERSON, slot::NUMBER, slot::GENDER, slot::CLUSIVITY] {
                meaning.merge(slot::WHO + at, slot::OWNER + at);
            }
        }
        if meaning.get(slot::OWNER + slot::PERSON) != 0 {
            if meaning.get(slot::OWNER + slot::NUMBER) == 0 {
                meaning.merge(slot::LOOSE_NUMBER, slot::OWNER + slot::NUMBER);
            }
            meaning.merge(slot::LOOSE_CLUSIVITY, slot::OWNER + slot::CLUSIVITY);
        }
    }
    let head = LexHead {
        entry: String::new(),
        msa: None,
        sense_id: None,
        complex_form_id: None,
        is_proper_name: false,
        root_key: None,
    };
    let built = meaning_to_node(head, head_pos, &meaning);
    let result = realize_node(&built.node, &SingleGloss(gloss), exceptions);

    if !built.conflicts.is_empty()
        || !result.unconsumed.is_empty()
        || result.tier == RealizationTier::Tier3Fallback
    {
        // Consume valid imperative/infinitive mood so only the incompatible piece is `NotComposed`.
        if kind == HeadKind::Verb && !built.conflicts.is_empty() {
            return (result.text, meaning);
        }
        if kind == HeadKind::Verb {
            let mood = meaning.get(slot::MOOD);
            if matches!(mood, m::IMPERATIVE | m::INFINITIVE)
                && (meaning.get(slot::TENSE) != 0
                    || meaning.get(slot::ASPECT) != 0
                    || meaning.get(slot::QUESTION) != 0)
            {
                meaning.take(slot::MOOD);
                if meaning.get(slot::NEGATION) != 0 {
                    meaning.take(slot::NEGATION);
                }
            }
        }
        return (result.text, meaning);
    }

    // Clear only slots realized for this category so unrepresented slots remain in `left`.
    consume_legacy_slots(&mut meaning, kind, gloss);
    (result.text, meaning)
}

fn consume_legacy_slots(meaning: &mut Meaning, kind: HeadKind, gloss: &str) {
    match kind {
        HeadKind::Verb => consume_verb_slots(meaning, gloss),
        HeadKind::Noun => consume_noun_slots(meaning),
        HeadKind::Adjective => {
            meaning.take(slot::DEGREE);
        }
    }
}

fn consume_verb_slots(meaning: &mut Meaning, gloss: &str) {
    let imperative = meaning.get(slot::MOOD) == m::IMPERATIVE;
    let infinitive = meaning.get(slot::MOOD) == m::INFINITIVE;
    let subjunctive = meaning.get(slot::MOOD) == m::SUBJUNCTIVE;
    let conditional = meaning.get(slot::MOOD) == m::CONDITIONAL;
    let passive = meaning.get(slot::VOICE) == m::PASSIVE;
    let reflexive = meaning.get(slot::VOICE) == m::REFLEXIVE;
    let is_be = gloss == "be" || gloss.starts_with("be ");
    let prepositional = is_be && crate::realize_helpers::is_prepositional_verb(gloss);
    let gloss_neg = gloss.starts_with("not ") || gloss.starts_with("don't ");

    let has_who_person = meaning.get(slot::WHO + slot::PERSON) != 0;
    let loose_num = meaning.get(slot::LOOSE_NUMBER);
    let loose_clus = meaning.get(slot::LOOSE_CLUSIVITY);

    // Imperative takes only 2nd person (with optional number) or no person.
    if imperative {
        if meaning.get(slot::WHO + slot::PERSON) == 2 {
            meaning.take(slot::WHO + slot::PERSON);
            meaning.take(slot::WHO + slot::NUMBER);
            meaning.take(slot::WHO + slot::GENDER);
        } else if !has_who_person {
            // Bare imperative
        } else {
            return;
        }
    } else if has_who_person && !infinitive {
        let person = meaning.take(slot::WHO + slot::PERSON);
        let number = meaning.take(slot::WHO + slot::NUMBER);
        let number = if number == 0 && loose_num != 0 {
            meaning.take(slot::LOOSE_NUMBER)
        } else {
            number
        };
        if number == loose_num && loose_num != 0 {
            meaning.take(slot::LOOSE_NUMBER);
        }
        let clusive = person == 1 && number >= m::PLURAL;
        let _ = meaning.take(slot::WHO + slot::GENDER);
        let own_clus = meaning.take_if(slot::WHO + slot::CLUSIVITY, |_| clusive);
        if clusive && (own_clus == 0 || own_clus == loose_clus) && loose_clus != 0 {
            meaning.take(slot::LOOSE_CLUSIVITY);
        }
    } else if infinitive && !has_who_person {
        // Bare infinitive
    } else if has_who_person && infinitive {
        return;
    }

    let named = !imperative && !infinitive && has_who_person;
    let tense = meaning.get(slot::TENSE);
    let aspect = meaning.get(slot::ASPECT);
    let neg = meaning.get(slot::NEGATION) != 0;
    let question = meaning.get(slot::QUESTION) != 0;
    let has_modal_mood = subjunctive || conditional;

    // Loose number/clusivity cannot be taken without a subject.
    if (meaning.get(slot::LOOSE_NUMBER) != 0 || meaning.get(slot::LOOSE_CLUSIVITY) != 0) && !named {
        return;
    }

    // Legacy refusal: bare negation or bare/negated question without a supported pattern.
    if question && (!named || neg || has_modal_mood || imperative || infinitive) {
        return;
    }
    if (neg || gloss_neg) && !named && !imperative && !infinitive {
        return;
    }
    // Imperative/infinitive consume their own mood even if an incompatible tense/aspect/question remains.
    if (imperative || infinitive) && (tense != 0 || aspect != 0 || question) {
        meaning.take(slot::MOOD);
        if neg || gloss_neg {
            meaning.take(slot::NEGATION);
        }
        return;
    }

    // Take TAM + voice.
    if tense != 0 && !(has_modal_mood && (tense != m::PAST || aspect == m::PERFECT)) {
        meaning.take(slot::TENSE);
    }
    if aspect != 0
        && !(aspect == m::PERFECTIVE && (has_modal_mood || (tense != 0 && tense != m::PAST)))
        && !(aspect == m::HABITUAL
            && (tense == m::FUTURE || (tense == m::PAST && (question || neg || has_modal_mood))))
    {
        meaning.take(slot::ASPECT);
    }
    if meaning.get(slot::MOOD) != 0 {
        meaning.take(slot::MOOD);
    }
    if meaning.get(slot::NEGATION) != 0 {
        meaning.take(slot::NEGATION);
    }
    if meaning.get(slot::QUESTION) != 0 {
        meaning.take(slot::QUESTION);
    }
    if passive || reflexive {
        if passive && is_be {
            return;
        }
        meaning.take(slot::VOICE);
    }

    // Object person is consumed when active, non-reflexive, and verb takes an object.
    if !passive && !reflexive && (!is_be || prepositional) {
        let obj_person = meaning.get(slot::WHOM + slot::PERSON);
        if obj_person != 0 {
            let obj_num = meaning.take(slot::WHOM + slot::NUMBER);
            meaning.take(slot::WHOM + slot::PERSON);
            meaning.take(slot::WHOM + slot::GENDER);
            meaning.take_if(slot::WHOM + slot::CLUSIVITY, |_| {
                obj_person == 1 && obj_num >= m::PLURAL
            });
        }
    }
}

fn consume_noun_slots(meaning: &mut Meaning) {
    meaning.take(slot::NOUN_MARK);
    meaning.take(slot::LOOSE_NUMBER);
    meaning.take(slot::CASE);
    let loose_clus = meaning.get(slot::LOOSE_CLUSIVITY);
    let owner_base = if meaning.get(slot::OWNER + slot::PERSON) != 0 {
        Some(slot::OWNER)
    } else if meaning.bare() && meaning.get(slot::WHO + slot::PERSON) != 0 {
        Some(slot::WHO)
    } else {
        None
    };
    if let Some(base) = owner_base {
        let person = meaning.take(base + slot::PERSON);
        let number = meaning.take(base + slot::NUMBER);
        let clusive = person == 1 && number >= m::PLURAL;
        meaning.take(base + slot::GENDER);
        let own_clus = meaning.take_if(base + slot::CLUSIVITY, |_| clusive);
        if clusive && (own_clus == 0 || own_clus == loose_clus) && loose_clus != 0 {
            meaning.take(slot::LOOSE_CLUSIVITY);
        }
    }
    meaning.take(slot::POSSESSIVE);
}
