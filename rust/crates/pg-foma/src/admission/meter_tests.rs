use super::meter::Meter;
use super::tests::{assimilation_spec, load, suffix};
use super::*;
use crate::cascade_parts::CascadeParts;

#[test]
fn the_tiled_stage_reads_the_cascade_the_admission_built() {
    let opts = FomaOptions::default();
    let g = load(&assimilation_spec(
        "pmnatku",
        vec![suffix(0, "na"), suffix(1, "ku")],
        &["tap", "tat"],
    ));
    let prules = build::ordered_prules(&g);
    let counted = Meter::default();
    CascadeParts::build_within(&opts, &g, &prules, &counted).expect("parts");
    let mut admission = build_rule_admission(&opts, &g).expect("admission");
    assert!(admission.cascade.is_some());
    let shared = build_tiled(&opts, &g, &admission).construction_units();
    admission.cascade = None;
    let rebuilt = build_tiled(&opts, &g, &admission).construction_units();
    assert_eq!(rebuilt, shared + counted.units());
}
