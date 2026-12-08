//! Each loop of the screen stops at its cap with `Undecided`, never `No`.

use super::tests::nfa;
use super::*;

fn caps(max_bytes: u64, max_steps: u64) -> ScreenCaps {
    ScreenCaps {
        max_states: usize::MAX,
        max_bytes,
        max_steps,
    }
}

fn refs(layers: &[crate::NfaLayer]) -> Vec<&dyn Layer> {
    layers.iter().map(|l| l as &dyn Layer).collect()
}

/// Reads and writes any token of `{0, 1}`.
fn identity() -> crate::NfaLayer {
    nfa(
        2,
        &[true],
        &[(0, Some(0), Some(0), 0), (0, Some(1), Some(1), 0)],
    )
}

/// A chain of `n` states, each reading `0` and writing nothing; no state is final.
fn dead_chain(n: u32) -> crate::NfaLayer {
    let arcs: Vec<_> = (0..n - 1).map(|i| (i, Some(0), None, i + 1)).collect();
    nfa(2, &vec![false; n as usize], &arcs)
}

#[test]
fn refinement_stops_at_the_step_cap() {
    let word = TokenNfa::word(&[0; 300]);
    let run = |max_steps| word.reduced(&mut 0, (max_steps, u64::MAX), None);
    assert!(run(u64::MAX).is_ok());
    assert!(matches!(run(5_000), Err(ReduceStop::Steps)));
}

#[test]
fn a_long_word_stops_in_refinement_as_undecided() {
    let layers = [identity(), identity()];
    let word = [0; 300];
    let mut full = Screen::new(&refs(&layers), ScreenCaps::default());
    assert_eq!(full.screen(&word), Screened::Yes);
    let mut tiny = Screen::new(&refs(&layers), caps(u64::MAX, 5_000));
    assert_eq!(
        tiny.screen(&word),
        Screened::Undecided(ScreenReason::StepCap)
    );
}

#[test]
fn the_top_layer_search_stops_at_the_step_cap() {
    let layers = [dead_chain(200)];
    let mut full = Screen::new(&refs(&layers), ScreenCaps::default());
    assert_eq!(full.screen(&[0]), Screened::No);
    assert!(full.stats().steps > 100, "{:?}", full.stats());
    let mut tiny = Screen::new(&refs(&layers), caps(u64::MAX, 50));
    assert_eq!(
        tiny.screen(&[0]),
        Screened::Undecided(ScreenReason::StepCap)
    );
}

#[test]
fn the_top_layer_search_stops_at_the_byte_cap() {
    let layers = [dead_chain(200)];
    let tables = Screen::new(&refs(&layers), ScreenCaps::default())
        .stats()
        .table_bytes;
    let mut tiny = Screen::new(&refs(&layers), caps(tables + 200, u64::MAX));
    assert_eq!(
        tiny.screen(&[0]),
        Screened::Undecided(ScreenReason::ByteCap)
    );
}

#[test]
fn the_raw_preimage_charges_its_dense_index() {
    // the word never matches the layer's output, so one node is reachable but the index holds 1000 x 1001 cells
    let arcs: Vec<_> = (0..999).map(|i| (i, Some(0), Some(1), i + 1)).collect();
    let layer = nfa(2, &vec![true; 1000], &arcs);
    let table = Table::read(&layer, u64::MAX).unwrap();
    let word = TokenNfa::word(&[0; 1000]);
    let run = |max_bytes| {
        let mut steps = 0;
        preimage(
            &table,
            &word,
            caps(max_bytes, u64::MAX),
            0,
            &mut steps,
            None,
        )
    };
    assert!(run(u64::MAX).is_ok());
    assert_eq!(run(1 << 20).err(), Some(ScreenReason::ByteCap));
}

#[test]
fn the_raw_preimage_charges_its_rows() {
    let layers = [identity(), identity()];
    let tables = Screen::new(&refs(&layers), ScreenCaps::default())
        .stats()
        .table_bytes;
    let word = TokenNfa::word(&[0; 2000]);
    let table = Table::read(&layers[1], u64::MAX).unwrap();
    let held = word.bytes();
    let mut steps = 0;
    let room = caps(tables + held + 20_000, u64::MAX);
    assert_eq!(
        preimage(&table, &word, room, tables, &mut steps, None).err(),
        Some(ScreenReason::ByteCap)
    );
}

#[test]
fn a_table_read_stops_inside_one_wide_state() {
    let arcs: Vec<_> = (0..2000).map(|i| (0, Some(i), Some(0), 0)).collect();
    let layer = nfa(2000, &[true], &arcs);
    let table = Table::read(&layer, u64::MAX).unwrap();
    assert!(table.bytes() > 20_000, "{}", table.bytes());
    assert_eq!(
        Table::read(&layer, 1_000).err(),
        Some(ScreenReason::ByteCap)
    );
    let layers = [layer];
    let mut screen = Screen::new(&refs(&layers), caps(1_000, u64::MAX));
    assert_eq!(screen.refusal(), Some(ScreenReason::ByteCap));
    assert_eq!(
        screen.screen(&[0]),
        Screened::Undecided(ScreenReason::ByteCap)
    );
}
