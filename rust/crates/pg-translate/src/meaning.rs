//! The Leipzig and FieldWorks catalog labels of a word's affixes as typed slots, in no language.

/// The slots, as indexes into [`Meaning`]; a set of them is one bit each.
pub(crate) mod slot {
    pub const WHO_PERSON: usize = 0;
    pub const WHO_NUMBER: usize = 1;
    pub const WHOM_PERSON: usize = 2;
    pub const WHOM_NUMBER: usize = 3;
    pub const OWNER_PERSON: usize = 4;
    pub const OWNER_NUMBER: usize = 5;
    /// A number that no person or role goes with.
    pub const NUMBER: usize = 6;
    pub const TENSE: usize = 7;
    pub const ASPECT: usize = 8;
    pub const MOOD: usize = 9;
    pub const NEGATION: usize = 10;
    pub const VOICE: usize = 11;
    pub const POSSESSIVE: usize = 12;
    pub const CASE: usize = 13;
    pub const DEGREE: usize = 14;
    pub const QUESTION: usize = 15;
    pub const CLUSIVITY: usize = 16;
    pub const GENDER: usize = 17;
    pub const COUNT: usize = 18;
}

// A slot's values start at 1; 0 is an empty slot.
pub(crate) const SINGULAR: u8 = 1;
pub(crate) const PLURAL: u8 = 2;
pub(crate) const DUAL: u8 = 3;
pub(crate) const PAST: u8 = 1;
pub(crate) const PRESENT: u8 = 2;
pub(crate) const FUTURE: u8 = 3;
pub(crate) const PERFECT: u8 = 1;
pub(crate) const PROGRESSIVE: u8 = 2;
pub(crate) const HABITUAL: u8 = 3;
pub(crate) const PERFECTIVE: u8 = 4;
pub(crate) const IMPERATIVE: u8 = 1;
pub(crate) const SUBJUNCTIVE: u8 = 2;
pub(crate) const CONDITIONAL: u8 = 3;
pub(crate) const INFINITIVE: u8 = 4;
pub(crate) const PASSIVE: u8 = 1;
pub(crate) const REFLEXIVE: u8 = 2;
pub(crate) const LOCATIVE: u8 = 1;
pub(crate) const DATIVE: u8 = 2;
pub(crate) const INSTRUMENTAL: u8 = 3;
pub(crate) const ABLATIVE: u8 = 4;
pub(crate) const ALLATIVE: u8 = 5;
pub(crate) const GENITIVE: u8 = 6;
pub(crate) const COMPARATIVE: u8 = 1;
pub(crate) const SUPERLATIVE: u8 = 2;
pub(crate) const INCLUSIVE: u8 = 1;
pub(crate) const EXCLUSIVE: u8 = 2;
pub(crate) const MASCULINE: u8 = 1;
pub(crate) const FEMININE: u8 = 2;
pub(crate) const NEUTER: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Unsaid,
    Who,
    Whom,
    Owner,
}

/// The slots that labels fill.
#[derive(Debug, Clone, Default)]
pub(crate) struct Meaning {
    slots: [u8; slot::COUNT],
    tie: bool,
}

impl Meaning {
    /// What one gloss made of labels says, or `None` when any part of it is not a known label.
    pub(crate) fn of(gloss: &str) -> Option<Meaning> {
        let mut meaning = Meaning::default();
        let (mut person, mut number, mut role) = (0, 0, Role::Unsaid);
        let (mut class, mut gender, mut any) = (false, 0, false);
        for part in gloss.split(['.', '-', '_', ':', ' ', '+']) {
            let upper = part.to_ascii_uppercase();
            let mut part = upper.as_str();
            let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits > 0 {
                // A number on its own after a person or number is a noun class, not a second person.
                let numbered = digits == part.len() && (person != 0 || number != 0);
                match &part[..digits] {
                    _ if numbered => class = true,
                    "1" => person = 1,
                    "2" => person = 2,
                    "3" => person = 3,
                    _ => class = true,
                }
                part = part[digits..].trim_start_matches('/');
                any = true;
                if part
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .is_empty()
                {
                    class |= !part.is_empty();
                    continue;
                }
            }
            if part.is_empty() {
                continue;
            }
            any = true;
            match part {
                "SG" => number = SINGULAR,
                "PL" => number = PLURAL,
                "DU" => number = DUAL,
                "SBJ" | "SUBJ" => role = Role::Who,
                "OBJ" => role = Role::Whom,
                "S" | "A" if person != 0 => role = Role::Who,
                "O" | "P" if person != 0 => role = Role::Whom,
                "M" => gender = MASCULINE,
                "F" => gender = FEMININE,
                "N" => gender = NEUTER,
                "Q" => meaning.put(slot::QUESTION, 1),
                "POSS" => role = Role::Owner,
                _ => match LABELS.iter().find(|row| row.0 == part) {
                    Some(&(_, at, value)) => {
                        if at < slot::COUNT {
                            meaning.put(at, value);
                        }
                    }
                    // A lone letter or a number is a noun class, which English does not say.
                    None if part.len() == 1 || part.starts_with("CL") => class = true,
                    None => return None,
                },
            }
        }
        if !any || (class && person == 0 && number == 0) {
            return None;
        }
        if meaning.slots[slot::CLUSIVITY] != 0 && number == 0 {
            number = PLURAL;
        }
        let (of_person, of_number) = match role {
            Role::Whom => (slot::WHOM_PERSON, slot::WHOM_NUMBER),
            Role::Owner if person != 0 || number != 0 => (slot::OWNER_PERSON, slot::OWNER_NUMBER),
            Role::Owner => (slot::POSSESSIVE, slot::POSSESSIVE),
            Role::Who => (slot::WHO_PERSON, slot::WHO_NUMBER),
            Role::Unsaid if person != 0 => (slot::WHO_PERSON, slot::WHO_NUMBER),
            Role::Unsaid => (slot::NUMBER, slot::NUMBER),
        };
        if of_person == slot::POSSESSIVE {
            meaning.put(slot::POSSESSIVE, 1);
        } else {
            if person != 0 {
                meaning.put(of_person, person);
            }
            if number != 0 {
                meaning.put(of_number, number);
            }
        }
        if gender != 0 {
            meaning.put(slot::GENDER, gender);
        }
        Some(meaning)
    }

