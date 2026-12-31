//! Seeded grammars inside the deletion filter's condition (and outside variants to check refusal), verifying every reading without the filter is still found with it.
use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, MorphRuleDef};
use pg_parse::engine_config::{EngineConfig, EngineSwitches, SearchSwitches};
use pg_parse::morpher::GenMorpheme;
use pg_parse::{result_multiset, Morpher};
use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::Arc;

/// A shape outside the condition to put into every grammar, to see that the condition needs that part.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outside {
    Features,
    Metathesis,
    SeveralIntoSeveral,
    SharedSounds,
    SeveralInserted,
    InsertedInTurn,
    Inside,
    Twice,
    Changed,
}

/// `from` turns into the first of `each` between the other two; `(k)` is optional, `V`, `C` and `T` are classes and `*` is any sound.
#[derive(Clone, Debug)]
pub(crate) struct Rule {
    pub(crate) order: &'static str,
    pub(crate) from: String,
    pub(crate) each: Vec<(String, String, String)>,
    pub(crate) swaps: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Base {
    Whole,
    /// Two parts side by side.
    Parts,
    /// The text after the base stands behind its first sound.
    Inside,
    Twice,
    Changed,
}

#[derive(Clone, Debug)]
pub(crate) struct Allomorph {
    pub(crate) before: String,
    pub(crate) after: String,
    base: Base,
    /// What has to stand to the left and right.
    pub(crate) beside: (String, String),
}

type Affix = Vec<Allomorph>;
type Slot = (bool, Vec<Affix>);
type Template = (bool, Vec<Slot>);

#[derive(Clone, Debug, Default)]
pub(crate) struct Level {
    pub(crate) rules: Vec<Rule>,
    pub(crate) affixes: Vec<Affix>,
    /// Whether the template is final, and per slot whether it can stay empty.
    pub(crate) template: Option<Template>,
    /// `<` puts a compound's head last, `>` first.
    pub(crate) compounds: &'static str,
    /// Per compound in `compounds`, `(inflect_before_compounding, derive_before_compounding)`.
    pub(crate) compound_flags: Vec<(bool, bool)>,
}

#[derive(Clone, Debug)]
pub(crate) struct Toy {
    pub(crate) levels: Vec<Level>,
    pub(crate) roots: Vec<String>,
    pub(crate) reapplications: u32,
    features: bool,
}

const LETTERS: &str = "ktaixyz";

fn class(c: char) -> char {
    match c {
        'a' | 'i' => 'V',
        'k' | 't' => 'C',
        _ => 'T',
    }
}

fn node(c: char) -> String {
    match c {
        'V' | 'C' | 'T' | '*' => {
            let id = if c == '*' { 'A' } else { c };
            format!("<SimpleContext naturalClass=\"n{id}\"/>")
        }
        c => format!("<Segment segment=\"c{c}\"/>"),
    }
}

fn sequence(text: &str) -> String {
    let mut out = String::from("<PhoneticSequence>");
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        if c == '(' {
            let one = node(rest.next().unwrap());
            rest.next();
            write!(
                out,
                "<OptionalSegmentSequence min=\"0\" max=\"1\">{one}</OptionalSegmentSequence>"
            )
            .unwrap();
        } else {
            out += &node(c);
        }
    }
    out + "</PhoneticSequence>"
}

fn environment(left: &str, right: &str) -> String {
    let side = |name, text: &str| match text {
        "" => String::new(),
        text => format!(
            "<{name}Environment><PhoneticTemplate>{}</PhoneticTemplate></{name}Environment>",
            sequence(text)
        ),
    };
    format!(
        "<Environment>{}{}</Environment>",
        side("Left", left),
        side("Right", right)
    )
}

