//! The Leipzig and FieldWorks catalog labels of a word's affixes as typed slots, in no language.

/// The slots, as indexes into [`Meaning`]; a set of them is one bit each.
pub(crate) mod slot {
    // Each person has its own four: the base plus PERSON, NUMBER, GENDER or CLUSIVITY.
    pub const WHO: usize = 0;
    pub const WHOM: usize = 4;
    pub const OWNER: usize = 8;
    pub const PERSON: usize = 0;
    pub const NUMBER: usize = 1;
    pub const GENDER: usize = 2;
    pub const CLUSIVITY: usize = 3;
    /// A number that no person goes with.
    pub const LOOSE_NUMBER: usize = 12;
    pub const LOOSE_CLUSIVITY: usize = 13;
    pub const TENSE: usize = 14;
    pub const ASPECT: usize = 15;
    pub const MOOD: usize = 16;
    pub const NEGATION: usize = 17;
    pub const VOICE: usize = 18;
    pub const POSSESSIVE: usize = 19;
    pub const CASE: usize = 20;
    pub const DEGREE: usize = 21;
    pub const QUESTION: usize = 22;
    pub const COUNT: usize = 23;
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
    Who,
    Whom,
    Owner,
}

/// A person as one gloss writes it, with what is written beside it.
#[derive(Default)]
struct Group {
    values: [u8; 4],
    role: Option<Role>,
}

/// The slots that labels fill. A phrase takes values out; what stays is not said.
#[derive(Debug, Clone, Default)]
pub(crate) struct Meaning {
    slots: [u8; slot::COUNT],
    tie: bool,
}

/// Lower-case labels that are also English words, which an affix may be glossed with.
const WORDS: [&str; 8] = ["all", "pass", "ins", "com", "abs", "cont", "comp", "perf"];

impl Meaning {
    /// What one gloss made of labels says, or `None` when any part of it is not a known label.
    pub(crate) fn of(gloss: &str) -> Option<Meaning> {
        let mut meaning = Meaning::default();
        let mut groups: Vec<Group> = Vec::new();
        // A role written before its person.
        let mut waiting: Option<Role> = None;
        let (mut class, mut any) = (false, false);
        let mut parts = gloss
            .split(['.', '-', '_', ':', ' '])
            .filter(|part| !part.is_empty())
            .peekable();
        let alone = parts.clone().count() == 1;
        while let Some(part) = parts.next() {
            any = true;
            let upper = part.to_ascii_uppercase();
            if part != upper && (part.len() == 1 || WORDS.contains(&part)) {
                return None;
            }
            let digits = upper.len() - upper.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits > 0 {
                let (number, rest) = upper.split_at(digits);
                let rest = rest.trim_start_matches('/');
                let person = match number {
                    "1" => 1,
                    "2" => 2,
                    "3" => 3,
                    _ => 0,
                };
                let follows = |next: &&str| personal(&next.to_ascii_uppercase());
                let written = match rest {
                    "" => alone || parts.peek().is_some_and(follows),
                    rest => personal(rest),
                };
                if person != 0 && written {
                    groups.push(Group {
                        values: [person, 0, 0, 0],
                        role: waiting.take(),
                    });
                    meaning.beside(&mut groups, rest);
                } else if rest.is_empty() && (!groups.is_empty() || meaning.has_number()) {
                    // A number after a person or number is a noun class.
                    class = true;
                } else {
                    return None;
                }
                continue;
            }
            let part = upper.as_str();
            let group = !groups.is_empty();
            let role = match part {
                "SBJ" | "SUBJ" => Some(Role::Who),
                "OBJ" => Some(Role::Whom),
                "POSS" => Some(Role::Owner),
                "S" | "A" if group => Some(Role::Who),
                "O" | "P" if group => Some(Role::Whom),
                _ => None,
            };
            if let Some(role) = role {
                match groups.last_mut() {
                    Some(last) if last.role.is_none() => last.role = Some(role),
                    _ if waiting.is_none() => waiting = Some(role),
                    _ => return None,
                }
                continue;
            }
            if meaning.beside(&mut groups, part) {
                continue;
            }
            match part {
                "Q" => meaning.put(slot::QUESTION, 1),
                _ => match LABELS.iter().find(|row| row.0 == part) {
                    Some(&(_, at, value)) => {
                        if at < slot::COUNT {
                            meaning.put(at, value);
                        }
                    }
                    // A noun class that is written out is not known to be silent.
                    None if part.starts_with("CL") || part.starts_with("NC") => return None,
                    // A lone letter beside a person or number is a noun class.
                    None if part.len() == 1 => class = true,
                    None => return None,
                },
            }
        }
        if !any || (class && groups.is_empty() && !meaning.has_number()) {
            return None;
        }
        match waiting {
            None => {}
            Some(Role::Owner) if groups.is_empty() && !meaning.has_number() => {
                meaning.put(slot::POSSESSIVE, 1);
            }
            Some(_) => return None,
        }
        // Two persons whom nothing tells apart.
        meaning.tie |= groups.iter().filter(|g| g.role.is_none()).count() > 1;
        for group in groups {
            let base = match group.role {
                Some(Role::Whom) => slot::WHOM,
                Some(Role::Owner) => slot::OWNER,
                Some(Role::Who) | None => slot::WHO,
            };
            let mut values = group.values;
            if values[slot::CLUSIVITY] != 0 && values[slot::NUMBER] == 0 {
                values[slot::NUMBER] = PLURAL;
            }
            for (at, value) in values.into_iter().enumerate() {
                if value != 0 {
                    meaning.put(base + at, value);
                }
            }
        }
        Some(meaning)
    }

