//! English phrase patterns: slots and a cleaned gloss in, words in English order out.

use crate::meaning::{self as m, slot, Meaning};
use crate::word_forms::{self, inflect, lookup_keys, Exceptions, Form, HeadKind};

/// The phrase, and what of the meaning it does not say. The phrase stands only when nothing is left.
pub(crate) fn phrase(
    mut meaning: Meaning,
    gloss: &str,
    kind: HeadKind,
    exceptions: &Exceptions,
) -> (String, Meaning) {
    let text = match kind {
        HeadKind::Verb => verb(&mut meaning, gloss, exceptions),
        HeadKind::Noun => noun(&mut meaning, gloss, exceptions),
        HeadKind::Adjective => {
            let form = match meaning.take(slot::DEGREE) {
                m::COMPARATIVE => Some(Form::Comparative),
                m::SUPERLATIVE => Some(Form::Superlative),
                _ => None,
            };
            match form {
                Some(form) => inflect(gloss, form, kind, exceptions),
                None => gloss.to_string(),
            }
        }
    };
    (text, meaning)
}

/// A person to say a pronoun for; `person` 0 is nobody.
#[derive(Clone, Copy, Default)]
struct Who {
    person: u8,
    number: u8,
    gender: u8,
    clusivity: u8,
}

/// Takes one person with what its pronoun can say; a gender that no English word marks is taken too.
fn who(meaning: &mut Meaning, base: usize) -> Who {
    let person = meaning.take(base + slot::PERSON);
    if person == 0 {
        return Who::default();
    }
    let number = meaning.take(base + slot::NUMBER);
    let clusive = person == 1 && number >= m::PLURAL;
    Who {
        person,
        number,
        gender: meaning.take(base + slot::GENDER),
        clusivity: meaning.take_if(base + slot::CLUSIVITY, |_| clusive),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Subject,
    Object,
    Possessor,
    Reflexive,
}

fn pronoun(who: Who, case: Case) -> &'static str {
    let plural = who.number >= m::PLURAL;
    let words: [&str; 4] = match (who.person, plural) {
        (1, false) => ["I", "me", "my", "myself"],
        (1, true) => ["we", "us", "our", "ourselves"],
        (2, false) => ["you", "you", "your", "yourself"],
        (2, true) => ["you", "you", "your", "yourselves"],
        (_, true) => ["they", "them", "their", "themselves"],
        _ => match who.gender {
            m::MASCULINE => ["he", "him", "his", "himself"],
            m::FEMININE => ["she", "her", "her", "herself"],
            m::NEUTER => ["it", "it", "its", "itself"],
            _ => ["he/she", "him/her", "his/her", "himself/herself"],
        },
    };
    words[case as usize]
}

/// What English leaves unsaid about a person, in parentheses.
fn push_aside(out: &mut String, who: Who) {
    out.push_str(match who.number {
        m::DUAL => " (two)",
        m::PLURAL if who.person == 2 => " (pl)",
        _ => "",
    });
    out.push_str(match who.clusivity {
        m::INCLUSIVE => " (incl.)",
        m::EXCLUSIVE => " (excl.)",
        _ => "",
    });
}

fn push(out: &mut String, word: &str) {
    if !out.is_empty() && !word.is_empty() {
        out.push(' ');
    }
    out.push_str(word);
}

fn push_who(out: &mut String, who: Who, case: Case) {
    push(out, pronoun(who, case));
    push_aside(out, who);
}

fn be(form: Option<Form>, who: Who) -> &'static str {
    let plural = who.number >= m::PLURAL || who.person == 2;
    match form {
        Some(Form::Past) if plural => "were",
        Some(Form::Past) => "was",
        Some(Form::PastParticiple) => "been",
        Some(Form::PresentParticiple) => "being",
        Some(_) => "is",
        // The present; `be` itself is asked for after a helping verb.
        None if plural || who.person == 0 => "are",
        None if who.person == 1 => "am",
        None => "is",
    }
}