fn rule_xml(id: &str, r: &Rule) -> String {
    if r.swaps {
        let c: Vec<String> = r
            .from
            .chars()
            .map(|c| format!("segment=\"c{c}\""))
            .collect();
        return format!("<MetathesisRule id=\"{id}\" leftSwitch=\"{id}b\" rightSwitch=\"{id}a\"><Name>{id}</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><Segment id=\"{id}a\" {}/><Segment id=\"{id}b\" {}/></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule>", c[0], c[1]);
    }
    let input = match r.from.as_str() {
        "" => String::new(),
        from => format!("<PhoneticInput>{}</PhoneticInput>", sequence(from)),
    };
    let each: String = r
        .each
        .iter()
        .map(|(to, left, right)| {
            format!(
                "<PhonologicalSubrule><PhoneticOutput>{}</PhoneticOutput>{}</PhonologicalSubrule>",
                sequence(to),
                environment(left, right)
            )
        })
        .collect();
    format!("<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{}\"><Name>{id}</Name>{input}<PhonologicalSubrules>{each}</PhonologicalSubrules></PhonologicalRule>", r.order)
}

const MANY: &str = "<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"nA\"/></OptionalSegmentSequence>";

fn affix_xml(id: &str, affix: &Affix) -> String {
    let insert = |t: &str| match t {
        "" => String::new(),
        t => format!("<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"),
    };
    let mut each = String::new();
    for (i, a) in affix.iter().enumerate() {
        let id = format!("{id}s{i}");
        let copy = format!("<CopyFromInput index=\"{id}b\"/>");
        let first = format!("<CopyFromInput index=\"{id}f\"/>");
        let base = match a.base {
            Base::Whole => copy,
            Base::Parts => first + &copy,
            Base::Inside => first + &insert(&a.after) + &copy,
            Base::Twice => copy.repeat(2),
            Base::Changed => format!("<ModifyFromInput index=\"{id}f\"><SimpleContext naturalClass=\"nI\"/></ModifyFromInput>{copy}"),
        };
        let first = match a.base {
            Base::Whole | Base::Twice => String::new(),
            _ => format!(
                "<PhoneticSequence id=\"{id}f\">{}</PhoneticSequence>",
                node('*')
            ),
        };
        let after = if a.base == Base::Inside { "" } else { &a.after };
        let beside = match &a.beside {
            (l, r) if l.is_empty() && r.is_empty() => String::new(),
            (l, r) => format!(
                "<RequiredEnvironments>{}</RequiredEnvironments>",
                environment(l, r)
            ),
        };
        write!(each, "<MorphologicalSubrule id=\"{id}\"><MorphologicalInput>{first}<PhoneticSequence id=\"{id}b\">{MANY}</PhoneticSequence></MorphologicalInput><MorphologicalOutput>{}{base}{}</MorphologicalOutput>{beside}</MorphologicalSubrule>", insert(&a.before), insert(after)).unwrap();
    }
    format!("<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"n\" outputPartOfSpeech=\"n\" partial=\"false\" multipleApplication=\"1\"><Name>{id}</Name><MorphologicalSubrules>{each}</MorphologicalSubrules><MorphemeId>{id}</MorphemeId></MorphologicalRule>")
}

fn compound_xml(id: &str, order: char, inflect: bool, derive: bool) -> String {
    let (a, b) = if order == '<' { ("n", "h") } else { ("h", "n") };
    format!("<CompoundingRule id=\"{id}\" headPartsOfSpeech=\"n\" nonHeadPartsOfSpeech=\"n\" outputPartOfSpeech=\"n\" inflectBeforeCompounding=\"{inflect}\" deriveBeforeCompounding=\"{derive}\"><Name>{id}</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id=\"{id}h\">{MANY}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id=\"{id}n\">{MANY}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{id}{a}\"/><CopyFromInput index=\"{id}{b}\"/></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>")
}

