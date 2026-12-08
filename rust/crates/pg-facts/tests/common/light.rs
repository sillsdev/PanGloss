use pg_facts::FactsError;
use pg_snapshot::lexicon::Msa;
use pg_snapshot::morphology::{AdhocProhibition, Adjacency, AffixSlot, MorphType};
use pg_snapshot::Snapshot;
use rusqlite::Connection;
use std::path::Path;

use super::base::*;

/// A fixture whose allomorph prohibition compacts an orphan target, so a compact load decision exists.
pub fn compacted_snapshot() -> Snapshot {
    let mut authored = snapshot();
    authored.morphology.parts_of_speech[0]
        .affix_slots
        .push(AffixSlot {
            guid: SLOT_EMPTY.into(),
            name: "Unreachable".into(),
            optional: false,
        });
    authored.lexicon.entries.push(entry(
        ENTRY_ORPHAN,
        SENSE_ORPHAN,
        allomorph(ALLO_ORPHAN, MorphType::Suffix, "ka"),
        Msa::Inflectional {
            guid: MSA_ORPHAN.into(),
            part_of_speech: Some(POS.into()),
            slots: vec![SLOT_EMPTY.into()],
            features: None,
            exception_features: Vec::new(),
        },
        "orphan affix",
    ));
    authored
        .morphology
        .adhoc_prohibitions
        .push(AdhocProhibition::Allomorph {
            guid: PROHIBITION_COMPACTED_TARGET.into(),
            disabled: false,
            primary: ALLO_SUFFIX.into(),
            others: vec![ALLO_ORPHAN.into()],
            adjacency: Adjacency::Anywhere,
        });
    authored
}

pub fn build_as(
    path: &Path,
    source: &[u8],
    light: bool,
) -> Result<pg_facts::FactsResult, FactsError> {
    pg_facts::write_facts_with_options(
        source,
        context(),
        path,
        producer(),
        pg_facts::FactsOptions { light, stats: None },
    )
}

pub fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}
