use super::*;

const RULES: &str = include_str!("rules.tsv");
const TABLE: &str = include_str!("../../../pg-grammar/data/word-forms/word-forms-en-merged.tsv");

fn table() -> impl Iterator<Item = (&'static str, Form, &'static str)> {
    TABLE
        .lines()
        .filter_map(|line| line.strip_prefix("en\t"))
        .map(|line| {
            let mut columns = line.split('\t');
            let word = columns.next().expect("a word");
            let form = Form::from_label(columns.next().expect("a form")).expect("a known form");
            (word, form, columns.next().expect("a value"))
        })
}

fn exceptions() -> Exceptions {
    Exceptions::new(
        table()
            .map(|(w, f, v)| (w.to_string(), f, v.to_string()))
            .collect(),
    )
}

#[test]
fn the_rules_are_the_generators_on_every_word_of_the_table() {
    let mut lines = RULES.lines();
    let header = lines.next().expect("a header");
    let forms: Vec<Form> = header
        .split('\t')
        .skip(1)
        .map(|label| Form::from_label(label).expect("a known form"))
        .collect();
    assert_eq!(forms.len(), 7);
    let mut words = std::collections::BTreeSet::new();
    let mut wrong = Vec::new();
    for line in lines {
        let mut columns = line.split('\t');
        let word = columns.next().expect("a word");
        words.insert(word);
        for &form in &forms {
            let given = columns.next().expect("a value per form");
            let expected = match given.strip_prefix('~') {
                Some(ending) => end_with(word, 0, ending),
                None => given.to_string(),
            };
            let got = rule(word, form);
            if got != expected {
                wrong.push((word, form, got, expected));
            }
        }
    }
    let count = wrong.len();
    wrong.truncate(20);
    assert_eq!(count, 0, "{wrong:?}");
    let missing: Vec<&str> = table()
        .map(|(word, ..)| word)
        .filter(|w| !w.contains(' ') && !words.contains(w))
        .collect();
    assert_eq!(missing, Vec::<&str>::new(), "make rules.tsv again");
}

#[test]
fn every_row_of_the_table_is_a_form_the_rules_get_wrong() {
    let right: Vec<_> = table()
        .filter(|(word, form, value)| !word.contains(' ') && rule(word, *form) == *value)
        .collect();
    assert_eq!(right, []);
}

#[test]
fn a_verb_phrase_inflects_its_first_word_unless_the_whole_of_it_is_listed() {
    let exceptions = exceptions();
    let verb = |gloss, form| inflect(gloss, form, HeadKind::Verb, &exceptions);
    assert_eq!(verb("sing", Form::Past), "sang");
    assert_eq!(verb("lie", Form::Past), "lied");
    assert_eq!(verb("lie down", Form::Past), "lay down");
    assert_eq!(verb("go", Form::Past), "went");
    assert_eq!(verb("go", Form::PastParticiple), "gone");
    assert_eq!(verb("run away", Form::Past), "ran away");
    assert_eq!(verb("Sing", Form::Past), "sang");
    assert_eq!(verb("be big", Form::Past), "was big");
    assert_eq!(verb("be big", Form::ThirdSingular), "is big");
    assert_eq!(verb("be big", Form::PresentParticiple), "being big");
    assert_eq!(verb("Be big", Form::Past), "was big");
    assert_eq!(verb("Be big", Form::ThirdSingular), "is big");
    let cleaned = crate::gloss::clean("To Be big");
    assert_eq!(verb(&cleaned, Form::PastParticiple), "been big");
    assert_eq!(verb("", Form::Past), "");
}

#[test]
fn a_noun_or_adjective_phrase_inflects_the_word_before_its_tail() {
    let exceptions = exceptions();
    let noun = |gloss| inflect(gloss, Form::Plural, HeadKind::Noun, &exceptions);
    assert_eq!(noun("piece of wood"), "pieces of wood");
    assert_eq!(noun("young woman"), "young women");
    assert_eq!(noun("one who sings"), "ones who sings");
    assert_eq!(noun("scissors"), "scissors");
    assert_eq!(noun("pair of scissors"), "pairs of scissors");
    let more = |gloss| inflect(gloss, Form::Comparative, HeadKind::Adjective, &exceptions);
    assert_eq!(more("full of water"), "fuller of water");
    assert_eq!(more("beautiful"), "more beautiful");
}

#[test]
fn the_keys_are_the_whole_gloss_and_then_its_head_word() {
    let keys = |gloss, kind| lookup_keys(gloss, kind);
    assert_eq!(keys("Lie down", HeadKind::Verb), ["lie down", "lie"]);
    assert_eq!(
        keys("piece of wood", HeadKind::Noun),
        ["piece of wood", "piece"]
    );
    assert_eq!(keys("run away", HeadKind::Noun), ["run away", "away"]);
    assert_eq!(keys("sing", HeadKind::Verb), ["sing"]);
    assert_eq!(keys("", HeadKind::Verb), Vec::<String>::new());
}

#[test]
fn a_catalog_gives_its_english_rows() {
    let row = |columns: [&str; 4]| columns.map(str::to_string).to_vec();
    let table = CatalogWordForms {
        version: "v".into(),
        source: "s".into(),
        licence: "l".into(),
        rows: vec![
            row(["en", "go", "past", "went"]),
            row(["xx", "go", "pp", "other"]),
            row(["en", "go", "unknown", "other"]),
            vec!["en".to_string()],
        ],
    };
    let exceptions = Exceptions::from_catalog(Some(&table));
    assert_eq!(
        exceptions,
        Exceptions::new(vec![("go".into(), Form::Past, "went".into())])
    );
    assert_eq!(Exceptions::from_catalog(None), Exceptions::default());
}

#[test]
fn rule_normalizes_mixed_case_and_preserves_capitalization() {
    assert_eq!(rule("Stop", Form::Past), "Stopped");
    assert_eq!(rule("Edit", Form::Past), "Edited");
    assert_eq!(rule("Open", Form::Past), "Opened");
    assert_eq!(rule("Quit", Form::Past), "Quitted");
    assert_eq!(rule("Cry", Form::Past), "Cried");
    assert_eq!(rule("Box", Form::Plural), "Boxes");
    assert_eq!(rule("Make", Form::PresentParticiple), "Making");
    assert_eq!(rule("Happy", Form::Comparative), "Happier");
    assert_eq!(rule("Beautiful", Form::Comparative), "more Beautiful");

    assert_eq!(rule("STOP", Form::Past), "STOPPED");
    assert_eq!(rule("BOX", Form::Plural), "BOXES");
    assert_eq!(rule("CRY", Form::Past), "CRIED");
    assert_eq!(rule("HAPPY", Form::Comparative), "HAPPIER");
    assert_eq!(rule("BEAUTIFUL", Form::Comparative), "more BEAUTIFUL");
    assert_eq!(rule("CAFÉ", Form::Plural), "CAFÉS");

    assert_eq!(rule("iPad", Form::Plural), "iPads");
}
