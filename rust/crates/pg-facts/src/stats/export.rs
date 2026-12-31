#[derive(Clone)]
pub(super) struct ExportDimension {
    pub(super) id: i64,
    pub(super) key: Option<String>,
    pub(super) label: Option<String>,
    pub(super) identity_quality: Option<&'static str>,
}

pub(super) struct ExportAllomorph {
    pub(super) id: i64,
    pub(super) key: Option<String>,
    pub(super) label: Option<String>,
    pub(super) identity_quality: Option<&'static str>,
}

pub(super) struct ExportObject {
    pub(super) id: i64,
    pub(super) key: String,
    pub(super) kind: String,
    pub(super) label: String,
    pub(super) identity_quality: String,
    pub(super) morpheme_id: i64,
}

pub(super) struct ExportObjectSource {
    pub(super) object_id: i64,
    pub(super) source_kind: String,
    pub(super) source_guid: String,
    pub(super) role: String,
}

pub(super) struct ExportAllomorphSource {
    pub(super) allomorph_id: i64,
    pub(super) source_ordinal: i64,
    pub(super) source_allomorph_guid: Option<String>,
    pub(super) role: String,
    pub(super) omitted: bool,
}

pub(super) struct ExportRun {
    pub(super) run_id: i64,
    pub(super) engine: String,
    pub(super) grammar_hash: String,
    pub(super) options_hash: String,
    pub(super) options_json: String,
    pub(super) created_utc: String,
    pub(super) work_cap: Option<i64>,
    pub(super) cache_word_count: i64,
    pub(super) requested_word_count: usize,
    pub(super) batch_options_json: String,
}

pub(super) struct ExportWord {
    pub(super) id: i64,
    pub(super) form: String,
    pub(super) status: String,
    pub(super) elapsed_ns: Option<u64>,
    pub(super) passes: Option<u64>,
    pub(super) capped: Option<bool>,
    pub(super) timed_out: Option<bool>,
    pub(super) invalid_shape: Option<bool>,
    pub(super) run_id: i64,
}

pub(super) struct ExportFact {
    pub(super) word_id: i64,
    pub(super) object_id: i64,
    pub(super) stratum_id: i64,
    pub(super) allomorph_id: i64,
    pub(super) direction: String,
    pub(super) attempts: u64,
    pub(super) work: u64,
    pub(super) outputs: u64,
    pub(super) not_applied: u64,
    pub(super) no_root: u64,
    pub(super) surface_mismatch: u64,
    pub(super) uses: u64,
    pub(super) self_time_ns: u64,
}