impl Toy {
    pub(crate) fn xml(&self) -> String {
        let (mut segments, mut symbols) = (String::new(), String::new());
        for c in LETTERS.chars() {
            let values = match self.features {
                true => format!("<FeatureValue feature=\"name\" symbolValues=\"v{c}\"/>"),
                false => String::new(),
            };
            write!(symbols, "<Symbol id=\"v{c}\">{c}</Symbol>").unwrap();
            write!(segments, "<SegmentDefinition id=\"c{c}\"><Representations><Representation>{c}</Representation></Representations>{values}</SegmentDefinition>").unwrap();
        }
        let system = match self.features {
            true => format!("<PhonologicalFeatureSystem><SymbolicFeature id=\"name\"><Name>name</Name><Symbols>{symbols}</Symbols></SymbolicFeature></PhonologicalFeatureSystem>"),
            false => String::new(),
        };
        let mut classes =
            String::from("<FeatureNaturalClass id=\"nA\"><Name>Any</Name></FeatureNaturalClass>");
        for (name, members) in [("V", "ai"), ("C", "kt"), ("T", "xyz"), ("I", "i")] {
            let members: String = members.chars().map(node).collect();
            write!(classes, "<SegmentNaturalClass id=\"n{name}\"><Name>{name}</Name>{members}</SegmentNaturalClass>").unwrap();
        }
        let (mut rules, mut strata) = (String::new(), String::new());
        for (s, level) in self.levels.iter().enumerate() {
            let named = |kind: &str, n: usize| -> Vec<String> {
                (0..n).map(|i| format!("{kind}{s}x{i}")).collect()
            };
            let rule_ids = named("p", level.rules.len());
            for (id, r) in rule_ids.iter().zip(&level.rules) {
                rules += &rule_xml(id, r);
            }
            let mut ids = named("m", level.affixes.len());
            let mut affixes: String = ids
                .iter()
                .zip(&level.affixes)
                .map(|(id, a)| affix_xml(id, a))
                .collect();
            for (ci, order) in level.compounds.chars().enumerate() {
                let id = format!("c{s}x{}", ids.len());
                let (inflect, derive) = level
                    .compound_flags
                    .get(ci)
                    .copied()
                    .unwrap_or((false, false));
                affixes += &compound_xml(&id, order, inflect, derive);
                ids.push(id);
            }
            let mut template = String::new();
            if let Some((last, slots)) = &level.template {
                for (i, (optional, slot)) in slots.iter().enumerate() {
                    let ids = named(&format!("t{i}x"), slot.len());
                    for (id, a) in ids.iter().zip(slot) {
                        affixes += &affix_xml(id, a);
                    }
                    write!(template, "<Slot morphologicalRules=\"{}\" optional=\"{optional}\"><Name>{i}</Name></Slot>", ids.join(" ")).unwrap();
                }
                template = format!("<AffixTemplate requiredPartsOfSpeech=\"n\" final=\"{last}\"><Name>T</Name>{template}</AffixTemplate>");
            }
            let mut roots = String::new();
            if s == 0 {
                for (i, root) in self.roots.iter().enumerate() {
                    write!(roots, "<LexicalEntry id=\"e{i}\" partOfSpeech=\"n\" partial=\"false\"><Allomorphs><Allomorph id=\"a{i}\"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r{i}</MorphemeId></LexicalEntry>").unwrap();
                }
            }
            write!(strata, "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"{}\" phonologicalRules=\"{}\"><Name>S{s}</Name><MorphologicalRuleDefinitions>{affixes}</MorphologicalRuleDefinitions><AffixTemplates>{template}</AffixTemplates><LexicalEntries>{roots}</LexicalEntries></Stratum>", ids.join(" "), rule_ids.join(" ")).unwrap();
        }
        format!("<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech><PartOfSpeech id=\"n\"><Name>n</Name></PartOfSpeech></PartsOfSpeech>{system}<CharacterDefinitionTable id=\"t\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses>{classes}</NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata>{strata}</Strata></Language></HermitCrabInput>")
    }

    pub(crate) fn load(&self) -> Arc<Grammar> {
        let xml = self.xml();
        let mut g = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{e:?}\n{xml}"));
        g.deletion_reapplications = self.reapplications;
        Arc::new(g)
    }
}

