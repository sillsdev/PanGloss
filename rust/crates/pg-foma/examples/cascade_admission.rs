//! Prints every cascade refusal of each grammar (HC XML) named on the command line, or its built layer counts.
use pg_foma::cascade_intersect::{build_cascade, check_all};
use pg_foma_runtime::cascade::BuildMeter;

fn main() {
    for path in std::env::args().skip(1) {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                println!("{path}: unreadable: {e}");
                continue;
            }
        };
        let grammar = match pg_grammar::load(&text) {
            Ok(g) => g,
            Err(e) => {
                println!("{path}: load failed: {e}");
                continue;
            }
        };
        let refusals = check_all(&grammar, false);
        if refusals.is_empty() {
            let mut meter = BuildMeter::default_limits();
            match build_cascade(&grammar, false, &mut meter) {
                Ok((_, acct)) => println!(
                    "{path}: ADMITTED layers={} h_layers={} a_s={:?}",
                    acct.layers, acct.h_layers, acct.a_s
                ),
                Err(e) => println!("{path}: BUILD-REFUSED {}", e.text()),
            }
        } else {
            println!("{path}: REFUSED {}", refusals.len());
            for r in refusals {
                println!("  - {}", r.text());
            }
        }
    }
}
