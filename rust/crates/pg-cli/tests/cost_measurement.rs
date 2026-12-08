//! Turning cost measurement on cannot change a parse, and the cost it reports follows the work done.

use pg_parse::Morpher;

#[global_allocator]
static ALLOC: pg_cost::CountingAllocator = pg_cost::CountingAllocator::SYSTEM;

const GRAMMAR: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");
const WORDS: [&str; 4] = ["milu", "milusi", "kolota", "zzz"];

#[test]
fn parses_and_work_steps_are_identical_with_measurement_on_and_off() {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).unwrap());
    let morpher = Morpher::new(grammar.clone(), 10_000_000);

    let off: Vec<_> = WORDS.iter().map(|word| morpher.parse_word(word)).collect();
    assert!(off.iter().all(|outcome| outcome.cost.is_none()));

    pg_cost::enable().expect("this binary installs the counting allocator");
    let on: Vec<_> = WORDS.iter().map(|word| morpher.parse_word(word)).collect();

    for ((word, off), on) in WORDS.iter().zip(&off).zip(&on) {
        assert_eq!(on.analyses, off.analyses, "{word}");
        assert_eq!(on.work_steps, off.work_steps, "{word}");
        assert_eq!(on.capped, off.capped, "{word}");
        assert_eq!(on.invalid_shape, off.invalid_shape, "{word}");
        let counts = on.cost.expect("measurement is on");
        assert!(counts.work >= on.work_steps as u64, "{word}");
        assert!(counts.cost() > 0, "{word}");
    }
    assert!(!on[1].analyses.is_empty(), "the suffixed word parses");
    assert!(
        on[1].cost.unwrap().work > on[1].work_steps as u64,
        "slab operations add reported work"
    );
    assert!(
        on[1].cost.unwrap().cost() > on[0].cost.unwrap().cost(),
        "a word that applies a rule costs more than a bare root"
    );

    // Same test: enabling measurement is process-wide, so a second test would race the off check above.
    let meter = pg_cost::Meter::start().unwrap();
    drop(std::hint::black_box(vec![0u8; 100]));
    pg_cost::charge_bytes(1_000_000);
    let counts = meter.finish(0);
    assert_eq!(counts.allocations, 1, "{counts:?}");
    assert!(counts.bytes >= 1_000_100, "{counts:?}");

    let meter = pg_cost::Meter::start().unwrap();
    pg_cost::unmetered(|| drop(std::hint::black_box(vec![0u8; 100])));
    let counts = meter.finish(0);
    assert_eq!((counts.allocations, counts.bytes), (0, 0), "{counts:?}");
}