struct Dice {
    state: u64,
    /// The letters this grammar's roots, affixes and rules mostly use.
    letters: Vec<char>,
}

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        ((self.state >> 11) % n as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
    fn text(&mut self, n: usize) -> String {
        let letters = self.letters.clone();
        (0..n).map(|_| self.pick(&letters)).collect()
    }
    fn order(&mut self) -> &'static str {
        self.pick(&[
            "simultaneous",
            "leftToRightIterative",
            "rightToLeftIterative",
        ])
    }

    /// Going out from `at` in `word`, up to four sounds, each perhaps as a class, optional or left out; a sound only suffixes hold often ends it.
    fn context(&mut self, word: &[char], at: usize, right: bool) -> String {
        let out: Vec<char> = match right {
            true => word[at..].to_vec(),
            false => word[..at].iter().rev().copied().collect(),
        };
        let trigger = out.iter().position(|c| class(*c) == 'T');
        let far = match trigger {
            Some(k) if self.chance(60) => k + 1,
            _ => self.below(5).min(out.len()),
        };
        let mut items = Vec::new();
        for (k, c) in out[..far].iter().enumerate() {
            let c = match self.below(10) {
                0 => '*',
                1 | 2 => class(*c),
                _ => *c,
            };
            let optional = if k + 1 == far { 10 } else { 50 };
            match self.below(100) {
                p if p < 5 => {}
                p if p < 5 + optional => items.push(format!("({c})")),
                _ => items.push(c.to_string()),
            }
        }
        if !right {
            items.reverse();
        }
        items.concat()
    }

    fn affix(&mut self, before: bool, trigger: &[&str]) -> Affix {
        let mut n = 1 + usize::from(self.chance(20));
        let mut affix = Vec::new();
        while n > 0 {
            n -= 1;
            let some = self.below(3);
            let mut text = self.pick(trigger).to_string() + &self.text(some);
            if self.chance(25) {
                text = self.text(1) + &text;
            }
            if text.is_empty() {
                text = self.text(1);
            }
            let beside = match n {
                0 => String::new(),
                _ => class(self.text(1).chars().next().unwrap()).to_string(),
            };
            let base = if self.chance(10) {
                Base::Parts
            } else {
                Base::Whole
            };
            affix.push(match before {
                true => Allomorph {
                    before: text,
                    after: String::new(),
                    base,
                    beside: (String::new(), beside),
                },
                false => Allomorph {
                    before: String::new(),
                    after: text,
                    base,
                    beside: (beside, String::new()),
                },
            });
        }
        affix
    }

    /// A rule of one of the kinds that let the filter act, or the `outside` one, with its places read off `word`.
    fn rule(&mut self, word: &[char], outside: Option<Outside>) -> Rule {
        use Outside::*;
        let holds = |text: &[char]| text.iter().all(|c| class(*c) != 'T');
        let m = match outside {
            Some(Metathesis) => 2,
            Some(SeveralIntoSeveral | SharedSounds) => self.pick(&[2, 2, 3]),
            Some(SeveralInserted | InsertedInTurn) => 0,
            _ => self.pick(&[1, 1, 1, 1, 1, 2, 2, 3, 0, 0]),
        };
        let shares = |t: &[char]| (1..t.len()).any(|k| t[k..].iter().zip(t).all(|(a, b)| a == b));
        let places: Vec<usize> = (0..=word.len())
            .filter(|p| p + m <= word.len())
            .filter(|p| holds(&word[*p..p + m]))
            .filter(|p| {
                let target = &word[*p..p + m];
                m < 2
                    || match outside {
                        Some(SharedSounds) => shares(target),
                        Some(Metathesis) => target[0] != target[1],
                        Some(_) => true,
                        None => !shares(target),
                    }
            })
            .collect();
        if places.is_empty() {
            let (one, other) = (self.text(1), self.text(1));
            let (from, to) = match outside {
                Some(SharedSounds) => (one.repeat(2), other),
                Some(SeveralIntoSeveral) => (one + &other, self.text(2)),
                Some(Metathesis) => ("kt".into(), String::new()),
                _ => (one, other),
            };
            return Rule {
                order: self.order(),
                from,
                each: vec![(to, String::new(), "(*)T".into())],
                swaps: outside == Some(Metathesis),
            };
        }
        let first = self.pick(&places);
        let target: Vec<char> = word[first..first + m].to_vec();
        let same: Vec<usize> = places
            .into_iter()
            .filter(|p| word[*p..p + m] == target[..])
            .collect();
        let several = 1 + usize::from(self.chance(35)) + usize::from(self.chance(15));
        let length = |dice: &mut Dice| match (outside, m) {
            (Some(SeveralIntoSeveral), _) => dice.pick(&[0, 2, 2, 2, 3]),
            (Some(SeveralInserted), _) => 2,
            (_, 1) => dice.pick(&[0, 1, 1, 1, 2, 2, 3]),
            _ => 1,
        };
        let one_length = self.chance(70).then(|| length(self));
        let each = (0..several)
            .map(|_| {
                let at = self.pick(&same);
                let n = one_length.unwrap_or_else(|| length(self));
                (
                    self.text(n),
                    self.context(word, at, false),
                    self.context(word, at + m, true),
                )
            })
            .collect();
        let order = match outside {
            Some(InsertedInTurn) => self.pick(&["leftToRightIterative", "rightToLeftIterative"]),
            _ if m == 0 => "simultaneous",
            _ => self.order(),
        };
        let mut from: String = target.iter().collect();
        if m == 1 && self.chance(12) {
            from = class(target[0]).to_string();
        }
        Rule {
            order,
            from,
            each,
            swaps: outside == Some(Metathesis),
        }
    }

    /// A rule that deletes a sound suffixes hold.
    fn deletion(&mut self, from: &str) -> Rule {
        let mut side = |percent| match self.chance(percent) {
            true => {
                let c = self.text(1).chars().next().unwrap();
                self.pick(&[c, class(c), '*']).to_string()
            }
            false => String::new(),
        };
        let (left, right) = (side(8), side(8));
        Rule {
            order: self.order(),
            from: from.into(),
            each: vec![(String::new(), left, right)],
            swaps: false,
        }
    }
}

