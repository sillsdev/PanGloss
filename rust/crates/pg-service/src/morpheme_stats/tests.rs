//! Hand-checked on `convergent-stemname-mpr-homophones`: `bolu` and `boluit` have two readings, `boluitma` four.

use super::*;
use pg_parse::EngineConfig;

fn session() -> Session {
    let xml = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "convergent-stemname-mpr-homophones",
    )
    .load_grammar_xml();
    Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap()
}

fn morpheme<'a>(stats: &'a MorphemeStats, key: &str) -> &'a MorphemeRow {
    stats.morphemes.iter().find(|m| m.key == key).unwrap()
}

fn group<'a>(stats: &'a MorphemeStats, kind: &str, key: &str) -> &'a GroupRow {
    stats
        .groups
        .iter()
        .find(|g| g.kind == kind && g.key == key)
        .unwrap()
}

const A: &str = "bolu bolu boluit kelesu keli xyz\n";
const B: &str = "boluitma bolu KELI bolu\n";

#[test]
fn an_ambiguous_word_splits_over_its_readings_and_unambiguous_counts_stay_beside_it() {
    let stats = count_texts(&session(), &[A], 1).unwrap();
    let scale = SPLIT_SCALE;
    // 6 tokens; bolu x2 and boluit x1 are ambiguous; xyz has no reading.
    let totals = stats.totals;
    assert_eq!((totals.tokens, totals.types), (6, 5));
    assert_eq!((totals.parsed_tokens, totals.parsed_types), (5, 4));
    assert_eq!((totals.ambiguous_tokens, totals.ambiguous_types), (3, 2));
    assert_eq!((totals.unparsed_tokens, totals.unparsed_types), (1, 1));
    // BOLUA: half of bolu x2 and half of boluit = 1.5 tokens, 1 type; it never parses alone.
    let a = morpheme(&stats, "eBoluA").counts;
    assert_eq!((a.tokens_split, a.types_split), (scale * 3 / 2, scale));
    assert_eq!((a.tokens_unambiguous, a.types_unambiguous), (0, 0));
    assert_eq!(a, morpheme(&stats, "eBoluB").counts);
    // kele: keli and kelesu, each with one reading.
    let kele = morpheme(&stats, "eKele").counts;
    assert_eq!((kele.tokens_split, kele.tokens_unambiguous), (scale * 2, 2));
    assert_eq!((kele.types_split, kele.types_unambiguous), (scale * 2, 2));
    // The derivation of boluit is in both of its readings: it keeps the whole token.
    let der = morpheme(&stats, "rDer").counts;
    assert_eq!((der.tokens_split, der.tokens_unambiguous), (scale, 0));
    // Groups: the two homophonous roots are two exception features and two stem classes of one token and a half.
    assert_eq!(group(&stats, "exceptionFeature", "mprA").counts, a);
    assert_eq!(group(&stats, "pos", "posN").counts.tokens_split, scale * 2);
    assert_eq!(group(&stats, "pos", "posV").counts.tokens_split, scale * 3);
    assert_eq!(group(&stats, "pos", "posV").counts.tokens_unambiguous, 2);
    // Nothing from the unparsed word.
    assert_eq!(stats.morphemes.len(), 5);
}

#[test]
fn a_word_in_more_than_two_readings_and_a_slot_are_counted() {
    let stats = count_texts(&session(), &["boluitma"], 1).unwrap();
    let quarter = SPLIT_SCALE / 4;
    // BOLUA is in two of the four readings; DER is in all four.
    assert_eq!(morpheme(&stats, "eBoluA").counts.tokens_split, 2 * quarter);
    assert_eq!(morpheme(&stats, "rDer").counts.tokens_split, SPLIT_SCALE);
    // mbExc and maExc are rules of the template's exception slot: BOLUA-mbExc and BOLUB-maExc.
    let slots: Vec<&GroupRow> = stats
        .groups
        .iter()
        .filter(|g| g.kind == "affixSlot")
        .collect();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].counts.tokens_split, 2 * quarter);
}

#[test]
fn the_same_text_is_the_same_bytes_at_any_thread_count() {
    let session = session();
    let texts = [
        A.repeat(7),
        B.repeat(5),
        "boluitmamata kelesusu keli\n".into(),
    ];
    let bytes =
        |threads| serde_json::to_vec(&count_texts(&session, &texts, threads).unwrap()).unwrap();
    let one = bytes(1);
    for threads in [2, 3, 8] {
        assert_eq!(one, bytes(threads), "{threads} threads");
    }
}

#[test]
fn the_counts_of_two_texts_add_to_the_counts_of_both() {
    let session = session();
    let both = count_texts(&session, &[A, B], 2).unwrap();
    let mut sum = count_texts(&session, &[A], 1).unwrap();
    sum.add(&count_texts(&session, &[B], 3).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_vec(&both).unwrap(),
        serde_json::to_vec(&sum).unwrap()
    );
    assert_eq!(both.texts, 2);
    // `bolu` is in both texts, so it is two types, as the document says.
    assert_eq!(both.totals.types, 5 + 3);
}

#[test]
fn counts_of_another_inventory_do_not_add() {
    let mut stats = count_texts(&session(), &[A], 1).unwrap();
    let mut other = stats.clone();
    other.inventory_digest = "sha256:other".into();
    assert!(stats
        .add(&other)
        .unwrap_err()
        .contains("different inventories"));
}
