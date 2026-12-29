use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureValue, FeatureValueKind, FeatureValueSymbol,
};
use pg_snapshot::lexicon::{AffixProcess, Allomorph, LexEntry, RuleMapping};
use pg_snapshot::morphology::{InflectionClass, MorphType, StemName};
use pg_snapshot::phonology::PhonContext;
use pg_snapshot::Snapshot;
use rusqlite::Connection;

use super::base::*;

pub const MS_NUMBER: &str = "00000000-0000-0000-0000-0000000000b1";

pub const MS_SINGULAR: &str = "00000000-0000-0000-0000-0000000000b2";

pub const MS_PLURAL: &str = "00000000-0000-0000-0000-0000000000b3";

pub const INFL_CLASS: &str = "00000000-0000-0000-0000-0000000000b4";

pub const STEM_NAME: &str = "00000000-0000-0000-0000-0000000000b6";

pub const ALLO_PROCESS: &str = "00000000-0000-0000-0000-0000000000b8";

pub fn entry_mut<'a>(source: &'a mut Snapshot, guid: &str) -> &'a mut LexEntry {
    source
        .lexicon
        .entries
        .iter_mut()
        .find(|entry| entry.guid == guid)
        .unwrap()
}

pub fn allomorph_mut<'a>(source: &'a mut Snapshot, guid: &str) -> &'a mut Allomorph {
    source
        .lexicon
        .entries
        .iter_mut()
        .flat_map(|entry| entry.allomorphs.iter_mut())
        .find(|allomorph| allomorph.guid == guid)
        .unwrap()
}

/// The base fixture plus morphosyntactic features, an inflection class and a stem name.
pub fn gate_snapshot() -> Snapshot {
    let mut source = snapshot();
    source.feature_systems.morphosyntactic.closed_features = vec![ClosedFeature {
        guid: MS_NUMBER.into(),
        name: "Number".into(),
        abbreviation: "num".into(),
        values: vec![
            FeatureValueSymbol {
                guid: MS_SINGULAR.into(),
                name: "singular".into(),
                abbreviation: "sg".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
            FeatureValueSymbol {
                guid: MS_PLURAL.into(),
                name: "plural".into(),
                abbreviation: "pl".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
        ],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    }];
    let pos = &mut source.morphology.parts_of_speech[0];
    pos.inflection_classes = vec![InflectionClass {
        guid: INFL_CLASS.into(),
        name: "Class A".into(),
        abbreviation: "A".into(),
        children: Vec::new(),
    }];
    pos.stem_names = vec![StemName {
        guid: STEM_NAME.into(),
        name: "Region".into(),
        abbreviation: None,
        regions: vec![FeatureStructure {
            values: vec![FeatureValue {
                feature: MS_NUMBER.into(),
                value: FeatureValueKind::Closed {
                    value: MS_SINGULAR.into(),
                },
            }],
        }],
    }];
    let suffix = entry_mut(&mut source, ENTRY_SUFFIX);
    suffix.allomorphs.push(Allomorph {
        process: Some(AffixProcess {
            input: vec![PhonContext::Variable, PhonContext::Variable],
            output: vec![
                RuleMapping::CopyFromInput { part: 1 },
                RuleMapping::CopyFromInput { part: 2 },
            ],
        }),
        ..allomorph(ALLO_PROCESS, MorphType::Suffix, "")
    });
    source
}

pub type GateRow = (String, i64, Option<String>, String, Option<String>);

/// The authored gate rows of one allomorph: kind, ordinal, target, parser effect and reason.
pub fn gate_rows(db: &Connection, allomorph: &str) -> Vec<GateRow> {
    let mut statement = db
        .prepare(
            "SELECT gate_kind, ordinal, target_guid, parser_effect, reason_code FROM allomorph_gate \
             WHERE allomorph_guid = ?1 ORDER BY gate_kind, ordinal",
        )
        .unwrap();
    statement
        .query_map([allomorph], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

pub fn gate(
    kind: &str,
    ordinal: i64,
    target: Option<&str>,
    effect: &str,
    reason: Option<&str>,
) -> GateRow {
    (
        kind.into(),
        ordinal,
        target.map(str::to_owned),
        effect.into(),
        reason.map(str::to_owned),
    )
}

pub fn publish_gates(source: &Snapshot, name: &str) -> Connection {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join(name);
    build(
        &output,
        serde_json::to_vec(source).unwrap().as_slice(),
        context(),
    )
    .unwrap();
    Connection::open(output).unwrap()
}

pub fn plural_number() -> FeatureStructure {
    FeatureStructure {
        values: vec![FeatureValue {
            feature: MS_NUMBER.into(),
            value: FeatureValueKind::Closed {
                value: MS_PLURAL.into(),
            },
        }],
    }
}
