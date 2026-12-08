use pg_snapshot::feature::FeatureStructure;
use pg_snapshot::morphology::LexEntryInflType;

pub const INFL_TYPE: &str = "00000000-0000-0000-0000-0000000000d3";

pub fn infl_type(
    slots: Vec<String>,
    inflection_features: Option<FeatureStructure>,
) -> LexEntryInflType {
    LexEntryInflType {
        guid: INFL_TYPE.into(),
        name: "Irregular plural".into(),
        abbreviation: "irrPl".into(),
        gloss_prepend: "***".into(),
        gloss_append: "***".into(),
        slots,
        inflection_features,
    }
}
