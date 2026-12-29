//! English phrase patterns: slots and a cleaned gloss in, words in English order out.

use crate::meaning::{self as m, slot, Meaning};
use crate::word_forms::{inflect, Exceptions, Form, HeadKind};

const fn bits(slots: &[usize]) -> u32 {
    let (mut set, mut i) = (0, 0);
    while i < slots.len() {
        set |= 1 << slots[i];
        i += 1;
    }
    set
}

/// Whether the phrase of a head word of this kind has a place for all the slots in `filled`.
pub(crate) fn said(kind: HeadKind, filled: u32) -> bool {
    use slot::*;
    let places = match kind {
        HeadKind::Verb => bits(&[
            WHO_PERSON,
            WHO_NUMBER,
            WHOM_PERSON,
            WHOM_NUMBER,
            NUMBER,
            TENSE,
            ASPECT,
            MOOD,
            NEGATION,
            VOICE,
            QUESTION,
            CLUSIVITY,
            GENDER,
        ]),
        HeadKind::Noun => bits(&[
            WHO_PERSON,
            WHO_NUMBER,
            OWNER_PERSON,
            OWNER_NUMBER,
            NUMBER,
            POSSESSIVE,
            CASE,
            CLUSIVITY,
            GENDER,
        ]),
        HeadKind::Adjective => bits(&[NUMBER, DEGREE, GENDER]),
    };
    filled & !places == 0
}

/// The phrase, or `None` when two slots disagree.
pub(crate) fn phrase(
    meaning: &Meaning,
    gloss: &str,
    kind: HeadKind,
    exceptions: &Exceptions,
) -> Option<String> {
    let say = |form| inflect(gloss, form, kind, exceptions);
    Some(match kind {
        HeadKind::Verb => return verb(meaning, gloss, exceptions),
        HeadKind::Noun => noun(meaning, gloss, exceptions),
        HeadKind::Adjective => match meaning.get(slot::DEGREE) {
            m::COMPARATIVE => say(Form::Comparative),
            m::SUPERLATIVE => say(Form::Superlative),
            _ => gloss.to_string(),
        },
    })
}

/// A person and number to say a pronoun for; `person` 0 is nobody.
#[derive(Clone, Copy)]
struct Who {
    person: u8,
    number: u8,
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Subject,
    Object,
    Possessor,
    Reflexive,
}

fn pronoun(who: Who, case: Case, meaning: &Meaning) -> &'static str {
    let plural = who.number >= m::PLURAL;
    let words: [&str; 4] = match (who.person, plural) {
        (1, false) => ["I", "me", "my", "myself"],
        (1, true) => ["we", "us", "our", "ourselves"],
        (2, false) => ["you", "you", "your", "yourself"],
        (2, true) => ["you", "you", "your", "yourselves"],
        (_, true) => ["they", "them", "their", "themselves"],
        _ => match meaning.get(slot::GENDER) {
            m::MASCULINE => ["he", "him", "his", "himself"],
            m::FEMININE => ["she", "her", "her", "herself"],
            m::NEUTER => ["it", "it", "its", "itself"],
            _ => ["he/she", "him/her", "his/her", "himself/herself"],
        },
    };
    words[case as usize]
}

/// What English leaves unsaid about a person, in parentheses.
fn aside(who: Who, meaning: &Meaning) -> &'static str {
    match (who.person, who.number, meaning.get(slot::CLUSIVITY)) {
        (1, _, m::INCLUSIVE) => " (incl.)",
        (1, _, m::EXCLUSIVE) => " (excl.)",
        (_, m::DUAL, _) => " (two)",
        (2, m::PLURAL, _) => " (pl)",
        _ => "",
    }
}

fn push(out: &mut String, word: &str) {
    if !out.is_empty() && !word.is_empty() {
        out.push(' ');
    }
    out.push_str(word);
}

fn push_who(out: &mut String, who: Who, case: Case, meaning: &Meaning) {
    push(out, pronoun(who, case, meaning));
    out.push_str(aside(who, meaning));
}