pub(crate) fn toy(seed: u64, outside: Option<Outside>) -> Toy {
    let mut dice = Dice {
        state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x51ed_270b | 1,
        letters: vec!['k'],
    };
    let d = &mut dice;
    for _ in 0..8 {
        d.below(2);
    }
    let all = ['k', 't', 'a', 'i'];
    d.letters = (0..d.pick(&[1, 2, 2, 2, 3, 4]))
        .map(|_| d.pick(&all))
        .collect();
    // A root with a piece repeated, one cut from it, and another.
    let unit = d.pick(&[1, 1, 2]);
    let unit = d.text(unit);
    let mut root = unit.repeat(1 + d.below(4));
    if d.chance(50) {
        root += &d.text(1);
    }
    if d.chance(30) {
        root = d.text(1) + &root;
    }
    let mut roots = vec![root.clone()];
    if root.len() > 1 && d.chance(60) {
        let cut = 1 + d.below(root.len() - 1);
        roots.push(
            if d.chance(50) {
                &root[cut..]
            } else {
                &root[..cut]
            }
            .into(),
        );
    }
    if d.chance(40) {
        let n = 1 + d.below(3);
        roots.push(d.text(n));
    }
    roots.sort();
    roots.dedup();
    let mut levels = vec![Level::default()];
    if d.chance(25) {
        levels.push(Level::default());
    }
    let count = levels.len();
    for (s, level) in levels.iter_mut().enumerate() {
        let least = usize::from(s == 0);
        for _ in 0..least + d.below(2) {
            level
                .affixes
                .push(d.affix(false, &["x", "x", "y", "xy", "yx", ""]));
        }
        if d.chance(35) {
            level.affixes.push(d.affix(true, &["", "", "", "", "z"]));
        }
        if d.chance(20) {
            let mut around = d.affix(false, &["x", "y", "xy", "", ""]);
            for a in &mut around {
                let n = 1 + d.below(2);
                a.before = d.text(n);
            }
            level.affixes.push(around);
        }
        if s == 0 && d.chance(35) {
            let slots = (0..1 + d.below(3))
                .map(|_| {
                    let slot = (0..1 + d.below(2))
                        .map(|_| {
                            let before = d.chance(25);
                            d.affix(before, if before { &[""] } else { &["x", "y", "xy", ""] })
                        })
                        .collect();
                    (d.chance(80), slot)
                })
                .collect();
            level.template = Some((d.chance(70), slots));
        }
        if s == 0 {
            level.compounds = d.pick(&["", "", "", "<", ">", "<>"]);
        }
    }
    let shape = match outside {
        Some(Outside::Inside) => Some(Base::Inside),
        Some(Outside::Twice) => Some(Base::Twice),
        Some(Outside::Changed) => Some(Base::Changed),
        _ => None,
    };
    if let Some(base) = shape {
        let n = 1 + d.below(2);
        let twice = base == Base::Twice;
        levels[0].affixes.push(vec![Allomorph {
            before: String::new(),
            after: if twice { String::new() } else { d.text(n) },
            base,
            beside: Default::default(),
        }]);
    }
    // A word: perhaps two roots, then every affix that stands alone, in turn.
    let mut word = root;
    if !levels[0].compounds.is_empty() && d.chance(50) {
        word += d.pick(&roots.iter().map(String::as_str).collect::<Vec<_>>());
    }
    let mut stems = Vec::new();
    for level in &levels {
        let slots = level
            .template
            .iter()
            .flat_map(|t| &t.1)
            .map(|(_, slot)| &slot[0]);
        for affix in level.affixes.iter().chain(slots) {
            word = format!("{}{word}{}", affix[0].before, affix[0].after);
        }
        stems.push(word.chars().collect::<Vec<char>>());
    }
    let shaped = outside.filter(|_| shape.is_none() && outside != Some(Outside::Features));
    for (s, level) in levels.iter_mut().enumerate() {
        if shape.is_some() {
            if s + 1 == count || d.chance(50) {
                let deleted: &[&str] =
                    d.pick(&[&["x", "y"][..], &["y", "x"], &["T"], &["x", "y", "z"]]);
                for from in deleted {
                    level.rules.push(Rule {
                        order: "leftToRightIterative",
                        from: (*from).into(),
                        each: vec![(String::new(), String::new(), String::new())],
                        swaps: false,
                    });
                }
            }
            continue;
        }
        let n = 1 + d.below(3);
        for _ in 0..n {
            level.rules.push(d.rule(&stems[s], None));
        }
        if s + 1 == count || d.chance(50) {
            let deleted: &[&str] =
                d.pick(&[&["x", "y"][..], &["y", "x"], &["T"], &["x", "y", "z"]]);
            for from in deleted {
                level.rules.push(d.deletion(from));
            }
        }
        if d.chance(15) {
            level.rules.push(d.rule(&stems[s], None));
        }
        if s == 0 && shaped.is_some() {
            let at = d.below(level.rules.len() + 1);
            level.rules.insert(at, d.rule(&stems[s], shaped));
        }
    }
    Toy {
        levels,
        roots,
        reapplications: u32::from(seed.is_multiple_of(4)),
        features: outside == Some(Outside::Features),
    }
}