    fn put(&mut self, at: usize, value: u8) {
        let held = &mut self.slots[at];
        self.tie |= *held != 0 && *held != value;
        *held = value;
    }

    /// Adds what another label says; two values in one slot make a tie.
    pub(crate) fn add(&mut self, other: &Meaning) {
        self.tie |= other.tie;
        for (at, &value) in other.slots.iter().enumerate() {
            if value != 0 {
                self.put(at, value);
            }
        }
    }

    pub(crate) fn get(&self, at: usize) -> u8 {
        self.slots[at]
    }

    pub(crate) fn tie(&self) -> bool {
        self.tie
    }

    /// The filled slots, one bit each.
    pub(crate) fn filled(&self) -> u32 {
        let slots = self.slots.iter().enumerate();
        slots.fold(0, |set, (at, &v)| set | u32::from(v != 0) << at)
    }
}

/// The labels that fill one slot, with the slot and its value.
const LABELS: &[(&str, usize, u8)] = &[
    ("PST", slot::TENSE, PAST),
    ("PRS", slot::TENSE, PRESENT),
    ("PRES", slot::TENSE, PRESENT),
    ("NPST", slot::TENSE, PRESENT),
    ("FUT", slot::TENSE, FUTURE),
    ("PRF", slot::ASPECT, PERFECT),
    ("PERF", slot::ASPECT, PERFECT),
    ("PROG", slot::ASPECT, PROGRESSIVE),
    ("IPFV", slot::ASPECT, PROGRESSIVE),
    ("CONT", slot::ASPECT, PROGRESSIVE),
    ("HAB", slot::ASPECT, HABITUAL),
    ("PFV", slot::ASPECT, PERFECTIVE),
    ("IMP", slot::MOOD, IMPERATIVE),
    ("SBJV", slot::MOOD, SUBJUNCTIVE),
    ("SJV", slot::MOOD, SUBJUNCTIVE),
    ("COND", slot::MOOD, CONDITIONAL),
    ("INF", slot::MOOD, INFINITIVE),
    ("NEG", slot::NEGATION, 1),
    ("PASS", slot::VOICE, PASSIVE),
    ("REFL", slot::VOICE, REFLEXIVE),
    ("LOC", slot::CASE, LOCATIVE),
    ("DAT", slot::CASE, DATIVE),
    ("INS", slot::CASE, INSTRUMENTAL),
    ("INST", slot::CASE, INSTRUMENTAL),
    ("COM", slot::CASE, INSTRUMENTAL),
    ("ABL", slot::CASE, ABLATIVE),
    ("ALL", slot::CASE, ALLATIVE),
    ("GEN", slot::CASE, GENITIVE),
    ("CMPR", slot::DEGREE, COMPARATIVE),
    ("CMPV", slot::DEGREE, COMPARATIVE),
    ("COMP", slot::DEGREE, COMPARATIVE),
    ("SUPL", slot::DEGREE, SUPERLATIVE),
    ("SPRL", slot::DEGREE, SUPERLATIVE),
    ("INCL", slot::CLUSIVITY, INCLUSIVE),
    ("EXCL", slot::CLUSIVITY, EXCLUSIVE),
    // Said by word order or by nothing at all.
    ("NOM", slot::COUNT, 0),
    ("ACC", slot::COUNT, 0),
    ("ERG", slot::COUNT, 0),
    ("ABS", slot::COUNT, 0),
    ("VOC", slot::COUNT, 0),
    ("IND", slot::COUNT, 0),
    ("DECL", slot::COUNT, 0),
];
