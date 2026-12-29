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
    /// What only a noun says by saying nothing: its class, or a case English leaves unmarked.
    pub const NOUN_MARK: usize = 23;
    pub const COUNT: usize = 24;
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
    /// Holds a person that no role letter places.
    bare: bool,
}

/// Lower-case labels that are also English words, which an affix may be glossed with.
const WORDS: [&str; 8] = ["all", "pass", "ins", "com", "abs", "cont", "comp", "perf"];

/// Part-of-speech hint for disambiguating labels whose meaning depends on category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pos {
    Verb,
    Noun,
    Adjective,
}

impl Meaning {
    pub(crate) fn set_slot(&mut self, at: usize, value: u8) {
        self.put(at, value);
    }

    pub(crate) fn mark_bare(&mut self) {
        self.bare = true;
    }

    pub(crate) fn mark_tie(&mut self) {
        self.tie = true;
    }

    /// What one gloss of labels says without a part-of-speech hint; `None` when unknown.
    #[cfg(test)]
    pub(crate) fn of(gloss: &str) -> Option<Meaning> {
        Self::of_pos(gloss, None)
    }

    /// What one gloss of labels says for `pos`; `None` when a part is in no slot and no rule here names it.
    pub(crate) fn of_pos(gloss: &str, pos: Option<Pos>) -> Option<Meaning> {
        let mut meaning = Meaning::default();
        let mut groups: Vec<Group> = Vec::new();
        let mut items: Vec<Item> = Vec::new();
        // A lone letter or a number that may name a noun's class.
        let (mut class, mut any) = (false, false);
        let mut parts = gloss
            .split(['.', '-', '_', ':', ' ', '+'])
            .filter(|part| !part.is_empty())
            .peekable();
        let alone = parts.clone().count() == 1;
        while let Some(part) = parts.next() {
            any = true;
            let upper = part.to_ascii_uppercase();
            let word = WORDS.iter().any(|word| part.eq_ignore_ascii_case(word));
            let lower = part == part.to_ascii_lowercase();
            // Guard lowercase English words and lone Title-case words; allow mixed-case multi-part tags (`Pl+Com`).
            if part != upper && (part.len() == 1 || (word && (alone || lower))) {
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
                // Rule: a number right after a third person is its noun class.
                let third =
                    matches!(items.last(), Some(&Item::Person(at)) if groups[at].values[0] == 3);
                if person != 0 && written {
                    items.push(Item::Person(groups.len()));
                    groups.push(Group {
                        values: [person, 0, 0, 0],
                        role: None,
                    });
                    meaning.beside(&mut groups, rest);
                } else if rest.is_empty() && groups.is_empty() && meaning.has_number() {
                    class = true;
                } else if !(rest.is_empty() && third) {
                    return None;
                }
                continue;
            }
            let part = upper.as_str();
            // On verbs, POSS (possibility) and LOC (locative voice) are not nominal possessive/locative.
            if pos == Some(Pos::Verb) && matches!(part, "POSS" | "LOC") {
                return None;
            }
            let role = match part {
                "SBJ" | "SUBJ" => Some((Role::Who, false)),
                "OBJ" => Some((Role::Whom, false)),
                "POSS" => Some((Role::Owner, false)),
                "S" | "A" => Some((Role::Who, true)),
                "O" | "P" => Some((Role::Whom, true)),
                _ => None,
            };
            if let Some((role, letter)) = role {
                items.push(Item::Role(role, letter));
                continue;
            }
            if meaning.beside(&mut groups, part) {
                continue;
            }
            items.push(Item::Other);
            match part {
                "Q" => meaning.put(slot::QUESTION, 1),
                _ => match LABELS.iter().find(|row| row.0 == part) {
                    Some(&(_, at, value)) => {
                        // Rule: the indicative fills no slot; English does not mark it.
                        if at < slot::COUNT {
                            meaning.put(at, value);
                        }
                    }
                    // A noun class that is written out is not known to be silent.
                    None if part.starts_with("CL") || part.starts_with("NC") => return None,
                    None if part.len() == 1 => class = true,
                    None => return None,
                },
            }
        }
        // Rule: a lone letter is a noun's class only where the label holds no person.
        if groups.is_empty() {
            // A role letter that has no person to go with is such a letter.
            let letters = items.len();
            items.retain(|item| !matches!(item, Item::Role(_, true)));
            class |= items.len() < letters;
        } else if class {
            return None;
        }
        if !any || (class && !meaning.has_number()) {
            return None;
        }
        if class {
            meaning.put(slot::NOUN_MARK, 1);
        }
        if groups.is_empty() {
            let mut roles = items.iter().filter_map(|item| match item {
                Item::Role(role, _) => Some(*role),
                _ => None,
            });
            if let Some(first) = roles.next() {
                // Rule: POSS alone makes a noun a possessor.
                let owner = first == Role::Owner && roles.all(|role| role == Role::Owner);
                if !owner || meaning.has_number() {
                    return None;
                }
                meaning.put(slot::POSSESSIVE, 1);
            }
        } else {
            place_roles(&items, &mut groups)?;
        }
        // Two persons whom nothing tells apart.
        let bare = groups.iter().filter(|g| g.role.is_none()).count();
        meaning.tie |= bare > 1;
        meaning.bare = bare > 0;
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
        let person = slot::WHO + slot::PERSON;
        // A person with no role may be the object, so it does not merge with a second one.
        let second = self.slots[person] != 0 && other.slots[person] != 0;
        self.tie |= other.tie || second && (self.bare || other.bare);
        self.bare |= other.bare;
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

    /// Whether a person here has no role letter.
    pub(crate) fn bare(&self) -> bool {
        self.bare
    }

    pub(crate) fn tie(&self) -> bool {
        self.tie
    }

    /// The filled slots, one bit each.
    pub(crate) fn filled(&self) -> u32 {
        let slots = self.slots.iter().enumerate();
        slots.fold(0, |set, (at, &v)| set | u32::from(v != 0) << at)
    }

    /// Whether this gives every value that `part` gives.
    #[cfg(test)]
    pub(crate) fn says(&self, part: &Meaning) -> bool {
        let mut held = part.slots.iter().zip(&self.slots);
        part.filled() != 0 && held.all(|(&want, &have)| want == 0 || want == have)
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

/// A part of a label as the placing of roles sees it; what stands beside a person is not one.
#[derive(Clone, Copy)]
enum Item {
    Person(usize),
    /// A role, and whether it is written as one letter.
    Role(Role, bool),
    Other,
}

/// Gives each role to the person right before or after it, or `None` unless one way does that.
fn place_roles(items: &[Item], groups: &mut [Group]) -> Option<()> {
    let mut waiting: Vec<usize> = (0..items.len())
        .filter(|&at| matches!(items[at], Item::Role(..)))
        .collect();
    while !waiting.is_empty() {
        let free = |at: usize| match items.get(at) {
            Some(&Item::Person(group)) if groups[group].role.is_none() => Some(group),
            _ => None,
        };
        let (index, group) = waiting.iter().enumerate().find_map(|(index, &at)| {
            match (at.checked_sub(1).and_then(free), free(at + 1)) {
                (Some(group), None) | (None, Some(group)) => Some((index, group)),
                _ => None,
            }
        })?;
        if let Item::Role(role, _) = items[waiting.remove(index)] {
            groups[group].role = Some(role);
        }
    }
    Some(())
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
    // A noun does not show these; on another word they are not said.
    ("NOM", slot::NOUN_MARK, 1),
    ("ACC", slot::NOUN_MARK, 1),
    ("ERG", slot::NOUN_MARK, 1),
    ("ABS", slot::NOUN_MARK, 1),
    ("VOC", slot::NOUN_MARK, 1),
    // The indicative.
    ("IND", slot::COUNT, 0),
    ("DECL", slot::COUNT, 0),
];