/// A gloss ending in one of these takes its object after it: "look at me".
const PREPOSITIONS: &[&str] = &[
    "about", "after", "against", "around", "at", "by", "for", "from", "in", "into", "like", "of",
    "on", "onto", "over", "to", "toward", "towards", "upon", "with", "without",
];

/// The verbs of a phrase from the first to the gloss, each in the form the one before it asks for.
fn verb(meaning: &mut Meaning, gloss: &str, exceptions: &Exceptions) -> String {
    let (gloss_neg, gloss) = match gloss.split_once(' ') {
        Some((first, rest)) if first.eq_ignore_ascii_case("not") && !rest.is_empty() => {
            (true, rest)
        }
        _ => (false, gloss),
    };
    let (head, rest) = gloss.split_once(' ').unwrap_or((gloss, ""));
    let is_be = head.eq_ignore_ascii_case("be");
    let prepositional = gloss
        .rsplit_once(' ')
        .is_some_and(|(_, last)| PREPOSITIONS.iter().any(|p| last.eq_ignore_ascii_case(p)));
    // "be angry me" is no English; "be angry with me" is.
    let takes_object = !is_be || prepositional;
    let mood = meaning.take(slot::MOOD);
    let imperative = mood == m::IMPERATIVE;
    let infinitive = mood == m::INFINITIVE;
    let indicative = mood == 0;

    let subject = match mood {
        m::INFINITIVE => Who::default(),
        // Only the person spoken to is commanded, and "you" is not said.
        m::IMPERATIVE => {
            let person = meaning.take_if(slot::WHO + slot::PERSON, |p| p == 2);
            let number = if person != 0 {
                // "you" has one form for every gender.
                meaning.take(slot::WHO + slot::GENDER);
                meaning.take(slot::WHO + slot::NUMBER)
            } else if meaning.get(slot::WHO + slot::PERSON) == 0 {
                meaning.take(slot::LOOSE_NUMBER)
            } else {
                0
            };
            Who {
                person,
                number,
                ..Who::default()
            }
        }
        _ => {
            if meaning.get(slot::WHO + slot::PERSON) != 0 {
                meaning.merge(slot::LOOSE_NUMBER, slot::WHO + slot::NUMBER);
                meaning.merge(slot::LOOSE_CLUSIVITY, slot::WHO + slot::CLUSIVITY);
            }
            who(meaning, slot::WHO)
        }
    };
    let named = !imperative && subject.person != 0;

    let tense = meaning.take_if(slot::TENSE, |tense| match mood {
        0 => true,
        m::CONDITIONAL | m::SUBJUNCTIVE => tense == m::PAST,
        _ => false,
    });
    let aspect = meaning.take_if(slot::ASPECT, |aspect| match mood {
        0 => match aspect {
            m::HABITUAL => tense != m::FUTURE,
            m::PERFECTIVE => tense == 0 || tense == m::PAST,
            _ => true,
        },
        // A past here is already said with `have`, which a perfect would need too.
        m::CONDITIONAL => aspect == m::PERFECT && tense == 0 || aspect == m::PROGRESSIVE,
        _ => false,
    });
    let tense = match tense {
        0 if aspect == m::PERFECTIVE => m::PAST,
        tense => tense,
    };
    let past = tense == m::PAST;
    let habitual = aspect == m::HABITUAL;

    // A negation that would read as a command, or before a bare "be", is not said.
    let negative = meaning.take_if(slot::NEGATION, |_| match mood {
        0 => !habitual && (named || !is_be && (past || tense == m::FUTURE)),
        m::CONDITIONAL | m::SUBJUNCTIVE => named,
        _ => true,
    }) != 0;
    let question = meaning.take_if(slot::QUESTION, |_| {
        indicative && named && !negative && !habitual
    }) != 0;

    let whom_person = meaning.get(slot::WHOM + slot::PERSON) != 0;
    let passive_says = !is_be && !whom_person && !habitual && !imperative && !infinitive;
    let reflexive_says = takes_object && !whom_person && (named || infinitive);
    let voice = meaning.take_if(slot::VOICE, |voice| match voice {
        m::PASSIVE => passive_says,
        _ => reflexive_says,
    });
    let whom = if !takes_object || voice != 0 {
        Who::default()
    } else {
        who(meaning, slot::WHOM)
    };

    let third = subject.person == 3 && subject.number <= m::SINGULAR;
    #[derive(Clone, Copy)]
    enum Helper {
        Have,
        Be,
        Passive,
    }
    let modal = match (mood, tense) {
        (m::IMPERATIVE | m::INFINITIVE, _) => "",
        (m::CONDITIONAL, _) => "would",
        (m::SUBJUNCTIVE, _) => "may",
        (_, m::FUTURE) => "will",
        (_, m::PAST) if habitual => "used to",
        _ => "",
    };
    // A past under a modal is said with `have`.
    let have = aspect == m::PERFECT || past && !indicative;
    let chain = [
        have.then_some(Helper::Have),
        (aspect == m::PROGRESSIVE).then_some(Helper::Be),
        (voice == m::PASSIVE).then_some(Helper::Passive),
    ];
    let finite = modal.is_empty() && !imperative && !infinitive;
    let mut words: Vec<String> = Vec::new();
    if !modal.is_empty() {
        words.push(modal.to_string());
    }
    // The form the next verb takes; `None` is the plain or present form.
    let mut form = None;
    let mut helped = false;
    for helper in chain.into_iter().flatten() {
        let first = !helped && finite;
        helped = true;
        if first {
            form = past.then_some(Form::Past);
        }
        words.push(match helper {
            Helper::Have => match form {
                Some(Form::Past | Form::PastParticiple) => "had",
                Some(Form::PresentParticiple) => "having",
                _ if first && third => "has",
                _ => "have",
            }
            .to_string(),
            _ if !first && form.is_none() => "be".to_string(),
            _ => be(form, subject).to_string(),
        });
        form = Some(match helper {
            Helper::Be => Form::PresentParticiple,
            _ => Form::PastParticiple,
        });
    }
    let main_first = !helped && finite;
    if main_first {
        form = if past {
            Some(Form::Past)
        } else {
            third.then_some(Form::ThirdSingular)
        };
    }
    // Negation and questions need a helping verb in front of any verb but `be`.
    let neg_do = negative || gloss_neg;
    if main_first && !is_be && (neg_do || question) {
        let support = match form {
            Some(Form::Past) => "did",
            Some(_) => "does",
            None => "do",
        };
        words.push(support.to_string());
        form = None;
    } else if imperative && neg_do {
        words.push("do".to_string());
    }
    // An object stands after the head word, so what follows the head waits for it.
    let has_object = voice == m::REFLEXIVE || whom.person != 0;
    let mut tail = String::new();
    if is_be {
        words.push(match form {
            // Without a subject a verb is bare, `be` too.
            None if !main_first || subject.person == 0 => "be".to_string(),
            _ => be(form, subject).to_string(),
        });
        words.push(rest.to_string());
    } else {
        let mut verb = match form {
            Some(form) => inflect(gloss, form, HeadKind::Verb, exceptions),
            None => gloss.to_string(),
        };
        let after_head = &gloss[word_forms::head(gloss, HeadKind::Verb).1..];
        if has_object && !prepositional && verb.ends_with(after_head) {
            verb.truncate(verb.len() - after_head.len());
            tail.push_str(after_head.trim_start());
        }
        words.push(verb);
    }

    let mut out = String::new();
    let mut words = words.into_iter();
    if question {
        push(&mut out, &words.next().unwrap_or_default());
    }
    if named {
        push_who(&mut out, subject, Case::Subject);
    }
    if infinitive {
        push(
            &mut out,
            if negative || gloss_neg {
                "not to"
            } else {
                "to"
            },
        );
        if negative && gloss_neg {
            push(&mut out, "not");
        }
    } else if neg_do && imperative {
        push(&mut out, &words.next().unwrap_or_default());
        push(&mut out, "not");
        if negative && gloss_neg {
            push(&mut out, "not");
        }
    }
    if habitual && !past {
        push(&mut out, "usually");
    }
    // `not` follows the first verb (or follows the subject in a negated question).
    let mut after_first = if question && gloss_neg && !negative {
        push(&mut out, "not");
        false
    } else {
        neg_do && !imperative && !infinitive
    };
    let mut extra_not = negative && gloss_neg && !imperative && !infinitive;
    for word in words {
        push(&mut out, &word);
        if std::mem::take(&mut after_first) {
            push(&mut out, "not");
            if std::mem::take(&mut extra_not) {
                push(&mut out, "not");
            }
        }
    }
    if imperative {
        push_aside(
            &mut out,
            Who {
                person: 2,
                ..subject
            },
        );
    }
    if voice == m::REFLEXIVE {
        if named {
            push_who(&mut out, subject, Case::Reflexive);
        } else {
            push(&mut out, "oneself");
        }
    }
    if whom.person != 0 {
        push_who(&mut out, whom, Case::Object);
    }
    push(&mut out, &tail);
    if question {
        out.push('?');
    }
    out
}