/// The surfaces of each root with up to three affixes and up to one more root, and every word of up to three of the plain letters.
fn words(g: &Grammar, m: &Morpher) -> BTreeSet<String> {
    let mut parts: Vec<GenMorpheme> = Vec::new();
    let mut compounds = false;
    for (i, r) in g.mrules.iter().enumerate() {
        match r {
            MorphRuleDef::Compounding(_) => compounds = true,
            _ => parts.push(GenMorpheme::Rule(MRuleId(i as u32))),
        }
    }
    let rules = parts.len();
    if compounds {
        parts.extend((0..g.entries.len()).map(|e| GenMorpheme::NonHead(LexEntryId(e as u32))));
    }
    let mut chains: Vec<Vec<usize>> = vec![vec![]];
    let mut from = 0;
    for _ in 0..3 {
        let end = chains.len();
        for c in from..end {
            for p in 0..parts.len() {
                let again = chains[c]
                    .iter()
                    .any(|q| *q == p || *q >= rules && p >= rules);
                if !again && chains.len() < 120 {
                    chains.push(chains[c].iter().copied().chain([p]).collect());
                }
            }
        }
        from = end;
    }
    let mut out = BTreeSet::new();
    for e in 0..g.entries.len() {
        for chain in &chains {
            let others: Vec<GenMorpheme> = chain.iter().map(|p| parts[*p]).collect();
            let made = m.generate_words_bounded(
                LexEntryId(e as u32),
                &others,
                pg_featstruct::FeatureStruct::EMPTY,
            );
            out.extend(
                made.surfaces
                    .into_iter()
                    .filter(|w| (1..20).contains(&w.len())),
            );
        }
    }
    let mut short = vec![String::new()];
    for _ in 0..3 {
        short = short
            .iter()
            .flat_map(|w| "ktai".chars().map(move |c| format!("{w}{c}")))
            .collect();
        out.extend(short.iter().cloned());
    }
    out
}