    /// Writes a number, clusivity or gender beside the last person, or on its own; false when it is none.
    fn beside(&mut self, groups: &mut [Group], part: &str) -> bool {
        let (at, value) = match part {
            "SG" => (slot::NUMBER, SINGULAR),
            "PL" => (slot::NUMBER, PLURAL),
            "DU" => (slot::NUMBER, DUAL),
            "INCL" => (slot::CLUSIVITY, INCLUSIVE),
            "EXCL" => (slot::CLUSIVITY, EXCLUSIVE),
            "M" => (slot::GENDER, MASCULINE),
            "F" => (slot::GENDER, FEMININE),
            "N" => (slot::GENDER, NEUTER),
            _ => return false,
        };
        match (groups.last_mut(), at) {
            (Some(group), _) => {
                let held = &mut group.values[at];
                self.tie |= *held != 0 && *held != value;
                *held = value;
            }
            (None, slot::NUMBER) => self.put(slot::LOOSE_NUMBER, value),
            (None, slot::CLUSIVITY) => self.put(slot::LOOSE_CLUSIVITY, value),
            // A gender that no person has is a noun's class.
            (None, _) => return false,
        }
        true
    }

    fn has_number(&self) -> bool {
        self.slots[slot::LOOSE_NUMBER] != 0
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

    /// Takes a value out to be said.
    pub(crate) fn take(&mut self, at: usize) -> u8 {
        std::mem::take(&mut self.slots[at])
    }

    /// Takes the value only when the pattern can say it; 0 leaves it where it is.
    pub(crate) fn take_if(&mut self, at: usize, says: impl Fn(u8) -> bool) -> u8 {
        if says(self.slots[at]) {
            self.take(at)
        } else {
            0
        }
    }

    /// Moves one slot's value onto another, where two values make a tie.
    pub(crate) fn merge(&mut self, from: usize, onto: usize) {
        let value = self.take(from);
        if value != 0 {
            self.put(onto, value);
        }
    }

    pub(crate) fn tie(&self) -> bool {
        self.tie
    }

    /// The filled slots, one bit each.
    pub(crate) fn filled(&self) -> u32 {
        let slots = self.slots.iter().enumerate();
        slots.fold(0, |set, (at, &v)| set | u32::from(v != 0) << at)
    }

    #[cfg(test)]
    pub(crate) fn from_slots(values: &[(usize, u8)]) -> Meaning {
        let mut meaning = Meaning::default();
        for &(at, value) in values {
            meaning.slots[at] = value;
        }
        meaning
    }
}

/// Whether this may follow a person's digit.
fn personal(part: &str) -> bool {
    matches!(part, "SG" | "PL" | "DU" | "INCL" | "EXCL")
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
    // Said by word order or by nothing at all.
    ("NOM", slot::COUNT, 0),
    ("ACC", slot::COUNT, 0),
    ("ERG", slot::COUNT, 0),
    ("ABS", slot::COUNT, 0),
    ("VOC", slot::COUNT, 0),
    ("IND", slot::COUNT, 0),
    ("DECL", slot::COUNT, 0),
];