/// A gloss that names more than one already, which takes no plural ending.
fn already_plural(gloss: &str, exceptions: &Exceptions) -> bool {
    let keys = lookup_keys(gloss, HeadKind::Noun);
    if keys
        .iter()
        .any(|key| exceptions.get(key, Form::Plural).is_some())
    {
        return false;
    }
    let head = keys.last().map_or(gloss, String::as_str);
    matches!(head, "people" | "men" | "women" | "children")
        || head.ends_with('s')
            && !["ss", "us", "is"].iter().any(|end| head.ends_with(end))
            && !matches!(head, "gas" | "lens" | "atlas" | "canvas")
}

fn noun(meaning: &mut Meaning, gloss: &str, exceptions: &Exceptions) -> String {
    let mut out = String::new();
    push(
        &mut out,
        match meaning.take(slot::CASE) {
            m::LOCATIVE => "in",
            m::DATIVE | m::ALLATIVE => "to",
            m::INSTRUMENTAL => "with",
            m::ABLATIVE => "from",
            m::GENITIVE => "of",
            _ => "",
        },
    );
    // On a noun a person with no subject role is its owner; two that differ are a tie.
    if meaning.bare() {
        for at in [slot::PERSON, slot::NUMBER, slot::GENDER, slot::CLUSIVITY] {
            meaning.merge(slot::WHO + at, slot::OWNER + at);
        }
    }
    meaning.take(slot::NOUN_MARK);
    if meaning.get(slot::OWNER + slot::PERSON) != 0 {
        // A numberless owner takes the loose number (`["1", "PL"]` -> "our plank").
        if meaning.get(slot::OWNER + slot::NUMBER) == 0 {
            meaning.merge(slot::LOOSE_NUMBER, slot::OWNER + slot::NUMBER);
        }
        meaning.merge(slot::LOOSE_CLUSIVITY, slot::OWNER + slot::CLUSIVITY);
    }
    let owner = who(meaning, slot::OWNER);
    if owner.person != 0 {
        push_who(&mut out, owner, Case::Possessor);
    }
    let number = meaning.take(slot::LOOSE_NUMBER);
    let plural = number >= m::PLURAL && !already_plural(gloss, exceptions);
    if plural {
        push(
            &mut out,
            &inflect(gloss, Form::Plural, HeadKind::Noun, exceptions),
        );
    } else {
        push(&mut out, gloss);
    }
    if number == m::DUAL {
        out.push_str(" (two)");
    }
    if meaning.take_if(slot::POSSESSIVE, |_| owner.person == 0) != 0 {
        out.push_str(if out.ends_with('s') { "'" } else { "'s" });
    }
    out
}
