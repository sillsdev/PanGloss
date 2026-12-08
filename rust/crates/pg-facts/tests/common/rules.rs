use pg_snapshot::lexicon::{AffixProcess, Allomorph, RuleMapping};
use pg_snapshot::morphology::MorphType;
use pg_snapshot::phonology::PhonContext;
use pg_snapshot::Snapshot;

use super::base::*;
use super::gate::*;

pub const PROCESS_ALLO: &str = "00000000-0000-0000-0000-0000000000d1";

pub const PROCESS_NC_ALLO: &str = "00000000-0000-0000-0000-0000000000d2";

pub const COMPOUND_ENDO: &str = "00000000-0000-0000-0000-0000000000d3";

pub const COMPOUND_EXO: &str = "00000000-0000-0000-0000-0000000000d4";

pub const COMPOUND_EXCEPTION: &str = "00000000-0000-0000-0000-0000000000d5";

pub fn process_snapshot(guid: &str, input: Vec<PhonContext>, output: Vec<RuleMapping>) -> Snapshot {
    let mut source = snapshot();
    entry_mut(&mut source, ENTRY_SUFFIX)
        .allomorphs
        .push(Allomorph {
            process: Some(AffixProcess { input, output }),
            ..allomorph(guid, MorphType::Suffix, "")
        });
    source
}