/// The number that goes with a person: its own, or the one no person came with.
fn number_of(meaning: &Meaning, own: usize) -> Option<u8> {
    let (own, loose) = (meaning.get(own), meaning.get(slot::NUMBER));
    if own != 0 && loose != 0 && own != loose {
        return None;
    }
    Some(own.max(loose))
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

/// The verbs of a phrase from the first to the gloss, each in the form the one before it asks for.
fn verb(meaning: &Meaning, gloss: &str, exceptions: &Exceptions) -> Option<String> {
    let number = number_of(meaning, slot::WHO_NUMBER)?;
    let mood = meaning.get(slot::MOOD);
    let aspect = meaning.get(slot::ASPECT);
    let tense = match meaning.get(slot::TENSE) {
        0 if aspect == m::PERFECTIVE => m::PAST,
        tense => tense,
    };
    let past = tense == m::PAST;
    let mut who = Who {
        person: meaning.get(slot::WHO_PERSON),
        number,
    };
    if who.person == 0 && number != 0 {
        who.person = 3;
    }
    let negative = meaning.get(slot::NEGATION) != 0;
    let question = meaning.get(slot::QUESTION) != 0;
    let third = who.person == 3 && who.number <= m::SINGULAR;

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
        (_, m::PAST) if aspect == m::HABITUAL => "used to",
        _ => "",
    };
    // A past under a modal is said with `have`.
    let have = aspect == m::PERFECT || past && matches!(mood, m::CONDITIONAL | m::SUBJUNCTIVE);
    let chain = [
        have.then_some(Helper::Have),
        (aspect == m::PROGRESSIVE).then_some(Helper::Be),
        (meaning.get(slot::VOICE) == m::PASSIVE).then_some(Helper::Passive),
    ];
    let (head, rest) = gloss.split_once(' ').unwrap_or((gloss, ""));
    let is_be = head == "be";
    let finite = modal.is_empty() && !matches!(mood, m::IMPERATIVE | m::INFINITIVE);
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
            _ => be(form, who).to_string(),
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
    if main_first && !is_be && (negative || question) {
        let support = match form {
            Some(Form::Past) => "did",
            Some(_) => "does",
            None => "do",
        };
        words.push(support.to_string());
        form = None;
    } else if mood == m::IMPERATIVE && negative {
        words.push("do".to_string());
    }
    words.push(match form {
        _ if is_be => {
            let mut said = match form {
                // Without a subject a verb is bare, `be` too.
                None if !main_first || who.person == 0 => "be".to_string(),
                _ => be(form, who).to_string(),
            };
            push(&mut said, rest);
            said
        }
        Some(form) => inflect(gloss, form, HeadKind::Verb, exceptions),
        None => gloss.to_string(),
    });

    let mut out = String::new();
    let subject = match mood {
        m::IMPERATIVE if who.person != 1 && who.person != 3 => None,
        m::IMPERATIVE => Some(Case::Object),
        m::INFINITIVE => None,
        _ => (who.person != 0).then_some(Case::Subject),
    };
    let mut words = words.into_iter();
    if question && mood != m::IMPERATIVE && mood != m::INFINITIVE {
        push(&mut out, &words.next().unwrap_or_default());
    }
    if mood == m::IMPERATIVE && subject.is_some() {
        push(&mut out, "let");
    }
    if let Some(case) = subject {
        push_who(&mut out, who, case, meaning);
    }
    if mood == m::INFINITIVE {
        push(&mut out, if negative { "not to" } else { "to" });
    } else if negative && mood == m::IMPERATIVE {
        push(&mut out, &words.next().unwrap_or_default());
        push(&mut out, "not");
    }
    if aspect == m::HABITUAL && !past {
        push(&mut out, "usually");
    }
    // `not` follows the first verb; a question has already taken it.
    let mut after_first = negative && !matches!(mood, m::IMPERATIVE | m::INFINITIVE);
    if after_first && question {
        push(&mut out, "not");
        after_first = false;
    }
    for word in words {
        let (first, more) = word.split_once(' ').unwrap_or((&word, ""));
        if after_first {
            push(&mut out, first);
            push(&mut out, "not");
            push(&mut out, more);
            after_first = false;
        } else {
            push(&mut out, &word);
        }
    }
    if mood == m::IMPERATIVE && subject.is_none() && who.number == m::PLURAL {
        out.push_str(" (pl)");
    }
    if meaning.get(slot::VOICE) == m::REFLEXIVE {
        if who.person == 0 {
            push(&mut out, "oneself");
        } else {
            push_who(&mut out, who, Case::Reflexive, meaning);
        }
    }
    let whom = Who {
        person: meaning.get(slot::WHOM_PERSON),
        number: meaning.get(slot::WHOM_NUMBER),
    };
    if whom.person != 0 || whom.number != 0 {
        push_who(&mut out, whom, Case::Object, meaning);
    }
    if question {
        out.push('?');
    }
    Some(out)
}

/// A gloss that names more than one already, which takes no plural ending.
fn already_plural(gloss: &str) -> bool {
    let last = gloss.rsplit(' ').next().unwrap_or(gloss);
    matches!(last, "people" | "men" | "women" | "children")
        || last.ends_with('s') && !["ss", "us", "is"].iter().any(|end| last.ends_with(end))
}

fn noun(meaning: &Meaning, gloss: &str, exceptions: &Exceptions) -> String {
    let mut out = String::new();
    push(
        &mut out,
        match meaning.get(slot::CASE) {
            m::LOCATIVE => "in",
            m::DATIVE | m::ALLATIVE => "to",
            m::INSTRUMENTAL => "with",
            m::ABLATIVE => "from",
            m::GENITIVE => "of",
            _ => "",
        },
    );
    // On a noun a person is its owner.
    let owned = |person, number| {
        let who = Who {
            person: meaning.get(person),
            number: meaning.get(number),
        };
        (who.person != 0 || who.number != 0).then_some(who)
    };
    let who_owns = owned(slot::OWNER_PERSON, slot::OWNER_NUMBER)
        .or_else(|| owned(slot::WHO_PERSON, slot::WHO_NUMBER));
    if let Some(who) = who_owns {
        push_who(&mut out, who, Case::Possessor, meaning);
    }
    let number = meaning.get(slot::NUMBER);
    if number >= m::PLURAL && !already_plural(gloss) {
        let plural = inflect(gloss, Form::Plural, HeadKind::Noun, exceptions);
        push(&mut out, &plural);
    } else {
        push(&mut out, gloss);
    }
    if number == m::DUAL {
        out.push_str(" (two)");
    }
    if meaning.get(slot::POSSESSIVE) != 0 && who_owns.is_none() {
        out.push_str("'s");
    }
    out
}