#[allow(dead_code)]
#[derive(Default, Debug)]
pub(crate) struct Outcome {
    pub(crate) acts: bool,
    /// Why the filter is off for the whole grammar.
    pub(crate) off: Option<String>,
    /// A word, a reading only the full search finds, and all readings with the filter.
    pub(crate) lost: Option<(String, String, Vec<String>)>,
    /// Readings only the filter finds.
    pub(crate) more: Vec<String>,
    pub(crate) readings: usize,
    pub(crate) stopped: usize,
    /// Steps with the filter and without it.
    pub(crate) steps: (usize, usize),
}

/// Parses the grammar's words with the filter and without it, where it acts, checking no reading is lost.
pub(crate) fn compare(g: &Arc<Grammar>) -> Outcome {
    compare_with_affixed_non_heads(g, false)
}

fn compare_with_affixed_non_heads(g: &Arc<Grammar>, affixed_non_heads: bool) -> Outcome {
    let morpher = |deletion_tails| {
        EngineConfig::cli()
            .with_work_cap(400_000)
            .with_switches(EngineSwitches {
                search: SearchSwitches {
                    deletion_tails,
                    ..SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone())
    };
    let (on, off) = (morpher(true), morpher(false));
    let report = on.deletion_tail_report();
    let mut out = Outcome {
        acts: report.acts(),
        off: report.off.as_ref().map(|(_, why)| format!("{why:?}")),
        ..Default::default()
    };
    if !out.acts {
        return out;
    }
    let mut all = words(g, &off);
    if affixed_non_heads {
        let rules: Vec<MRuleId> = g
            .mrules
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                matches!(r, MorphRuleDef::AffixProcess(_)).then_some(MRuleId(i as u32))
            })
            .collect();
        let mut nh_surfaces = Vec::new();
        for e in 0..g.entries.len() {
            for &r in rules.iter().take(3) {
                let made = off.generate_words_bounded(
                    LexEntryId(e as u32),
                    &[GenMorpheme::Rule(r)],
                    pg_featstruct::FeatureStruct::EMPTY,
                );
                nh_surfaces.extend(
                    made.surfaces
                        .into_iter()
                        .filter(|w| !w.is_empty() && w.len() <= 10),
                );
            }
        }
        for nh in nh_surfaces.iter().take(16) {
            for head in 0..g.entries.len() {
                for made in off
                    .generate_words_bounded(
                        LexEntryId(head as u32),
                        &[],
                        pg_featstruct::FeatureStruct::EMPTY,
                    )
                    .surfaces
                {
                    let w = format!("{nh}{made}");
                    if w.len() <= 16 {
                        all.insert(w);
                    }
                }
            }
        }
    }
    for word in all {
        let (a, b) = (on.parse_word(&word), off.parse_word(&word));
        if a.capped || b.capped {
            out.stopped += 1;
            continue;
        }
        out.steps.0 += a.work_steps;
        out.steps.1 += b.work_steps;
        out.readings += b.analyses.len();
        let (mut with, without) = (result_multiset(&a.analyses), result_multiset(&b.analyses));
        for reading in without {
            match with.iter().position(|r| *r == reading) {
                Some(at) => drop(with.remove(at)),
                None => {
                    out.lost = Some((word, reading, result_multiset(&a.analyses)));
                    return out;
                }
            }
        }
        out.more.extend(with);
    }
    out
}

#[test]
fn the_filter_keeps_every_reading_of_generated_grammars() {
    let (mut acting, mut readings) = (0, 0);
    for seed in 1..=300 {
        let toy = toy(seed, None);
        let got = compare(&toy.load());
        assert_eq!(got.lost, None, "seed {seed}: {}", toy.xml());
        acting += usize::from(got.acts);
        readings += got.readings;
    }
    assert!(acting > 50, "it acts on {acting}");
    assert!(readings > 1000, "{readings} readings");
}

/// Each grammar holds one shape outside the condition, and the condition sees it.
#[test]
fn the_filter_is_off_for_generated_grammars_outside_the_condition() {
    use Outside::*;
    for (outside, whys) in [
        (Features, &["Features"][..]),
        (Metathesis, &["Metathesis"]),
        (SeveralIntoSeveral, &["ShapeNotProved"]),
        (SharedSounds, &["ShapeNotProved"]),
        (SeveralInserted, &["ShapeNotProved"]),
        (InsertedInTurn, &["ShapeNotProved"]),
        (Inside, &["NotFollowed"]),
        (Twice, &["NotFollowed"]),
        (Changed, &["NotFollowed"]),
    ] {
        for seed in 1..=20 {
            let toy = toy(seed, Some(outside));
            let g = toy.load();
            let on = EngineConfig::cli().build(g);
            let report = on.deletion_tail_report();
            assert!(!report.acts(), "{outside:?}, seed {seed}: {}", toy.xml());
            let why = report
                .off
                .iter()
                .chain(&report.everywhere)
                .next()
                .map(|o| format!("{:?}", o.1));
            assert!(
                why.as_deref().is_some_and(|w| whys.contains(&w)),
                "{outside:?}, seed {seed}: {why:?} {}",
                toy.xml()
            );
        }
    }
}

/// Generated grammars with `inflectBeforeCompounding`/`deriveBeforeCompounding` enabled keep every reading of `deletion_tails = false`.
#[test]
fn the_filter_keeps_every_reading_with_before_compounding_flags() {
    let (mut acting, mut readings) = (0, 0);
    for seed in 1..=200u64 {
        let mut toy = toy(seed, None);
        let mut dice = Dice {
            state: seed.wrapping_mul(0xD1B5_4A32_D192_ED03) ^ 0x94D0_49BB_1331_11EB | 1,
            letters: vec!['k', 't', 'a', 'i'],
        };
        let order = dice.pick(&["<", "<", "<", ">", "<>", "<<"]);
        let flags: Vec<(bool, bool)> = order
            .chars()
            .map(|_| dice.pick(&[(true, false), (false, true), (true, true)]))
            .collect();
        toy.levels[0].compounds = order;
        toy.levels[0].compound_flags = flags;
        if toy.levels[0].template.is_none() && dice.chance(60) {
            let slot = (0..1 + dice.below(2))
                .map(|_| dice.affix(false, &["x", "y", "xy", ""]))
                .collect();
            toy.levels[0].template = Some((dice.chance(40), vec![(dice.chance(70), slot)]));
        }
        let g = toy.load();
        let got = compare_with_affixed_non_heads(&g, true);
        assert_eq!(got.lost, None, "seed {seed}: {}", toy.xml());
        acting += usize::from(got.acts);
        readings += got.readings;
    }
    assert!(acting > 50, "it acts on {acting}");
    assert!(readings > 500, "{readings} readings");
}
